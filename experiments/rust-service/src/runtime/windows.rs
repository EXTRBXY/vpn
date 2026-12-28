//! Windows 10+: Job Object задаётся при CreateProcessW через JOB_LIST.
//! Нет промежутка между запуском пользовательского кода и AssignProcessToJobObject.
use super::{
    Backend, LogLine, ManagedProcess, Program,
    output::{Queue, Redactor, pump},
};
use std::{
    fs, io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_INSUFFICIENT_BUFFER, GENERIC_READ, GENERIC_WRITE, HANDLE, HANDLE_FLAG_INHERIT,
        INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP_STATE_LISTEN, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
        TCP_TABLE_OWNER_PID_LISTENER,
    },
    Networking::WinSock::AF_INET,
    Security::SECURITY_ATTRIBUTES,
    Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
    System::{
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
            QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        },
        Pipes::CreatePipe,
        Threading::{
            CREATE_NO_WINDOW, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
            LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
            STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

pub struct WindowsBackend {
    install_dir: PathBuf,
}
impl WindowsBackend {
    /// install_dir принадлежит установщику и защищён ACL. Не принимать из контракта v5.
    pub fn new(install_dir: PathBuf) -> io::Result<Self> {
        super::files::validate_dir(&install_dir)
            .map_err(|_| io::Error::other("Недоверенный каталог установки"))?;
        Ok(Self { install_dir })
    }
}
impl Backend for WindowsBackend {
    type Child = WindowsProcess;
    fn executable(&self, p: Program) -> io::Result<PathBuf> {
        let path = self.install_dir.join(match p {
            Program::SingBox => "sing-box.exe",
            Program::Xray => "xray.exe",
        });
        use std::os::windows::fs::MetadataExt;
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Недоверенный исполняемый файл"));
        }
        Ok(path)
    }
    fn spawn(&mut self, p: Program, check: bool, config: &Path) -> io::Result<WindowsProcess> {
        let exe = self.executable(p)?;
        if !config.is_absolute() {
            return Err(io::Error::other(
                "Конфигурация должна иметь абсолютный путь",
            ));
        }
        let mut args = match (p, check) {
            (Program::SingBox, true) => vec!["check"],
            (Program::Xray, true) => vec!["run", "-test"],
            (_, false) => vec!["run"],
        }
        .into_iter()
        .map(std::ffi::OsString::from)
        .collect::<Vec<_>>();
        args.push("-c".into());
        args.push(config.as_os_str().to_owned());
        let json: serde_json::Value = serde_json::from_slice(&fs::read(config)?)
            .map_err(|_| io::Error::other("Некорректный конфиг"))?;
        WindowsProcess::spawn(&exe, &args, p, Redactor::from_config(&json))
    }
}

pub struct WindowsProcess {
    process: OwnedHandle,
    pid: u32,
    job: OwnedHandle,
    logs: Queue,
    reader: Option<std::thread::JoinHandle<()>>,
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}
fn checked(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn wide(value: &std::ffi::OsStr) -> io::Result<Vec<u16>> {
    let mut value: Vec<_> = value.encode_wide().collect();
    if value.contains(&0) {
        return Err(io::Error::other("NUL в аргументе"));
    }
    value.push(0);
    Ok(value)
}
/// CRT escaping: обратные косые перед кавычкой и концом quoted argument удваиваются.
fn quote(arg: &std::ffi::OsStr, out: &mut Vec<u16>) -> io::Result<()> {
    out.push(b'"' as u16);
    let mut slashes = 0usize;
    for c in arg.encode_wide() {
        if c == 0 {
            return Err(io::Error::other("NUL в аргументе"));
        }
        if c == b'\\' as u16 {
            slashes += 1;
            continue;
        }
        if c == b'"' as u16 {
            out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2 + 1));
        } else {
            out.extend(std::iter::repeat_n(b'\\' as u16, slashes));
        }
        slashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    out.push(b'"' as u16);
    Ok(())
}

struct Attributes {
    memory: Vec<usize>,
    initialized: bool,
}
impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size);
        }
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut value = Self {
            memory: vec![0; size.div_ceil(size_of::<usize>())],
            initialized: false,
        };
        checked(unsafe { InitializeProcThreadAttributeList(value.ptr(), count, 0, &mut size) })?;
        value.initialized = true;
        Ok(value)
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.memory.as_mut_ptr().cast()
    }
    // Значения должны жить до DeleteProcThreadAttributeList.
    fn list(&mut self, attribute: u32, handles: &[HANDLE]) -> io::Result<()> {
        checked(unsafe {
            UpdateProcThreadAttribute(
                self.ptr(),
                0,
                attribute as usize,
                handles.as_ptr().cast(),
                std::mem::size_of_val(handles),
                null_mut(),
                null(),
            )
        })
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        if self.initialized {
            unsafe {
                DeleteProcThreadAttributeList(self.ptr());
            }
        }
    }
}

