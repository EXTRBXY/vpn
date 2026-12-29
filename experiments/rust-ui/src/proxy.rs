use nothing_vpn_storage::{Error, ProxySnapshot, Result};
use std::io;
use windows_sys::Win32::Networking::WinInet::{
    INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW,
};
use winreg::{RegKey, enums::*, types::FromRegValue};

const SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const READ: Error = Error::Invalid("Не удалось прочитать системный прокси.");
const WRITE: Error = Error::Invalid("Не удалось изменить системный прокси.");

pub trait Proxy {
    fn read(&self) -> Result<ProxySnapshot>;
    fn apply(&mut self, value: &ProxySnapshot) -> Result<()>;
}

pub struct WinInet;

fn optional<T: FromRegValue>(key: &RegKey, name: &str, kind: RegType) -> Result<Option<T>> {
    match key.get_raw_value(name) {
        Ok(value) if value.vtype == kind => T::from_reg_value(&value).map(Some).map_err(|_| READ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        _ => Err(READ),
    }
}
fn set(key: &RegKey, name: &str, value: &Option<String>) -> io::Result<()> {
    match value {
        Some(value) => key.set_value(name, value),
        None => match key.delete_value(name) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    }
}

impl Proxy for WinInet {
    fn read(&self) -> Result<ProxySnapshot> {
        let key = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(SETTINGS, KEY_QUERY_VALUE)
            .map_err(|_| READ)?;
        Ok(ProxySnapshot {
            proxy_enable: optional::<u32>(&key, "ProxyEnable", REG_DWORD)?.unwrap_or(0) != 0,
            proxy_server: optional(&key, "ProxyServer", REG_SZ)?,
            proxy_override: optional(&key, "ProxyOverride", REG_SZ)?,
        })
    }

    fn apply(&mut self, s: &ProxySnapshot) -> Result<()> {
        let key = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(SETTINGS, KEY_SET_VALUE)
            .map_err(|_| WRITE)?;
        // Адрес первым при включении, флаг первым при отключении.
        if !s.proxy_enable {
            key.set_value("ProxyEnable", &0u32).map_err(|_| WRITE)?;
        }
        set(&key, "ProxyServer", &s.proxy_server).map_err(|_| WRITE)?;
        set(&key, "ProxyOverride", &s.proxy_override).map_err(|_| WRITE)?;
        if s.proxy_enable {
            key.set_value("ProxyEnable", &1u32).map_err(|_| WRITE)?;
        }
        for option in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
            if unsafe { InternetSetOptionW(std::ptr::null(), option, std::ptr::null(), 0) } == 0 {
                return Err(WRITE);
            }
        }
        Ok(())
    }
}
