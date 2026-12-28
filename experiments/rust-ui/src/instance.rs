//! Канал окна WPF, не канал привилегированной службы. Одно соединение — один запуск.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::thread;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
use tokio::runtime::Builder;
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_PIPE_BUSY, GENERIC_ALL, GetLastError},
    Security::{
        ACL_REVISION, AddAccessAllowedAce, GetTokenInformation, InitializeAcl,
        InitializeSecurityDescriptor, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SECURITY_MAX_SID_SIZE, SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::SECURITY_IDENTIFICATION,
    System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken},
};

const LIMIT: usize = 128 * 1024;
const WAIT: Duration = Duration::from_millis(650);

pub struct Primary {
    stop: Option<oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
    _mutex: OwnedHandle,
}

impl Drop for Primary {
    fn drop(&mut self) {
        // Освободить канал до мьютекса, в том числе перед запуском установщика.
        self.stop.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn acquire(
    app: &str,
    args: &[String],
    receive: impl Fn(Vec<String>) + Send + 'static,
) -> io::Result<Option<Primary>> {
    let name: Vec<_> = format!(r"Global\{app}").encode_utf16().chain([0]).collect();
    let (mutex, exists) = unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        (OwnedHandle::from_raw_handle(handle), exists)
    };
    let path = format!(r"\\.\pipe\{app}.pipe");
    let runtime = Builder::new_current_thread().enable_all().build()?;
    if exists {
        drop(mutex);
        // Как в WPF, при недоступном канале второй экземпляр тоже завершается.
        // Нельзя повторять запись после тайм-аута: команда уже могла дойти.
        let _ = runtime.block_on(forward(&path, args));
        return Ok(None);
    }
    let server = {
        let _entered = runtime.enter();
        create_server(&path)?
    };
    let (stop, closed) = oneshot::channel();
    let worker = thread::Builder::new()
        .name("desktop-pipe".into())
        .spawn(move || {
            runtime.spawn(async move {
                let mut pipe = server;
                loop {
                    if pipe.connect().await.is_ok() {
                        if let Ok(Ok(args)) =
                            timeout(Duration::from_secs(2), read_args(&mut pipe)).await
                        {
                            receive(args);
                        }
                    }
                    if pipe.disconnect().is_err() {
                        sleep(Duration::from_millis(20)).await;
                    }
                }
            });
            let _ = runtime.block_on(closed);
        })?;
    Ok(Some(Primary {
        stop: Some(stop),
        worker: Some(worker),
        _mutex: mutex,
    }))
}

async fn forward(path: &str, args: &[String]) -> io::Result<()> {
    let mut bytes = vec![];
    for arg in args {
        if arg.contains(['\r', '\n']) || bytes.len() + arg.len() + 2 > LIMIT {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        bytes.extend(arg.as_bytes());
        bytes.extend(b"\r\n");
    }
    timeout(WAIT, async {
        loop {
            match ClientOptions::new()
                .read(false)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(path)
            {
                Ok(mut pipe) => return pipe.write_all(&bytes).await,
                Err(e)
                    if e.kind() == io::ErrorKind::NotFound
                        || e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) =>
                {
                    sleep(Duration::from_millis(10)).await
                }
                Err(e) => return Err(e),
            }
        }
    })
    .await?
}

async fn read_args(pipe: &mut NamedPipeServer) -> io::Result<Vec<String>> {
    let mut bytes = vec![];
    pipe.take(LIMIT as u64 + 1).read_to_end(&mut bytes).await?;
    if bytes.len() > LIMIT || (!bytes.is_empty() && !bytes.ends_with(b"\n")) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(text.lines().map(String::from).collect())
}

fn create_server(path: &str) -> io::Result<NamedPipeServer> {
    // Только SID пользователя процесса. Буферы пользовательского SID, ACL и дескриптора
    // остаются действительными до возврата CreateNamedPipeW.
    #[repr(C)]
    struct UserBuffer {
        user: TOKEN_USER,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut user = std::mem::MaybeUninit::<UserBuffer>::uninit();
        let mut written = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of::<UserBuffer>() as u32,
            &mut written,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut acl = [0u32; 32];
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        let sd = std::ptr::addr_of_mut!(descriptor).cast();
        if InitializeAcl(
            acl.as_mut_ptr().cast(),
            size_of_val(&acl) as u32,
            ACL_REVISION,
        ) == 0
            || AddAccessAllowedAce(
                acl.as_mut_ptr().cast(),
                ACL_REVISION,
                GENERIC_ALL,
                (*user.as_ptr()).user.User.Sid,
            ) == 0
            || InitializeSecurityDescriptor(sd, 1) == 0
            || SetSecurityDescriptorDacl(sd, 1, acl.as_ptr().cast(), 0) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .access_outbound(false)
            .reject_remote_clients(true)
            .in_buffer_size(LIMIT as u32)
            .create_with_security_attributes_raw(path, std::ptr::addr_of_mut!(sa).cast())
    }
}
