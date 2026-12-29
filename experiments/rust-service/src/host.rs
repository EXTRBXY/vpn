//! Транспорт-независимый хост v5: один рабочий поток ядра, ограниченные очереди,
//! снимок статуса, история и события. Потеря клиента не останавливает VPN.
#[cfg(test)]
mod tests;
#[cfg(windows)]
pub mod windows;

use crate::{
    Command, Envelope, Header, Rejection, decode,
    runtime::{Backend, Event, LogLine, Program, Runtime},
};
use chrono::{DateTime, SecondsFormat, Utc};
use nothing_vpn_protocol::{CONTRACT_VERSION, EngineStatus, Message, ServiceLogLine, read_frame};
use std::{
    collections::VecDeque,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{broadcast, mpsc as async_mpsc, oneshot},
    time::timeout,
};

const HISTORY: usize = 256;
const CAPACITY: usize = 512;
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(200);

pub trait Engine: Send + 'static {
    fn status(&self) -> EngineStatus;
    fn execute(&mut self, command: Command) -> Result<EngineStatus, Rejection>;
    fn poll(&mut self);
    fn events(&mut self) -> Vec<Event>;
    fn logs(&mut self) -> Vec<LogLine>;
    fn set_shutdown(&mut self, flag: Arc<AtomicBool>);
}
impl<B> Engine for Runtime<B>
where
    B: Backend + Send + 'static,
    B::Child: Send,
{
    fn status(&self) -> EngineStatus {
        Runtime::status(self)
    }
    fn execute(&mut self, c: Command) -> Result<EngineStatus, Rejection> {
        Runtime::execute(self, c)
    }
    fn poll(&mut self) {
        let _ = Runtime::poll(self);
    }
    fn events(&mut self) -> Vec<Event> {
        self.drain_events().collect()
    }
    fn logs(&mut self) -> Vec<LogLine> {
        self.drain_logs().collect()
    }
    fn set_shutdown(&mut self, f: Arc<AtomicBool>) {
        self.set_shutdown_flag(f);
    }
}

struct State {
    status: EngineStatus,
    history: VecDeque<Arc<Message>>,
    last_time: Option<DateTime<Utc>>,
}
struct Hub {
    state: Mutex<State>,
    events: broadcast::Sender<Arc<Message>>,
}
impl Hub {
    fn new(status: EngineStatus) -> Self {
        let (events, _) = broadcast::channel(CAPACITY);
        Self {
            state: Mutex::new(State {
                status,
                history: VecDeque::new(),
                last_time: None,
            }),
            events,
        }
    }
    fn status(&self) -> EngineStatus {
        self.state.lock().unwrap().status.clone()
    }
    fn publish_status(&self, status: EngineStatus) {
        let mut state = self.state.lock().unwrap();
        let changed = !state.status.same_connection(&status);
        state.status = status.clone();
        if changed {
            let mut message = Message::new("status", None);
            message.status = Some(status);
            let _ = self.events.send(Arc::new(message));
        }
    }
    fn clear(&self) {
        let mut state = self.state.lock().unwrap();
        state.history.clear();
        let _ = self.events.send(Arc::new(Message::new("logCleared", None)));
    }
    fn log(&self, level: &str, source: &str, text: String) {
        let mut state = self.state.lock().unwrap();
        // Монотонный UTC с микросекундами, совместимый с DateTimeOffset и cutoff клиента.
        let now = DateTime::<Utc>::from(SystemTime::now());
        let now = DateTime::from_timestamp_micros(now.timestamp_micros()).unwrap_or(now);
        let now = state.last_time.map_or(now, |last| {
            now.max(last + chrono::Duration::microseconds(1))
        });
        state.last_time = Some(now);
        let mut message = Message::new("log", None);
        message.log = Some(ServiceLogLine {
            timestamp_utc: now.to_rfc3339_opts(SecondsFormat::Micros, true),
            level: level.into(),
            source: source.into(),
            message: text,
        });
        let message = Arc::new(message);
        if state.history.len() >= HISTORY {
            state.history.pop_front();
        }
        state.history.push_back(message.clone());
        let _ = self.events.send(message);
    }
    fn subscribe(
        &self,
    ) -> (
        Vec<Arc<Message>>,
        broadcast::Receiver<Arc<Message>>,
        EngineStatus,
    ) {
        let state = self.state.lock().unwrap();
        (
            state.history.iter().cloned().collect(),
            self.events.subscribe(),
            state.status.clone(),
        )
    }
    fn capture(&self, engine: &mut impl Engine) {
        for event in engine.events() {
            match event {
                Event::SessionStarting => self.clear(),
                Event::Checking(p) => self.log(
                    "debug",
                    "service",
                    format!("Проверка конфига {}.", program(p)),
                ),
                Event::Starting(p) => {
                    self.log("info", "service", format!("Запуск {}.", program(p)))
                }
                Event::Connected => self.log("info", "service", "Движки запущены.".into()),
                Event::Stopped => self.log("info", "service", "Движки остановлены.".into()),
                Event::UnexpectedExit(p) => self.log(
                    "error",
                    "service",
                    format!("{} завершился неожиданно.", program(p)),
                ),
                Event::Failure(error) => {
                    self.log("error", "service", format!("Ошибка ядра: {error:?}."))
                }
            }
        }
        for row in engine.logs() {
            self.log(row.level, program(row.program), row.text);
        }
        self.publish_status(engine.status());
    }
}

