//! Общий клиент проверки подлинности LocalSystem до отправки первого байта.
use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};
use std::ptr::null_mut;
use tokio::net::windows::named_pipe::NamedPipeClient;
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

pub const PIPE: &str = r"\\.\pipe\NothingVpn.Service";
pub const UNAVAILABLE: &str = "Служба Connecting Bridge недоступна.";
const UNTRUSTED: &str = "Не удалось подтвердить подлинность службы. Запрос не отправлен.";

fn open_pipe(path: &str) -> io::Result<std::fs::File> {
    // GENERIC_WRITE включает право создания экземпляров канала, которого нет у обычного пользователя.
    OpenOptions::new()
        .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL | SYNCHRONIZE)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)
}

pub fn trusted_pipe(path: &str) -> Result<NamedPipeClient, &'static str> {
    let pipe = open_pipe(path).map_err(|_| UNAVAILABLE)?;
    if !verify_server(pipe.as_raw_handle()) {
        return Err(UNTRUSTED);
    }

    // Дескриптор открыт для overlapped I/O и передаётся Tokio в единоличное владение.
    unsafe { NamedPipeClient::from_raw_handle(pipe.into_raw_handle()) }.map_err(|_| UNAVAILABLE)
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
    use std::time::Duration;
    use tokio::io::AsyncReadExt;
    use tokio::net::windows::named_pipe::ServerOptions;
    use tokio::{runtime::Builder, time::timeout};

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
                let client = tokio::spawn(async move { trusted_pipe(&path).err() });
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
