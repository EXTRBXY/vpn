use crate::proxy::Proxy;
use nothing_vpn_protocol::{Command, EngineStatus, Mode};
use nothing_vpn_storage::{ConnectRequest, Error, ProxySnapshot, Result, Store};
use std::sync::Arc;
#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;

pub trait Engine {
    fn send(&mut self, command: Command<'_, ConnectRequest<'_>>) -> Result<EngineStatus>;
    fn stopped(&self) -> bool;
}

pub struct Connection<E, P> {
    store: Arc<Store>,
    engine: E,
    proxy: P,
    pub status: Option<EngineStatus>,
    pending_cleanup: bool,
    expected_proxy: Option<String>,
    pub available: bool,
}

const CHANGED: Error = Error::Invalid("Состояние VPN изменилось. Повторите действие.");
pub const RECOVERY: Error = Error::Invalid("Не удалось вернуть прокси. Повторяем попытку.");

impl<E: Engine, P: Proxy> Connection<E, P> {
    pub fn new(store: Arc<Store>, engine: E, proxy: P) -> Self {
        Self {
            store,
            engine,
            proxy,
            status: None,
            pending_cleanup: true,
            expected_proxy: None,
            available: false,
        }
    }
    pub fn running(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.is_running)
    }

    // При подхвате сессии после сбоя работающий mixed-inbound ещё не означает,
    // что WinINET настроен на этот адрес.
    pub fn proxy_missing(&mut self) -> bool {
        if !self
            .status
            .as_ref()
            .is_some_and(|s| s.is_running && s.mode == Mode::Proxy)
        {
            return false;
        }
        // При подхвате читаем порт один раз. До остановки смена порта запрещена хранилищем.
        if self.expected_proxy.is_none() {
            let Ok(settings) = self.store.load_settings() else {
                return true;
            };
            self.expected_proxy = Some(format!("127.0.0.1:{}", settings.value.local_mixed_port));
        }
        !self
            .proxy
            .read()
            .is_ok_and(|p| p.proxy_enable && p.proxy_server == self.expected_proxy)
    }

    fn restore(&mut self) -> Result<()> {
        let s = self.store.load_settings()?.value;
        if s.proxy_was_enabled_by_us {
            let current = self.proxy.read()?;
            let local = format!("127.0.0.1:{}", s.local_mixed_port);
            // Не затираем новый адрес, заданный пользователем после подключения.
            if current.proxy_server.as_deref() == Some(&local)
                || s.previous_proxy_settings
                    .as_ref()
                    .is_some_and(|p| p.proxy_server == current.proxy_server)
            {
                let previous = s.previous_proxy_settings.unwrap_or(ProxySnapshot {
                    proxy_enable: false,
                    ..current
                });
                self.proxy.apply(&previous)?;
            }
        }
        self.store.finish_session()
    }

    fn observe(&mut self, status: EngineStatus) -> Result<()> {
        if !status.is_running
            || status.mode != Mode::Proxy
            || self
                .status
                .as_ref()
                .is_none_or(|old| !old.same_connection(&status))
        {
            self.expected_proxy = None;
        }
        if status.is_running {
            self.pending_cleanup = true;
        }
        self.status = Some(status);
        if !self.running() && self.pending_cleanup {
            self.restore().map_err(|_| RECOVERY)?;
            self.pending_cleanup = false;
        }
        Ok(())
    }

    pub fn sync(&mut self) -> Result<()> {
        match self.engine.send(Command::GetStatus) {
            Ok(status) => {
                self.available = true;
                self.observe(status)
            }
            Err(error) => {
                self.available = false;
                // Потеря связи сама по себе не доказывает, что сессия завершилась.
                if self.engine.stopped() {
                    self.observe(EngineStatus::stopped())?;
                }
                Err(error)
            }
        }
    }

    pub fn launch(&mut self, options: &crate::startup::Startup) -> Result<()> {
        self.sync()?;
        let snapshot = self.store.snapshot()?;
        let profiles = &snapshot.profiles.value.visible;
        let requested = match &options.profile {
            Some(id) => Some(
                profiles
                    .iter()
                    .find(|p| p.id.eq_ignore_ascii_case(id))
                    .ok_or(Error::Invalid(
                        "Запрошенный профиль не найден. Выберите другой профиль.",
                    ))?
                    .id
                    .as_str(),
            ),
            None => None,
        };
        if self.running() {
            return Ok(());
        }
        self.store.select_for_launch(requested, options.mode)?;
        if options.start {
            let id = requested
                .or_else(|| snapshot.selected_index().map(|i| profiles[i].id.as_str()))
                .ok_or(Error::Invalid("Выберите профиль."))?;
            self.connect_selected(id)?;
        }
        Ok(())
    }

    pub fn connect(&mut self, id: &str) -> Result<()> {
        self.sync()?;
        if self.running() {
            return Err(CHANGED);
        }
        self.connect_selected(id)
    }

    fn connect_selected(&mut self, id: &str) -> Result<()> {
        let mut snapshot = self.store.snapshot()?;
        let i = snapshot
            .selected_index()
            .ok_or(Error::Invalid("Выберите профиль."))?;
        let p = &snapshot.profiles.value.visible[i];
        if !p.id.eq_ignore_ascii_case(id) {
            return Err(Error::Superseded);
        }
        let s = &mut snapshot.settings.value;
        let mode = match s.mode {
            nothing_vpn_storage::Mode::Proxy => Mode::Proxy,
            nothing_vpn_storage::Mode::Tun => Mode::Tun,
            nothing_vpn_storage::Mode::TunApps => Mode::TunApps,
        };
        let request = self.store.connect_request(p, s)?;
        let reply = self.engine.send(Command::Connect { request: &request });
        let status = match reply {
            Ok(status) => status,
            Err(error) => {
                // При тайм-ауте результат команды неизвестен. Не отправляем connect повторно.
                let _ = self.sync();
                return Err(error);
            }
        };
        let matches = status.is_running
            && status.mode == mode
            && status
                .profile_id
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case(id));
        self.observe(status)?;
        if !matches {
            return Err(CHANGED);
        }
        let setup = (|| {
            let previous = if mode == Mode::Proxy {
                Some(self.proxy.read()?)
            } else {
                None
            };
            self.store.begin_session(id, previous)?;
            if mode == Mode::Proxy {
                self.expected_proxy = Some(format!("127.0.0.1:{}", s.local_mixed_port));
                self.proxy.apply(&ProxySnapshot {
                    proxy_enable: true,
                    proxy_server: self.expected_proxy.clone(),
                    proxy_override: Some(s.proxy_override.clone()),
                })?;
            }
            Ok(())
        })();
        if let Err(error) = setup {
            let rollback = self.engine.send(Command::Disconnect);
            if let Ok(status) = rollback {
                self.observe(status)?;
                if !self.running() {
                    return Err(error);
                }
            }
            self.restore().map_err(|_| RECOVERY)?;
            return Err(Error::Invalid("Не удалось завершить откат. Проверьте VPN."));
        }
        Ok(())
    }

    // Паника не должна оставлять mixed-прокси и сессию службы: останавливаем VPN
    // и возвращаем WinINET, даже если обычное отключение не подтвердилось.
    pub fn halt(&mut self) {
        let _ = self.disconnect();
        if !self.running()
            && self
                .store
                .load_settings()
                .is_ok_and(|s| s.value.proxy_was_enabled_by_us)
        {
            let _ = self.restore();
        }
    }

    pub fn disconnect(&mut self) -> Result<()> {
        if let Err(error) = self.sync() {
            // Отсутствие установленной службы не блокирует обычный выход.
            if !self.running() && !self.pending_cleanup {
                return Ok(());
            }
            if self.status.is_none() && !self.store.load_settings()?.value.proxy_was_enabled_by_us {
                return Ok(());
            }
            return Err(error);
        }
        if !self.running() {
            return Ok(());
        }
        match self.engine.send(Command::Disconnect) {
            Ok(status) => {
                self.observe(status)?;
                if self.running() {
                    return Err(CHANGED);
                }
                Ok(())
            }
            Err(error) => {
                let _ = self.sync();
                if self.running() || self.pending_cleanup {
                    Err(error)
                } else {
                    Ok(())
                }
            }
        }
    }
}
