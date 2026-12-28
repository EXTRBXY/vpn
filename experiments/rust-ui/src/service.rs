use crate::connection::Engine;
use nothing_vpn_protocol::{Command, EngineStatus, Mode, QueryError, exchange};
use nothing_vpn_storage::{ConnectRequest, Error, Result as StoreResult};
use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};
use std::ptr::null_mut;
use std::time::Duration;
use tokio::net::windows::named_pipe::NamedPipeClient;
use tokio::runtime::Builder;
use tokio::time::timeout;
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE, LocalFree},
    Security::{
        Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT},
        GetTokenInformation, IsWellKnownSid, OWNER_SECURITY_INFORMATION, SECURITY_MAX_SID_SIZE,
        TOKEN_QUERY, TOKEN_USER, TokenUser, WinLocalSystemSid,
    },
    Storage::FileSystem::{
        FILE_FLAG_OVERLAPPED, FILE_READ_DATA, FILE_WRITE_DATA, READ_CONTROL,
        SECURITY_IDENTIFICATION, SYNCHRONIZE,
    },
    System::{
        Pipes::{GetNamedPipeServerProcessId, GetNamedPipeServerSessionId},
        Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

const PIPE: &str = r"\\.\pipe\NothingVpn.Service";
pub fn log_pipe() -> Result<NamedPipeClient, &'static str> {
    trusted_pipe(PIPE)
}
const UNAVAILABLE: &str = "Служба Nothing VPN недоступна.";
const UNTRUSTED: &str = "Не удалось подтвердить подлинность службы. Запрос не отправлен.";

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

fn open_pipe(path: &str) -> io::Result<std::fs::File> {
    // GENERIC_WRITE включает право создания экземпляров канала, которого нет у обычного пользователя.
    OpenOptions::new()
        .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL | SYNCHRONIZE)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)
}

fn trusted_pipe(path: &str) -> Result<NamedPipeClient, &'static str> {
    let pipe = open_pipe(path).map_err(|_| UNAVAILABLE)?;
    if !verify_server(pipe.as_raw_handle()) {
        return Err(UNTRUSTED);
    }

    // Дескриптор открыт для overlapped I/O и передаётся Tokio в единоличное владение.
    unsafe { NamedPipeClient::from_raw_handle(pipe.into_raw_handle()) }.map_err(|_| UNAVAILABLE)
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

fn verify_server(pipe: HANDLE) -> bool {
    let mut descriptor = null_mut();
    let mut owner = null_mut();
    let mut session = u32::MAX;
    let mut pid = 0;
    // owner принадлежит буферу descriptor. Проверяем SID до освобождения буфера.
    unsafe {
        if GetSecurityInfo(
            pipe,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let system_owner = !owner.is_null() && IsWellKnownSid(owner, WinLocalSystemSid) != 0;
        LocalFree(descriptor);
        system_owner
            && GetNamedPipeServerSessionId(pipe, &mut session) != 0
            && session == 0
            && GetNamedPipeServerProcessId(pipe, &mut pid) != 0
            && pid != 0
            && system_process(pid)
    }
}

fn system_process(pid: u32) -> bool {
    // Процесс SYSTEM может быть недоступен обычному пользователю. Только отказ в доступе
    // допустим после проверки владельца канала и сеанса 0 (ADR-0001).
    let denied = || io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED as i32);
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return denied();
        }
        let process = OwnedHandle::from_raw_handle(handle);
        let mut handle = null_mut();
        if OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut handle) == 0 {
            return denied();
        }
        let token = OwnedHandle::from_raw_handle(handle);
        // Буфер выровнен под TOKEN_USER и вмещает встроенную копию SID максимальной длины.
        #[repr(C)]
        struct UserBuffer {
            user: TOKEN_USER,
            sid: [u8; SECURITY_MAX_SID_SIZE as usize],
        }
        let mut buffer = std::mem::MaybeUninit::<UserBuffer>::uninit();
        let mut written = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of::<UserBuffer>() as u32,
            &mut written,
        ) == 0
            || written < size_of::<TOKEN_USER>() as u32
        {
            return false;
        }
        let sid = (*buffer.as_ptr()).user.User.Sid;
        !sid.is_null() && IsWellKnownSid(sid, WinLocalSystemSid) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::windows::named_pipe::ServerOptions;

    #[test]
    fn client_access_rights_allow_reading_server_identity() {
        let path = format!(r"\\.\pipe\NothingVpn.metadata.{}", std::process::id());
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let _guard = runtime.enter();
        let _server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&path)
            .unwrap();
        let client = open_pipe(&path).unwrap();
        let mut session = u32::MAX;
        let mut pid = 0;
        unsafe {
            assert_ne!(
                GetNamedPipeServerSessionId(client.as_raw_handle(), &mut session),
                0
            );
            assert_ne!(
                GetNamedPipeServerProcessId(client.as_raw_handle(), &mut pid),
                0
            );
        }
        assert_ne!(session, u32::MAX);
        assert_eq!(pid, std::process::id());
    }

    #[test]
    fn rejects_user_owned_server_before_writing_anything() {
        let path = format!(r"\\.\pipe\NothingVpn.test.{}", std::process::id());
        Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let mut pipe = ServerOptions::new()
                    .first_pipe_instance(true)
                    .create(&path)
                    .unwrap();
                let client = tokio::spawn(async move { read_status(&path).await.err() });
                timeout(Duration::from_secs(3), pipe.connect())
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(client.await.unwrap(), Some(UNTRUSTED));
                let mut buf = [0; 1];
                let read = timeout(Duration::from_secs(3), pipe.read(&mut buf))
                    .await
                    .unwrap();
                assert!(
                    matches!(read, Ok(0))
                        || read.is_err_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
                );
            });
    }
}
