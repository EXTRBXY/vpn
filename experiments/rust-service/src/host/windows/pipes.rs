//! Восемь постоянных экземпляров канала. Имя занято до создания Runtime и не освобождается между клиентами.
use super::security::{Descriptor, PIPE_SDDL};
use crate::host::{HostHandle, serve_session};
use std::{io, time::Duration};
use tokio::{
    net::windows::named_pipe::{NamedPipeServer, PipeMode, ServerOptions},
    task::JoinSet,
};

const PIPE: &str = r"\\.\pipe\NothingVpn.Service";
const INSTANCES: usize = 8;
const BUFFER: u32 = 64 * 1024;

pub(super) fn create_service_pipes() -> io::Result<Vec<NamedPipeServer>> {
    create(PIPE, PIPE_SDDL, INSTANCES)
}

fn create(name: &str, sddl: &str, instances: usize) -> io::Result<Vec<NamedPipeServer>> {
    let descriptor = Descriptor::from_sddl(sddl)?;
    let mut sa = descriptor.attributes();
    let mut pipes = Vec::with_capacity(instances);
    for index in 0..instances {
        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(index == 0)
            .reject_remote_clients(true)
            .max_instances(instances)
            .pipe_mode(PipeMode::Byte)
            .in_buffer_size(BUFFER)
            .out_buffer_size(BUFFER);
        // Descriptor/SECURITY_ATTRIBUTES остаются валидны до возврата CreateNamedPipeW.
        let pipe = unsafe {
            options.create_with_security_attributes_raw(
                name,
                (&mut sa as *mut windows_sys::Win32::Security::SECURITY_ATTRIBUTES).cast(),
            )
        }?;
        pipes.push(pipe);
    }
    Ok(pipes)
}

