//! Синхронный владелец сессии. Будущий SCM-хост вызывает команды и poll последовательно
//! в одном рабочем потоке, не блокируя чтение каналов. Не регистрирует службу.
mod files;
#[cfg(any(windows, test))]
mod output;
#[cfg(test)]
mod tests;
mod traffic;
#[cfg(windows)]
pub mod windows;

use crate::{
    Command, Rejection,
    config::{self, LocalSocksUpstream},
    connect::{ConnectRequest, Engine},
};
use files::SessionFiles;
use nothing_vpn_protocol::{CONTRACT_VERSION, EngineStatus, Mode};
use std::{
    collections::VecDeque,
    io,
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

const CHECK: Duration = Duration::from_secs(5);
const START: Duration = Duration::from_secs(5);
const STOP: Duration = Duration::from_secs(5);
const STEP: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeError {
    InvalidRequest,
    UnsafeDirectory,
    Executable,
    WriteConfig,
    Start,
    Check,
    Readiness,
    Stop,
    Cleanup,
    ProcessState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    SingBox,
    Xray,
}

/// Только статические сообщения/типизированные события. Не содержат профиля и stdout/stderr.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    SessionStarting,
    Checking(Program),
    Starting(Program),
    Connected,
    UnexpectedExit(Program),
    Stopped,
    Failure(RuntimeError),
}

pub struct LogLine {
    pub program: Program,
    pub level: &'static str,
    pub text: String,
}

pub trait ManagedProcess {
    fn drain_logs(&mut self) -> Vec<LogLine> {
        Vec::new()
    }
    fn exit_code(&mut self) -> io::Result<Option<u32>>;
    fn owns_listener(&mut self, port: u16) -> io::Result<bool>;
    /// Доверенный единственный loopback listener ядра, за вычетом mixed-inbound.
    fn traffic_port(&mut self, _mixed: Option<u16>) -> io::Result<Option<u16>> {
        Ok(None)
    }
    /// Успех означает, что весь Job/дерево завершилось. При ошибке handle остаётся у оркестратора.
    fn stop(&mut self, timeout: Duration) -> io::Result<()>;
}

pub trait Backend {
    type Child: ManagedProcess;
    fn traffic_enabled(&self) -> bool {
        false
    }
    /// Только фиксированные имена в доверенном каталоге установки.
    fn executable(&self, program: Program) -> io::Result<PathBuf>;
    /// Дочерний процесс должен быть привязан к своей группе до выполнения кода.
    fn spawn(&mut self, program: Program, check: bool, config: &Path) -> io::Result<Self::Child>;
    fn probe(&mut self, port: u16) -> bool {
        TcpStream::connect_timeout(
            &SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(100),
        )
        .is_ok()
    }
    fn pause(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
    fn now(&self) -> Instant {
        Instant::now()
    }
}

struct Active<C> {
    status: EngineStatus,
    files: SessionFiles,
    sing_box: Option<C>,
    xray: Option<C>,
    check: Option<C>,
    requires_xray: bool,
    ready: bool,
    telemetry: Option<traffic::Endpoint>,
    capture: Option<traffic::Capture>,
    next_capture: Instant,
    mixed: Option<u16>,
}

impl<C> Active<C> {
    fn has_process(&self) -> bool {
        self.sing_box.is_some() || self.xray.is_some() || self.check.is_some()
    }
}

pub struct Runtime<B: Backend> {
    backend: B,
    root: PathBuf,
    active: Option<Active<B::Child>>,
    events: VecDeque<Event>,
    logs: VecDeque<LogLine>,
    shutdown: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

impl<B: Backend> Runtime<B> {
    /// root уже защищён ACL SYSTEM/Administrators будущим SCM-хостом.
    /// Клиент v5 никогда не выбирает root.
    pub fn new(backend: B, root: PathBuf) -> Result<Self, RuntimeError> {
        files::validate_dir(&root)?;
        Ok(Self {
            backend,
            root,
            active: None,
            events: VecDeque::new(),
            logs: VecDeque::new(),
            shutdown: None,
        })
    }

