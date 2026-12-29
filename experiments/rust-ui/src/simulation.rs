//! Изоляция smoke-теста Slint и тестов сессии от реальной службы и HKCU.
use crate::{connection::Engine, proxy::Proxy};
use nothing_vpn_protocol::{Command, EngineStatus, Mode};
use nothing_vpn_storage::{ConnectRequest, Error, ProxySnapshot, Result};

pub struct Service {
    pub current: EngineStatus,
    pub next: EngineStatus,
    pub unavailable: bool,
    pub stopped: bool,
    pub refused: bool,
    pub starts: usize,
    pub stops: usize,
}

impl Service {
    pub fn new(id: String, mode: Mode) -> Self {
        Self {
            current: EngineStatus::stopped(),
            next: EngineStatus {
                is_running: true,
                mode,
                profile_id: Some(id),
                ..EngineStatus::stopped()
            },
            unavailable: false,
            stopped: false,
            refused: false,
            starts: 0,
            stops: 0,
        }
    }
}
impl Engine for Service {
    fn send(&mut self, command: Command<'_, ConnectRequest<'_>>) -> Result<EngineStatus> {
        if self.unavailable {
            return Err(Error::Unavailable);
        }
        match command {
            Command::Connect { .. } => {
                self.starts += 1;
                if self.refused {
                    return Err(Error::Unavailable);
                }
                self.current = self.next.clone();
            }
            Command::Disconnect => {
                self.stops += 1;
                if self.refused {
                    return Err(Error::Unavailable);
                }
                self.current = EngineStatus::stopped();
            }
            Command::GetStatus => {}
        }
        Ok(self.current.clone())
    }
    fn stopped(&self) -> bool {
        self.stopped
    }
}

#[derive(Default)]
pub struct Settings {
    pub value: ProxySnapshot,
    pub fail: bool,
    pub writes: usize,
    pub forbid: bool,
}
impl Proxy for Settings {
    fn read(&self) -> Result<ProxySnapshot> {
        assert!(!self.forbid);
        Ok(self.value.clone())
    }
    fn apply(&mut self, value: &ProxySnapshot) -> Result<()> {
        assert!(!self.forbid);
        self.writes += 1;
        self.value.proxy_server = value.proxy_server.clone();
        if std::mem::take(&mut self.fail) {
            return Err(Error::Write);
        }
        self.value = value.clone();
        Ok(())
    }
}
