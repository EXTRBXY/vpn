use crate::connection::Engine;
use nothing_vpn_protocol::windows_pipe::{PIPE, trusted_pipe};
use nothing_vpn_protocol::{Command, EngineStatus, Mode, QueryError, exchange};
use nothing_vpn_storage::{ConnectRequest, Error, Result as StoreResult};
use std::io;
use std::time::Duration;
use tokio::net::windows::named_pipe::NamedPipeClient;
use tokio::runtime::Builder;
use tokio::time::timeout;

pub fn log_pipe() -> Result<NamedPipeClient, &'static str> {
    trusted_pipe(PIPE)
}
const UNAVAILABLE: &str = "Служба Nothing VPN недоступна.";

pub fn check() -> &'static str {
    let Ok(runtime) = Builder::new_current_thread().enable_all().build() else {
        return UNAVAILABLE;
    };
    match runtime.block_on(read_status(PIPE)) {
        Ok(status) if !status.is_running => "Служба доступна. VPN отключён.",
        Ok(status) => match status.mode {
            Mode::Proxy => "VPN подключён в режиме прокси.",
            Mode::Tun => "VPN подключён в режиме TUN.",
            Mode::TunApps => "VPN подключён для выбранных приложений.",
        },
        Err(message) => message,
    }
}

async fn read_status(path: &str) -> Result<EngineStatus, &'static str> {
    request(&mut trusted_pipe(path)?, 1, Command::GetStatus).await
}

async fn request(
    pipe: &mut NamedPipeClient,
    id: i64,
    command: Command<'_, ConnectRequest<'_>>,
) -> Result<EngineStatus, &'static str> {
    let seconds = match command {
        Command::GetStatus => 3,
        Command::Connect { .. } => 60,
        Command::Disconnect => 15,
    };
    timeout(Duration::from_secs(seconds), exchange(pipe, id, command))
        .await
        .map_err(|_| "Служба не ответила вовремя.")?
        .map_err(|error| match error {
            QueryError::Version => "Версии клиента и службы несовместимы.",
            QueryError::InvalidRequest => "Запрос превышает лимит службы.",
            QueryError::InvalidResponse => "Некорректный ответ службы.",
            QueryError::Rejected => "Служба отклонила команду. Проверьте профиль и настройки.",
            QueryError::Transport => UNAVAILABLE,
        })
}

pub struct PipeEngine {
    client: Option<NamedPipeClient>,
    runtime: tokio::runtime::Runtime,
    id: i64,
}

impl PipeEngine {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            client: None,
            runtime: Builder::new_current_thread().enable_all().build()?,
            id: 0,
        })
    }
}

impl Engine for PipeEngine {
    fn send(&mut self, command: Command<'_, ConnectRequest<'_>>) -> StoreResult<EngineStatus> {
        self.id += 1;
        if self.client.is_none() {
            let _guard = self.runtime.enter();
            self.client = Some(trusted_pipe(PIPE).map_err(Error::Invalid)?);
        }
        let result =
            self.runtime
                .block_on(request(self.client.as_mut().unwrap(), self.id, command));
        // После обрыва не повторяем команду. Следующий запрос состояния откроет проверенный канал.
        if result.is_err() {
            self.client = None;
        }
        result.map_err(Error::Invalid)
    }

    fn stopped(&self) -> bool {
        use std::ptr::null;
        use windows_sys::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, GetLastError};
        use windows_sys::Win32::System::Services::*;
        let name: Vec<_> = "NothingVpn".encode_utf16().chain([0]).collect();
        unsafe {
            let manager = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
            if manager.is_null() {
                return false;
            }
            let service = OpenServiceW(manager, name.as_ptr(), SERVICE_QUERY_STATUS);
            let stopped = if service.is_null() {
                GetLastError() == ERROR_SERVICE_DOES_NOT_EXIST
            } else {
                let mut status = SERVICE_STATUS::default();
                let result = QueryServiceStatus(service, &mut status) != 0
                    && status.dwCurrentState == SERVICE_STOPPED;
                CloseServiceHandle(service);
                result
            };
            CloseServiceHandle(manager);
            stopped
        }
    }
}