impl WindowsProcess {
    fn spawn(
        exe: &Path,
        args: &[std::ffi::OsString],
        program: Program,
        redactor: Redactor,
    ) -> io::Result<Self> {
        let cwd = exe
            .parent()
            .ok_or_else(|| io::Error::other("Нет каталога exe"))?;
        let exe_w = wide(exe.as_os_str())?;
        let cwd_w = wide(cwd.as_os_str())?;
        let mut cmd = vec![];
        quote(exe.as_os_str(), &mut cmd)?;
        for arg in args {
            cmd.push(b' ' as u16);
            quote(arg, &mut cmd)?;
        }
        cmd.push(0);

        let job = owned(unsafe { CreateJobObjectW(null(), null()) })?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        checked(unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        })?;

        // stdin — NUL; stdout/stderr — один pipe, сырые строки маскируются до очереди.
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: 1,
        };
        let nulname = wide(std::ffi::OsStr::new("NUL"))?;
        let nul = owned(unsafe {
            CreateFileW(
                nulname.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &sa,
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        })?;
        let mut read_raw = null_mut();
        let mut write_raw = null_mut();
        checked(unsafe { CreatePipe(&mut read_raw, &mut write_raw, &sa, 0) })?;
        let read = owned(read_raw)?;
        let write = owned(write_raw)?;
        checked(unsafe { SetHandleInformation(read.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) })?;
        let logs: Queue = Default::default();
        let queue = logs.clone();
        let reader = std::thread::Builder::new()
            .spawn(move || pump(fs::File::from(read), program, redactor, queue))?;
        let jobs = [job.as_raw_handle()];
        let allowed = [nul.as_raw_handle(), write.as_raw_handle()];
        let mut attrs = Attributes::new(2)?;
        attrs.list(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
        attrs.list(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &allowed)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = nul.as_raw_handle();
        startup.StartupInfo.hStdOutput = write.as_raw_handle();
        startup.StartupInfo.hStdError = write.as_raw_handle();
        startup.lpAttributeList = attrs.ptr();
        let mut info = PROCESS_INFORMATION::default();
        checked(unsafe {
            CreateProcessW(
                exe_w.as_ptr(),
                cmd.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
                null(),
                cwd_w.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        })?;
        // CreateProcessW при успехе возвращает оба валидных handle. Закрыть поток сразу.
        let process = owned(info.hProcess)?;
        let _thread = owned(info.hThread)?;
        Ok(Self {
            process,
            pid: info.dwProcessId,
            job,
            logs,
            reader: Some(reader),
        })
    }
    fn active_count(&self) -> io::Result<u32> {
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        checked(unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                null_mut(),
            )
        })?;
        Ok(accounting.ActiveProcesses)
    }
}

