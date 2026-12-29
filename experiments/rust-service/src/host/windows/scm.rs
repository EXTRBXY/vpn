//! Только вход через SCM: никакого режима повышенного консольного VPN.
use super::{
    pipes,
    security::{self, DataDirectory, Installation, SERVICE_NAME},
};
use crate::{
    host::Host,
    runtime::{Runtime, windows::WindowsBackend},
};
use std::{
    ffi::c_void,
    io,
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_CALL_NOT_IMPLEMENTED, ERROR_SERVICE_SPECIFIC_ERROR, ERROR_SUCCESS},
        System::Services::*,
    },
    core::PWSTR,
};
static STOP: AtomicBool = AtomicBool::new(false);

fn status(state: u32, checkpoint: u32, wait_ms: u32, error: u32) -> SERVICE_STATUS {
    SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: if error == 0 {
            ERROR_SUCCESS
        } else {
            ERROR_SERVICE_SPECIFIC_ERROR
        },
        dwServiceSpecificExitCode: error,
        dwCheckPoint: checkpoint,
        dwWaitHint: wait_ms,
    }
}
fn report(handle: SERVICE_STATUS_HANDLE, value: SERVICE_STATUS) -> io::Result<()> {
    if unsafe { SetServiceStatus(handle, &value) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
unsafe extern "system" fn control(code: u32, _: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            STOP.store(true, Ordering::Release);
            ERROR_SUCCESS
        }
        SERVICE_CONTROL_INTERROGATE => ERROR_SUCCESS,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}
unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let Ok(name) = security::wide(std::ffi::OsStr::new(SERVICE_NAME)) else {
        return;
    };
    STOP.store(false, Ordering::Release);
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), null_mut()) };
    if handle.is_null() {
        return;
    }
    if report(handle, status(SERVICE_START_PENDING, 1, 30_000, 0)).is_err() {
        return;
    }
    let result = run_host(handle);
    // SCM получает стабильный код, а не значения запроса или идентификаторы профиля.
    let _ = report(
        handle,
        status(SERVICE_STOPPED, 0, 0, result.err().unwrap_or(0)),
    );
}
fn run_host(handle: SERVICE_STATUS_HANDLE) -> Result<(), u32> {
    // Коды SCM диагностируют этап, но никогда не включают пути, профили или вывод движка.
    if !security::is_local_system().map_err(|_| 1u32)? {
        return Err(1);
    }
    let install = Installation::open().map_err(|_| 2u32)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| 3u32)?;
    // Имя канала занимаем прежде, чем удалять старые конфиги или запускать движки.
    let pipes = {
        let _guard = runtime.enter();
        pipes::create_service_pipes().map_err(|_| 4u32)?
    };
    report(handle, status(SERVICE_START_PENDING, 2, 30_000, 0)).map_err(|_| 5u32)?;
    let data = DataDirectory::open().map_err(|_| 6u32)?;
    let leftovers = data.cleanup_orphans().map_err(|_| 7u32)?;
    let backend = WindowsBackend::new(install.path.clone()).map_err(|_| 8u32)?;
    let engine = Runtime::new(backend, data.path.clone()).map_err(|_| 8u32)?;
    let host = Host::start(engine).map_err(|_| 9u32)?;
    if leftovers != 0 {
        host.handle().hub.log(
            "warn",
            "service",
            "Часть старых файлов сессий оставлена: проверка или очистка не удалась.".into(),
        );
    }
    if !STOP.load(Ordering::Acquire) {
        report(handle, status(SERVICE_RUNNING, 0, 0, 0)).map_err(|_| 5u32)?;
    }
    let serving = runtime.block_on(pipes::serve_pipes(pipes, host.handle(), || {
        STOP.load(Ordering::Acquire) || host.is_finished()
    }));
    let requested = STOP.load(Ordering::Acquire);
    host.request_shutdown();
    // Отложенный connect отменяется, уже начатая операция завершает откат; SCM получает checkpoints.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut checkpoint = 1;
    while !host.is_finished() {
        let _ = report(handle, status(SERVICE_STOP_PENDING, checkpoint, 10_000, 0));
        checkpoint += 1;
        if Instant::now() >= deadline {
            return Err(10);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    let clean = host.shutdown();
    if !clean || !requested {
        return Err(10);
    }
    serving.map_err(|_| 11)
}

pub fn run_service() -> io::Result<()> {
    let mut name = security::wide(std::ffi::OsStr::new(SERVICE_NAME))?;
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scm_status_reports_checkpoints_and_stop_acceptance() {
        let start = status(SERVICE_START_PENDING, 2, 30_000, 0);
        assert_eq!(start.dwControlsAccepted, 0);
        assert_eq!(start.dwCheckPoint, 2);
        let running = status(SERVICE_RUNNING, 0, 0, 0);
        assert_eq!(
            running.dwControlsAccepted,
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        );
        let stopped = status(SERVICE_STOPPED, 0, 0, 1);
        assert_eq!(stopped.dwWin32ExitCode, ERROR_SERVICE_SPECIFIC_ERROR);
        assert_eq!(stopped.dwServiceSpecificExitCode, 1);
    }
}