/// Остановка отменяет все accept/read/write и закрывает handle, worker завершает VPN отдельно.
pub(super) async fn serve_pipes(
    pipes: Vec<NamedPipeServer>,
    host: HostHandle,
    stop: impl Fn() -> bool,
) -> io::Result<()> {
    let mut tasks: JoinSet<io::Result<()>> = JoinSet::new();
    for mut pipe in pipes {
        let host = host.clone();
        tasks.spawn(async move {
            loop {
                pipe.connect().await?;
                let _ = serve_session(&mut pipe, host.clone()).await;
                if let Err(e) = pipe.disconnect()
                    && e.raw_os_error()
                        != Some(windows_sys::Win32::Foundation::ERROR_PIPE_NOT_CONNECTED as i32)
                {
                    return Err(e);
                }
            }
        });
    }
    let outcome = loop {
        if stop() {
            break Ok(());
        }
        tokio::select! {
            _=tokio::time::sleep(Duration::from_millis(100))=>{},
            result=tasks.join_next()=>break match result{
                Some(Ok(Err(e)))=>Err(e),
                _=>Err(io::Error::other("Экземпляр канала прекратил работу"))
            },
        }
    };
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::OpenOptions,
        os::windows::{fs::OpenOptionsExt, io::IntoRawHandle},
    };
    use std::{mem::size_of, ptr::null_mut};
    use tokio::net::windows::named_pipe::NamedPipeClient;
    use windows_sys::Win32::{
        Security::*,
        Storage::FileSystem::{
            FILE_FLAG_OVERLAPPED, FILE_READ_DATA, FILE_WRITE_DATA, READ_CONTROL, SYNCHRONIZE,
        },
    };
    const TEST_SDDL: &str = "D:P(A;;GA;;;WD)";
    fn run(f: impl std::future::Future<Output = ()>) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(f);
    }
    #[test]
    fn production_pipe_acl_excludes_create_instance_and_remote() {
        let descriptor = Descriptor::from_sddl(PIPE_SDDL).unwrap();
        // Inspect the actual SDDL access masks; no privileged production pipe is created in CI.
        // Descriptor method yields SECURITY_ATTRIBUTES with self-relative SD.
        let sd = descriptor.attributes().lpSecurityDescriptor;
        let mut owner = null_mut();
        let mut defaulted = 0;
        assert_ne!(
            unsafe { GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) },
            0
        );
        assert_ne!(unsafe { IsWellKnownSid(owner, WinLocalSystemSid) }, 0);
        let mut acl = null_mut();
        let mut present = 0;
        assert_ne!(
            unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) },
            0
        );
        let mut info = ACL_SIZE_INFORMATION::default();
        assert_ne!(
            unsafe {
                GetAclInformation(
                    acl,
                    (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
                    size_of::<ACL_SIZE_INFORMATION>() as u32,
                    AclSizeInformation,
                )
            },
            0
        );
        let mut interactive = false;
        let mut denied_network = false;
        for i in 0..info.AceCount {
            let mut raw = null_mut();
            assert_ne!(unsafe { GetAce(acl, i, &mut raw) }, 0);
            let ace = unsafe { &*raw.cast::<ACCESS_ALLOWED_ACE>() };
            let sid = (&ace.SidStart as *const u32).cast_mut().cast();
            if unsafe { IsWellKnownSid(sid, WinInteractiveSid) } != 0 {
                assert_eq!(ace.Header.AceType, 0);
                assert_eq!(ace.Mask & 4, 0); // FILE_CREATE_PIPE_INSTANCE
                assert_eq!(ace.Mask & 0x00120003, 0x00120003); // SYNCHRONIZE, READ_CONTROL, data
                interactive = true;
            }
            if unsafe { IsWellKnownSid(sid, WinNetworkSid) } != 0 {
                assert_eq!(ace.Header.AceType, 1);
                denied_network = true;
            }
        }
        assert!(interactive && denied_network);
    }
    #[test]
    fn first_instance_cannot_join_foreign_pipe_and_instances_reuse() {
        run(async {
            let name = format!(
                r"\\.\pipe\NothingVpn.RustTest.{}",
                uuid::Uuid::new_v4().simple()
            );
            let pipes = create(&name, TEST_SDDL, 2).unwrap();
            assert!(create(&name, TEST_SDDL, 2).is_err());
            let pipe = &pipes[0];
            let open = || {
                let file = OpenOptions::new()
                    .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL | SYNCHRONIZE)
                    .custom_flags(FILE_FLAG_OVERLAPPED)
                    .open(&name)
                    .unwrap();
                unsafe { NamedPipeClient::from_raw_handle(file.into_raw_handle()) }.unwrap()
            };
            use tokio::io::AsyncWriteExt;
            for _ in 0..2 {
                let mut client = open();
                // The chosen instance is implementation-defined, use one of the two via select.
                let connected = tokio::select! {r=pipe.connect()=>{r.unwrap();pipe},r=pipes[1].connect()=>{r.unwrap();&pipes[1]}};
                client.write_all(b"ping").await.unwrap();
                let mut data = [0; 4];
                let mut offset = 0;
                while offset < data.len() {
                    connected.readable().await.unwrap();
                    match connected.try_read(&mut data[offset..]) {
                        Ok(0) => panic!("pipe closed"),
                        Ok(n) => offset += n,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                        Err(e) => panic!("{e}"),
                    }
                }
                assert_eq!(&data, b"ping");
                connected.disconnect().unwrap();
                drop(client);
            }
            assert!(create(&name, TEST_SDDL, 2).is_err());
            drop(pipes);
            // IOCP can retain the final overlapped handle until cancellation completes.
            // Keep the first-instance flag on every attempt; wait only for our test name to be released.
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    match create(&name, TEST_SDDL, 2) {
                        Ok(new_pipes) => {
                            drop(new_pipes);
                            break;
                        }
                        Err(e) if matches!(e.raw_os_error(), Some(5 | 231)) => {
                            tokio::time::sleep(Duration::from_millis(20)).await
                        }
                        Err(e) => panic!("rebind: {e}"),
                    }
                }
            })
            .await
            .expect("test pipe not released after closing instances");
        });
    }
}