fn program(p: Program) -> &'static str {
    match p {
        Program::SingBox => "sing-box",
        Program::Xray => "xray",
    }
}

type Response = Result<EngineStatus, Rejection>;
struct Work {
    command: Command,
    reply: oneshot::Sender<Response>,
}

#[derive(Clone)]
pub struct HostHandle {
    hub: Arc<Hub>,
    queue: SyncSender<Work>,
    shutdown: Arc<AtomicBool>,
}
impl HostHandle {
    pub fn status(&self) -> EngineStatus {
        self.hub.status()
    }
    pub fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
    }
    fn submit(&self, command: Command) -> Result<oneshot::Receiver<Response>, Rejection> {
        if self.shutdown.load(Ordering::Acquire) {
            return Err(Rejection::Failed);
        }
        let (reply, receiver) = oneshot::channel();
        self.queue
            .try_send(Work { command, reply })
            .map_err(|_| Rejection::Failed)?;
        Ok(receiver)
    }
}

/// Владеет единственным worker. Shutdown отменяет ещё не начатые запросы и завершает ядро.
pub struct Host {
    handle: HostHandle,
    worker: Option<thread::JoinHandle<bool>>,
}
impl Host {
    pub fn start(mut engine: impl Engine) -> io::Result<Self> {
        let shutdown = Arc::new(AtomicBool::new(false));
        engine.set_shutdown(shutdown.clone());
        let hub = Arc::new(Hub::new(engine.status()));
        let (queue, receiver) = mpsc::sync_channel::<Work>(1);
        let worker_hub = hub.clone();
        let worker_stop = shutdown.clone();
        let worker = thread::Builder::new()
            .name("nothing-vpn-engine".into())
            .spawn(move || {
                while !worker_stop.load(Ordering::Acquire) {
                    match receiver.recv_timeout(POLL) {
                        Ok(work) => {
                            if worker_stop.load(Ordering::Acquire) || work.reply.is_closed() {
                                continue;
                            }
                            let result = engine.execute(work.command);
                            worker_hub.capture(&mut engine);
                            let _ = work.reply.send(result);
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            engine.poll();
                            worker_hub.capture(&mut engine);
                        }
                    }
                }
                // Очередь не исполняется после остановки. Закрытие receiver отбрасывает pending oneshot.
                drop(receiver);
                let result = engine.execute(Command::Disconnect);
                worker_hub.capture(&mut engine);
                result.is_ok() && !engine.status().is_running
            })?;
        Ok(Self {
            handle: HostHandle {
                hub,
                queue,
                shutdown,
            },
            worker: Some(worker),
        })
    }
    pub fn handle(&self) -> HostHandle {
        self.handle.clone()
    }
    pub fn request_shutdown(&self) {
        self.handle.request_shutdown();
    }
    pub fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(|t| t.is_finished())
    }
    pub fn shutdown(mut self) -> bool {
        self.request_shutdown();
        self.worker.take().is_none_or(|t| t.join().unwrap_or(false))
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}
fn result(id: Option<i64>, status: EngineStatus) -> Message {
    let mut m = Message::new("result", id);
    m.status = Some(status);
    m
}
fn reply(id: i64, response: Response) -> Message {
    match response {
        Ok(status) => result(Some(id), status),
        Err(e) => e.reply(Some(id)),
    }
}
async fn send(stream: &mut (impl AsyncWrite + Unpin), message: &Message) -> io::Result<()> {
    timeout(WRITE_TIMEOUT, message.write(stream)).await?
}