    pub fn set_shutdown_flag(&mut self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.shutdown = Some(flag);
    }
    fn stopping(&self) -> bool {
        self.shutdown
            .as_ref()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
    }
    fn ensure_not_stopping(&self) -> Result<(), RuntimeError> {
        if self.stopping() {
            Err(RuntimeError::Start)
        } else {
            Ok(())
        }
    }
    pub fn drain_events(&mut self) -> impl Iterator<Item = Event> + '_ {
        self.events.drain(..)
    }
    pub fn drain_logs(&mut self) -> impl Iterator<Item = LogLine> + '_ {
        if let Some(active) = self.active.as_mut() {
            for child in [&mut active.check, &mut active.sing_box, &mut active.xray]
                .into_iter()
                .flatten()
            {
                append_logs(&mut self.logs, child.drain_logs());
            }
        }
        self.logs.drain(..)
    }
    fn emit(&mut self, event: Event) {
        if self.events.len() >= 256 {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    /// Не сообщаем "stopped", пока не подтверждён выход всех удерживаемых процессов.
    pub fn status(&self) -> EngineStatus {
        self.active
            .as_ref()
            .filter(|a| a.has_process())
            .map(|a| {
                let mut status = a.status.clone();
                if a.ready {
                    status.traffic = a.capture.as_ref().and_then(traffic::Capture::current);
                }
                status
            })
            .unwrap_or_else(EngineStatus::stopped)
    }

    pub fn execute(&mut self, command: Command) -> Result<EngineStatus, Rejection> {
        let result = match command {
            Command::Connect { request, .. } => self.connect(*request),
            Command::Disconnect => self.disconnect(),
            Command::GetStatus => {
                let _ = self.poll();
                Ok(self.status())
            }
        };
        result.map_err(|_| Rejection::Failed)
    }

    pub fn connect(&mut self, mut request: ConnectRequest) -> Result<EngineStatus, RuntimeError> {
        self.ensure_not_stopping()?;
        let engine = request.validate().ok_or(RuntimeError::InvalidRequest)?;
        let mode = request.mode;
        let mixed_port = request.local_mixed_port;
        let profile_id = request.profile.id.clone();
        let _singbox = self
            .backend
            .executable(Program::SingBox)
            .map_err(|_| RuntimeError::Executable)?;
        let requires_xray = engine == Engine::Xray;
        let xray_exe = if requires_xray {
            Some(
                self.backend
                    .executable(Program::Xray)
                    .map_err(|_| RuntimeError::Executable)?,
            )
        } else {
            None
        };
        let session = self
            .root
            .join(format!("session-{}", Uuid::new_v4().simple()));
        // Одноразовые секреты, не попадают в журнал; резервируем локальный порт до запуска.
        let reservation = if requires_xray {
            Some(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| RuntimeError::Readiness)?)
        } else {
            None
        };
        let port = reservation
            .as_ref()
            .map(|l| l.local_addr().map(|a| a.port()))
            .transpose()
            .map_err(|_| RuntimeError::Readiness)?;
        let username = Uuid::new_v4().simple().to_string();
        let password = Uuid::new_v4().simple().to_string();
        let upstream = match (&xray_exe, port) {
            (Some(exe), Some(port)) => Some(LocalSocksUpstream {
                port,
                username: &username,
                password: &password,
                process_path: exe.to_str().ok_or(RuntimeError::Executable)?,
            }),
            _ => None,
        };
        let mut plan = config::generate(request, &session, upstream.as_ref())
            .map_err(|_| RuntimeError::InvalidRequest)?;
        let telemetry = self.backend.traffic_enabled().then(traffic::Endpoint::new);
        if let Some(endpoint) = telemetry.as_ref() {
            endpoint.configure(&mut plan.sing_box);
        }
        // Проверяем новый запрос/план до остановки текущего. При отказе остановки сохраняем старый.
        self.disconnect()?;
        self.logs.clear();
        self.ensure_not_stopping()?;
        let files = SessionFiles::create(session)?;
        self.active = Some(Active {
            status: EngineStatus {
                contract_version: CONTRACT_VERSION,
                is_running: true,
                mode,
                profile_id: Some(profile_id),
                traffic: None,
            },
            files,
            sing_box: None,
            xray: None,
            check: None,
            requires_xray,
            ready: false,
            telemetry,
            capture: None,
            next_capture: self.backend.now(),
            mixed: (mode == Mode::Proxy).then_some(mixed_port as u16),
        });
        self.emit(Event::SessionStarting);
        let result = (|| {
            self.active.as_mut().unwrap().files.write_plan(plan)?;
            if requires_xray {
                self.check(Program::Xray)?;
                drop(reservation);
                self.start(Program::Xray)?;
                self.wait_ready(Program::Xray, port)?;
            }
            self.check(Program::SingBox)?;
            self.start(Program::SingBox)?;
            self.wait_ready(
                Program::SingBox,
                if mode == Mode::Proxy {
                    Some(mixed_port as u16)
                } else {
                    None
                },
            )?;
            self.ensure_running(Program::SingBox)?;
            if requires_xray {
                self.ensure_running(Program::Xray)?;
            }
            self.active.as_mut().unwrap().ready = true;
            Ok(())
        })();
        if let Err(error) = result {
            self.emit(Event::Failure(error));
            // Ошибка очистки/остановки не скрывает стартовую ошибку, состояние остаётся для retry.
            let _ = self.disconnect();
            return Err(error);
        }
        self.emit(Event::Connected);
        Ok(self.status())
    }

    fn config_path(&self, program: Program) -> PathBuf {
        self.active.as_ref().unwrap().files.config(program)
    }

    fn check(&mut self, program: Program) -> Result<(), RuntimeError> {
        self.ensure_not_stopping()?;
        self.emit(Event::Checking(program));
        let path = self.config_path(program);
        let process = self
            .backend
            .spawn(program, true, &path)
            .map_err(|_| RuntimeError::Start)?;
        self.active.as_mut().unwrap().check = Some(process);
        let deadline = self.backend.now() + CHECK;
        loop {
            self.ensure_not_stopping()?;
            let code = self
                .active
                .as_mut()
                .unwrap()
                .check
                .as_mut()
                .unwrap()
                .exit_code()
                .map_err(|_| RuntimeError::ProcessState)?;
            if let Some(code) = code {
                stop_slot(&mut self.active.as_mut().unwrap().check, &mut self.logs)?;
                return if code == 0 {
                    Ok(())
                } else {
                    Err(RuntimeError::Check)
                };
            }
            if self.backend.now() >= deadline {
                return Err(RuntimeError::Check);
            }
            self.backend.pause(STEP);
        }
    }

    fn start(&mut self, program: Program) -> Result<(), RuntimeError> {
        self.ensure_not_stopping()?;
        self.emit(Event::Starting(program));
        let path = self.config_path(program);
        let process = self
            .backend
            .spawn(program, false, &path)
            .map_err(|_| RuntimeError::Start)?;
        *self.child_slot(program) = Some(process);
        Ok(())
    }

    fn child_slot(&mut self, program: Program) -> &mut Option<B::Child> {
        let a = self.active.as_mut().unwrap();
        match program {
            Program::SingBox => &mut a.sing_box,
            Program::Xray => &mut a.xray,
        }
    }

    fn ensure_running(&mut self, program: Program) -> Result<(), RuntimeError> {
        match self
            .child_slot(program)
            .as_mut()
            .ok_or(RuntimeError::ProcessState)?
            .exit_code()
        {
            Ok(None) => Ok(()),
            Ok(Some(_)) => Err(RuntimeError::Start),
            Err(_) => Err(RuntimeError::ProcessState),
        }
    }

    fn wait_ready(&mut self, program: Program, port: Option<u16>) -> Result<(), RuntimeError> {
        let began = self.backend.now();
        let deadline = began + START;
        loop {
            self.ensure_not_stopping()?;
            self.ensure_running(program)?;
            if program == Program::SingBox && self.active.as_ref().unwrap().requires_xray {
                self.ensure_running(Program::Xray)?;
            }
            // Для TUN не открываем тестовый порт и не подключаемся наружу: лишь короткое окно обнаружения раннего выхода.
            let ready = match port {
                None => self.backend.now().duration_since(began) >= Duration::from_millis(250),
                Some(port) => {
                    let owned = self
                        .child_slot(program)
                        .as_mut()
                        .ok_or(RuntimeError::ProcessState)?
                        .owns_listener(port)
                        .map_err(|_| RuntimeError::ProcessState)?;
                    owned && self.backend.probe(port)
                }
            };
            if ready {
                return self.ensure_running(program);
            }
            if self.backend.now() >= deadline {
                return Err(RuntimeError::Readiness);
            }
            self.backend.pause(STEP);
        }
    }

    pub fn disconnect(&mut self) -> Result<EngineStatus, RuntimeError> {
        let Some(active) = self.active.as_mut() else {
            return Ok(EngineStatus::stopped());
        };
        active.ready = false;
        active.capture.take();
        // Пробуем остановить оба движка даже при отказе одного. Не теряем handle и не удаляем конфиги.
        let a = stop_slot(&mut active.check, &mut self.logs);
        let b = stop_slot(&mut active.sing_box, &mut self.logs);
        let c = stop_slot(&mut active.xray, &mut self.logs);
        if a.is_err() || b.is_err() || c.is_err() {
            self.emit(Event::Failure(RuntimeError::Stop));
            return Err(RuntimeError::Stop);
        }
        if let Err(e) = active.files.cleanup() {
            self.emit(Event::Failure(e));
            return Err(e);
        }
        self.active = None;
        self.emit(Event::Stopped);
        Ok(EngineStatus::stopped())
    }

    /// SCM-хост вызывает в простое и до чтения статуса; никаких фоновых потоков, меняющих состояние.
    /// Выход одного движка инициирует остановку обоих, а не только обновление UI.
    pub fn poll(&mut self) -> Result<EngineStatus, RuntimeError> {
        let Some(a) = self.active.as_ref() else {
            return Ok(EngineStatus::stopped());
        };
        if !a.ready {
            return self.disconnect();
        }
        let required = if a.requires_xray {
            &[Program::SingBox, Program::Xray][..]
        } else {
            &[Program::SingBox][..]
        };
        for &program in required {
            match self
                .child_slot(program)
                .as_mut()
                .ok_or(RuntimeError::ProcessState)?
                .exit_code()
            {
                Ok(None) => {}
                Ok(Some(_)) => {
                    self.emit(Event::UnexpectedExit(program));
                    return self.disconnect();
                }
                Err(_) => {
                    self.emit(Event::Failure(RuntimeError::ProcessState));
                    return self.disconnect();
                }
            }
        }
        self.poll_traffic();
        Ok(self.status())
    }
    fn poll_traffic(&mut self) {
        let now = self.backend.now();
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if !active.ready
            || active.telemetry.is_none()
            || active.capture.as_ref().is_some_and(|c| !c.finished())
            || now < active.next_capture
        {
            return;
        }
        active.capture.take();
        active.next_capture = now + Duration::from_secs(3);
        // Ошибка измерения не должна отменять подключение. Никаких внешних запросов.
        if let Some(child) = active.sing_box.as_mut() {
            if let Ok(Some(port)) = child.traffic_port(active.mixed) {
                if child.owns_listener(port).unwrap_or(false) {
                    active.capture =
                        traffic::Capture::start(active.telemetry.as_ref().unwrap(), port);
                }
            }
        }
    }
}

fn append_logs(queue: &mut VecDeque<LogLine>, rows: Vec<LogLine>) {
    for row in rows {
        if queue.len() >= 256 {
            queue.pop_front();
        }
        queue.push_back(row);
    }
}

fn stop_slot<C: ManagedProcess>(
    slot: &mut Option<C>,
    logs: &mut VecDeque<LogLine>,
) -> Result<(), RuntimeError> {
    if let Some(child) = slot {
        let result = child.stop(STOP);
        append_logs(logs, child.drain_logs());
        result.map_err(|_| RuntimeError::Stop)?;
        if child
            .exit_code()
            .map_err(|_| RuntimeError::ProcessState)?
            .is_none()
        {
            return Err(RuntimeError::Stop);
        }
    }
    *slot = None;
    Ok(())
}