// Проверяем PID владельца именно IPv4 loopback listener, не любой открытый порт.
// Размер снимка ограничен, учитываем рост таблицы между двумя вызовами IP Helper.
fn listener_owner(pid: u32, port: u16) -> io::Result<bool> {
    let mut size = 0u32;
    for _ in 0..3 {
        let first = unsafe {
            GetExtendedTcpTable(
                null_mut(),
                &mut size,
                0,
                u32::from(AF_INET),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if first != ERROR_INSUFFICIENT_BUFFER || size as usize > 8 * 1024 * 1024 || size < 4 {
            return Err(io::Error::other("Не удалось получить таблицу TCP"));
        }
        let mut bytes = vec![0u32; (size as usize).div_ceil(4)];
        let result = unsafe {
            GetExtendedTcpTable(
                bytes.as_mut_ptr().cast(),
                &mut size,
                0,
                u32::from(AF_INET),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if result == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let offset = std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table);
        let count = bytes[0] as usize;
        let needed = offset
            .checked_add(
                count
                    .checked_mul(size_of::<MIB_TCPROW_OWNER_PID>())
                    .ok_or_else(|| io::Error::other("Размер TCP"))?,
            )
            .ok_or_else(|| io::Error::other("Размер TCP"))?;
        if needed > size as usize || needed > bytes.len() * 4 {
            return Err(io::Error::other("Размер TCP"));
        }
        let mut owned = false;
        for i in 0..count {
            let ptr = unsafe {
                bytes
                    .as_ptr()
                    .cast::<u8>()
                    .add(offset + i * size_of::<MIB_TCPROW_OWNER_PID>())
            };
            let row = unsafe { ptr.cast::<MIB_TCPROW_OWNER_PID>().read_unaligned() };
            if row.dwState == MIB_TCP_STATE_LISTEN as u32
                && u16::from_be(row.dwLocalPort as u16) == port
            {
                match row.dwLocalAddr.to_ne_bytes() {
                    [127, 0, 0, 1] if row.dwOwningPid == pid => owned = true,
                    [127, 0, 0, 1] | [0, 0, 0, 0] => return Ok(false),
                    _ => {}
                }
            }
        }
        return Ok(owned);
    }
    Err(io::Error::other("Таблица TCP изменилась"))
}

impl ManagedProcess for WindowsProcess {
    fn owns_listener(&mut self, port: u16) -> io::Result<bool> {
        listener_owner(self.pid, port)
    }
    fn drain_logs(&mut self) -> Vec<LogLine> {
        self.logs
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }
    fn exit_code(&mut self) -> io::Result<Option<u32>> {
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                checked(unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) })?;
                Ok(Some(code))
            }
            _ => Err(io::Error::last_os_error()),
        }
    }
    fn stop(&mut self, timeout: Duration) -> io::Result<()> {
        if self.active_count()? != 0 {
            checked(unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) })?;
        }
        let deadline = Instant::now() + timeout;
        loop {
            if self.exit_code()?.is_some() && self.active_count()? == 0 {
                if let Some(reader) = self.reader.take() {
                    let _ = reader.join();
                }
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "Job не завершился"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loopback_owner_is_checked_by_pid() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(listener_owner(std::process::id(), port).unwrap());
        assert!(!listener_owner(0, port).unwrap());
    }
    #[test]
    fn closing_last_job_handle_terminates_member() {
        let exe = std::env::current_exe().unwrap();
        let args = [
            "--exact",
            "runtime::windows::tests::job_grandchild",
            "--ignored",
        ]
        .map(std::ffi::OsString::from);
        let child = WindowsProcess::spawn(
            &exe,
            &args,
            Program::SingBox,
            Redactor::from_config(&serde_json::json!({})),
        )
        .unwrap();
        let process = child.process.try_clone().unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(process.as_raw_handle(), 0) },
            WAIT_TIMEOUT
        );
        drop(child);
        assert_eq!(
            unsafe { WaitForSingleObject(process.as_raw_handle(), 5000) },
            WAIT_OBJECT_0
        );
    }
    #[test]
    fn windows_job_contains_and_stops_test_process() {
        // Отдельный экземпляр тестового exe без сети/службы; helper ниже не запускается в обычном тесте.
        let exe = std::env::current_exe().unwrap();
        let args = [
            "--exact",
            "runtime::windows::tests::job_helper",
            "--ignored",
            "--nocapture",
        ]
        .map(std::ffi::OsString::from);
        let mut child = WindowsProcess::spawn(
            &exe,
            &args,
            Program::SingBox,
            Redactor::from_config(&serde_json::json!({})),
        )
        .unwrap();
        // Helper запускает ещё один экземпляр тестового EXE. Два процесса должны оказаться в одном Job.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got_message = false;
        while Instant::now() < deadline {
            for line in child.drain_logs() {
                if line.text.contains("job helper ready") {
                    got_message = true;
                }
            }
            if got_message && child.active_count().unwrap() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(got_message);
        assert!(child.active_count().unwrap() >= 2);
        child.stop(Duration::from_secs(5)).unwrap();
        assert_eq!(child.active_count().unwrap(), 0);
        assert!(child.exit_code().unwrap().is_some());
    }
    #[test]
    #[ignore = "вызывается только дочерним процессом в тесте Job"]
    fn job_helper() {
        let exe = std::env::current_exe().unwrap();
        let mut grandchild = std::process::Command::new(exe)
            .args([
                "--exact",
                "runtime::windows::tests::job_grandchild",
                "--ignored",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        println!("INFO job helper ready");
        grandchild.wait().unwrap();
    }
    #[test]
    #[ignore = "вызывается только в тесте Job"]
    fn job_grandchild() {
        std::thread::sleep(Duration::from_secs(15));
    }
}
