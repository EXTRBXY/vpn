use super::*;
use serde_json::{Value, json};
use std::sync::atomic::AtomicUsize;
use tokio::io::{AsyncWriteExt, DuplexStream, duplex};

#[derive(Default)]
struct Control {
    connects: AtomicUsize,
    disconnects: AtomicUsize,
    block: AtomicBool,
    crash: AtomicBool,
}
struct Fake {
    control: Arc<Control>,
    status: EngineStatus,
    events: Vec<Event>,
    logs: Vec<LogLine>,
    shutdown: Arc<AtomicBool>,
}
impl Fake {
    fn new(control: Arc<Control>) -> Self {
        Self {
            control,
            status: EngineStatus::stopped(),
            events: vec![],
            logs: vec![],
            shutdown: Arc::new(AtomicBool::new(false)),
        }
    }
}
impl Engine for Fake {
    fn status(&self) -> EngineStatus {
        self.status.clone()
    }
    fn execute(&mut self, c: Command) -> Response {
        match c {
            Command::Connect { request, .. } => {
                self.control.connects.fetch_add(1, Ordering::SeqCst);
                while self.control.block.load(Ordering::Acquire)
                    && !self.shutdown.load(Ordering::Acquire)
                {
                    thread::sleep(Duration::from_millis(5));
                }
                if self.shutdown.load(Ordering::Acquire) {
                    return Err(Rejection::Failed);
                }
                self.events
                    .extend([Event::SessionStarting, Event::Connected]);
                self.logs.push(LogLine {
                    program: Program::SingBox,
                    level: "info",
                    text: "test-safe-log".into(),
                });
                self.status = EngineStatus {
                    contract_version: CONTRACT_VERSION,
                    is_running: true,
                    mode: request.mode,
                    profile_id: Some(request.profile.id),
                    traffic: None,
                };
            }
            Command::Disconnect => {
                self.control.disconnects.fetch_add(1, Ordering::SeqCst);
                self.status = EngineStatus::stopped();
                self.events.push(Event::Stopped);
            }
            Command::GetStatus => {}
        }
        Ok(self.status())
    }
    fn poll(&mut self) {
        if self.control.crash.swap(false, Ordering::SeqCst) {
            self.status = EngineStatus::stopped();
            self.events.push(Event::UnexpectedExit(Program::SingBox));
        }
    }
    fn events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
    fn logs(&mut self) -> Vec<LogLine> {
        std::mem::take(&mut self.logs)
    }
    fn set_shutdown(&mut self, flag: Arc<AtomicBool>) {
        self.shutdown = flag;
    }
}
fn run(f: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(f);
}
fn client(host: &Host) -> DuplexStream {
    let (a, b) = duplex(128 * 1024);
    tokio::spawn(serve_session(b, host.handle()));
    a
}
async fn command(pipe: &mut DuplexStream, body: Value) {
    let body = serde_json::to_vec(&body).unwrap();
    let len = (body.len() as u32).to_le_bytes();
    pipe.write_all(&len).await.unwrap();
    pipe.write_all(&body).await.unwrap();
}
fn connect(id: i64) -> Value {
    let mut body = crate::command_tests::connect_fixture_for_runtime();
    body["id"] = json!(id);
    body
}
fn simple(kind: &str, id: i64) -> Value {
    json!({"contractVersion":5,"type":kind,"id":id})
}
async fn read(pipe: &mut DuplexStream) -> Message {
    timeout(Duration::from_secs(3), Message::read(pipe))
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}
async fn answer(pipe: &mut DuplexStream, id: i64) -> Message {
    loop {
        let message = read(pipe).await;
        if message.id == Some(id) {
            return message;
        }
    }
}

#[test]
fn reconnect_and_status_events_keep_session() {
    run(async {
        let control = Arc::new(Control::default());
        let host = Host::start(Fake::new(control.clone())).unwrap();
        let mut a = client(&host);
        let mut b = client(&host);
        // Ensure second client initialized and listening.
        command(&mut b, simple("getStatus", 1)).await;
        assert!(!answer(&mut b, 1).await.status.unwrap().is_running);
        command(&mut a, connect(2)).await;
        assert!(answer(&mut a, 2).await.status.unwrap().is_running);
        assert_eq!(read(&mut b).await.kind, "status");
        drop(a);
        drop(b);
        let mut c = client(&host);
        command(&mut c, simple("getStatus", 3)).await;
        assert!(answer(&mut c, 3).await.status.unwrap().is_running);
        assert_eq!(control.disconnects.load(Ordering::SeqCst), 0);
        command(&mut c, simple("disconnect", 4)).await;
        assert!(!answer(&mut c, 4).await.status.unwrap().is_running);
        assert!(host.shutdown());
    });
}