/// Отдельный reader: select! никогда не отменяет чтение частично полученного кадра.
/// На соединение максимум один ожидающий запрос мутации плюс один читаемый кадр.
pub async fn serve_session<S>(stream: S, host: HostHandle) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (tx, mut rx) = async_mpsc::channel(1);
    let read_task = async move {
        loop {
            let frame = read_frame(&mut reader).await;
            let ended = !matches!(frame, Ok(Some(_)));
            if tx.send(frame).await.is_err() || ended {
                break;
            }
        }
    };
    let writer_task = async {
        let mut live = host.hub.events.subscribe();
        let mut subscribed = false;
        let mut waiting: Option<oneshot::Receiver<Response>> = None;
        let mut waiting_id = 0i64;
        loop {
            tokio::select! {
                frame=rx.recv()=>{
                    let body=match frame {
                        Some(Ok(Some(body)))=>body,
                        Some(Err(_))=>{send(&mut writer,&Rejection::Protocol.reply(None)).await?;break;},
                        _=>break,
                    };
                    let Ok(header)=serde_json::from_slice::<Header>(&body) else{
                        send(&mut writer,&Rejection::Protocol.reply(None)).await?;break;
                    };
                    if header.contract_version!=CONTRACT_VERSION {
                        send(&mut writer,&Rejection::Version.reply(header.id)).await?;break;
                    }
                    if header.kind=="subscribeLog" {
                        let valid=serde_json::from_slice::<Envelope>(&body).is_ok_and(|e|e.request.is_none());
                        if !valid {send(&mut writer,&Rejection::Protocol.reply(header.id)).await?;continue;}
                        if subscribed {send(&mut writer,&result(header.id,host.status())).await?;continue;}
                        let (history,receiver,status)=host.hub.subscribe();
                        live=receiver;subscribed=true;
                        send(&mut writer,&result(header.id,status)).await?;
                        timeout(WRITE_TIMEOUT,async {for message in history {message.write(&mut writer).await?;} Ok::<_,io::Error>(())}).await??;
                        continue;
                    }
                    match decode(&body){
                        Ok(Command::GetStatus)=>send(&mut writer,&result(header.id,host.status())).await?,
                        Ok(command)=>{
                            if waiting.is_some(){send(&mut writer,&Rejection::Failed.reply(header.id)).await?;continue;}
                            match host.submit(command) {
                                Ok(receiver)=>{waiting=Some(receiver);waiting_id=header.id.unwrap_or_default();},
                                Err(e)=>send(&mut writer,&e.reply(header.id)).await?,
                            }
                        },
                        Err(e)=>{send(&mut writer,&e.reply(header.id)).await?;if matches!(e,Rejection::Version){break;}}
                    }
                },
                completion=async {match waiting.as_mut(){Some(r)=>r.await, None=>std::future::pending().await}}=>{
                    waiting=None;
                    let response=completion.unwrap_or(Err(Rejection::Failed));
                    send(&mut writer,&reply(waiting_id,response)).await?;
                },
                event=live.recv()=>{
                    match event {
                        Ok(message) if message.kind=="status" || subscribed=>send(&mut writer,&message).await?,
                        Ok(_)=>{},
                        // Клиент отстал: закрываем, новый subscribe получает ограниченную историю.
                        Err(_)=>break,
                    }
                }
            }
        }
        Ok(())
    };
    tokio::pin!(read_task, writer_task);
    tokio::select! {
        result=&mut writer_task=>result,
        _=&mut read_task=>writer_task.await,
    }
}