#[test]
fn subscribe_log_backlog_then_live_clear() {
    run(async {
        let host = Host::start(Fake::new(Arc::new(Control::default()))).unwrap();
        let mut a = client(&host);
        command(&mut a, connect(1)).await;
        let _ = answer(&mut a, 1).await;
        let mut log = client(&host);
        command(&mut log, simple("subscribeLog", 2)).await;
        assert!(answer(&mut log, 2).await.status.unwrap().is_running);
        let first = read(&mut log).await;
        let second = read(&mut log).await;
        assert_eq!(first.kind, "log");
        assert_eq!(second.log.unwrap().message, "test-safe-log");
        command(&mut a, connect(3)).await;
        let _ = answer(&mut a, 3).await;
        assert_eq!(read(&mut log).await.kind, "logCleared");
        let row = read(&mut log).await;
        assert_eq!(row.kind, "log");
        assert!(host.shutdown());
    });
}

#[test]
fn slow_connect_does_not_block_status_and_duplicate_mutation_is_bounded() {
    run(async {
        let control = Arc::new(Control::default());
        control.block.store(true, Ordering::Release);
        let host = Host::start(Fake::new(control.clone())).unwrap();
        let mut a = client(&host);
        let mut b = client(&host);
        command(&mut a, connect(1)).await;
        while control.connects.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        command(&mut a, connect(2)).await;
        assert_eq!(answer(&mut a, 2).await.kind, "error");
        command(&mut b, simple("getStatus", 3)).await;
        assert!(!answer(&mut b, 3).await.status.unwrap().is_running);
        control.block.store(false, Ordering::Release);
        assert!(answer(&mut a, 1).await.status.unwrap().is_running);
        assert_eq!(control.connects.load(Ordering::SeqCst), 1);
        assert!(host.shutdown());
    });
}

#[test]
fn incompatible_version_returns_id_and_closes_connection() {
    run(async {
        let host = Host::start(Fake::new(Arc::new(Control::default()))).unwrap();
        let mut pipe = client(&host);
        command(
            &mut pipe,
            json!({"contractVersion":6,"type":"getStatus","id":9}),
        )
        .await;
        let reply = read(&mut pipe).await;
        assert_eq!(reply.id, Some(9));
        assert_eq!(reply.error.unwrap().code, "version");
        assert!(
            timeout(Duration::from_secs(3), Message::read(&mut pipe))
                .await
                .unwrap()
                .unwrap()
                .is_none()
        );
        assert!(host.shutdown());
    });
}

#[test]
fn spontaneous_engine_exit_broadcast_without_active_command() {
    run(async {
        let control = Arc::new(Control::default());
        let host = Host::start(Fake::new(control.clone())).unwrap();
        let mut pipe = client(&host);
        command(&mut pipe, connect(1)).await;
        let _ = answer(&mut pipe, 1).await;
        control.crash.store(true, Ordering::SeqCst);
        loop {
            let m = read(&mut pipe).await;
            if m.kind == "status" && !m.status.unwrap().is_running {
                break;
            }
        }
        assert!(host.shutdown());
    });
}

#[test]
fn shutdown_cancels_pending_and_running_connect() {
    run(async {
        let control = Arc::new(Control::default());
        control.block.store(true, Ordering::SeqCst);
        let host = Host::start(Fake::new(control.clone())).unwrap();
        let mut a = client(&host);
        command(&mut a, connect(1)).await;
        while control.connects.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let mut b = client(&host);
        command(&mut b, connect(2)).await;
        host.request_shutdown();
        assert!(host.shutdown());
        assert_eq!(control.connects.load(Ordering::SeqCst), 1);
        assert_eq!(control.disconnects.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn partial_header_has_bounded_read_but_idle_client_does_not() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    rt.block_on(async {
        tokio::time::pause();
        let (mut client, mut server) = duplex(16);
        let work = tokio::spawn(async move { read_frame(&mut server).await });
        tokio::time::advance(Duration::from_secs(60)).await;
        assert!(!work.is_finished());
        client.write_all(&[1]).await.unwrap();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(31)).await;
        assert!(work.await.unwrap().is_err());
    });
}

#[test]
fn traffic_refreshes_snapshot_without_status_event() {
    let mut status = EngineStatus::stopped();
    status.is_running = true;
    let hub = Hub::new(status.clone());
    let (_, mut receiver, _) = hub.subscribe();
    status.traffic = Some(vec![nothing_vpn_protocol::TrafficSample {
        sent_bytes: 12,
        received_bytes: 34,
        observed_at_ms: 1,
    }]);
    hub.publish_status(status.clone());
    assert_eq!(hub.status().traffic, status.traffic);
    assert!(matches!(
        receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    hub.publish_status(EngineStatus::stopped());
    assert_eq!(receiver.try_recv().unwrap().kind, "status");
}
