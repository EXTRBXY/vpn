//! --migrate-user-install запускается установщиком только от исходного пользователя.
//! Контракт .NET: не запускать старый uninstaller, не удалять профиль или неизвестные файлы.
use super::security::{self, wide};
use std::{
    fs, io,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::*,
    UI::Shell::{FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs},
};
const LEGACY_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{A2D610D2-2A69-4D7A-9B06-6C0B4E5F5C87}_is1";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "NothingVpn";
const FILES: &[&str] = &[
    "NothingVpn.Desktop.Wpf.exe",
    "NothingVpn.Tray.exe",
    "sing-box.exe",
    "wintun.dll",
    "wpf-smoke-error.txt",
];

#[derive(Default)]
struct Entry {
    directory: Option<String>,
    uninstaller: Option<String>,
    group: Option<String>,
}
trait Registry {
    fn legacy(&mut self) -> io::Result<Option<Entry>>;
    fn delete_legacy(&mut self) -> io::Result<()>;
    fn autorun(&mut self) -> io::Result<Option<String>>;
    fn write_autorun(&mut self, command: &str) -> io::Result<()>;
}
struct Folders {
    programs: PathBuf,
    desktop: PathBuf,
    legacy_default: PathBuf,
    data: PathBuf,
}
fn path(raw: Option<&str>) -> Option<PathBuf> {
    let p = PathBuf::from(raw?.trim().trim_matches('"'));
    if !p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return None;
    }
    Some(p)
}
fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']))
}
fn simple(s: &str) -> bool {
    !s.is_empty()
        && !matches!(s, "." | "..")
        && !s.ends_with(['.', ' '])
        && !s.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !s.chars().any(char::is_control)
}
fn old_uninstaller(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.len() == 12
        && name.starts_with("unins")
        && name.ends_with(".exe")
        && name[5..8].bytes().all(|c| c.is_ascii_digit())
}
fn remove_file(p: &Path) -> bool {
    match fs::symlink_metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Ok(m) if m.is_file() && security::no_reparse(p).is_ok() => fs::remove_file(p).is_ok(),
        _ => false,
    }
}
fn remove_empty(p: &Path) {
    if security::no_reparse(p).is_ok() {
        let _ = fs::remove_dir(p);
    }
}
fn program_files(entry: &Entry, folders: &Folders, new_client: &Path) -> io::Result<usize> {
    let Some(dir) = path(entry.directory.as_deref()) else {
        return Ok(0);
    };
    if !dir.exists() {
        return Ok(0);
    }
    security::no_reparse(&dir)?;
    let dir = dir.canonicalize()?;
    let new = new_client
        .parent()
        .ok_or_else(|| io::Error::other("Нет каталога клиента"))?
        .canonicalize()?;
    if same(&dir, &new) {
        return Ok(0);
    }
    let data = folders.data.canonicalize().unwrap_or(folders.data.clone());
    if same(&dir, &data)
        || dir.ancestors().any(|p| same(p, &data))
        || data.ancestors().any(|p| same(p, &dir))
    {
        return Err(io::Error::other(
            "Каталог данных не является старой установкой",
        ));
    }
    let uninstaller = path(entry.uninstaller.as_deref()).and_then(|p| {
        let name = p.file_name()?.to_str()?;
        if !old_uninstaller(name) || !same(&p.parent()?.canonicalize().ok()?, &dir) {
            return None;
        }
        Some(dir.join(name))
    });
    let default = folders
        .legacy_default
        .canonicalize()
        .unwrap_or(folders.legacy_default.clone());
    // Нестандартный путь принимаем только с обоими признаками старой установки.
    if !same(&dir, &default)
        && !(uninstaller.as_ref().is_some_and(|p| p.is_file())
            && ["NothingVpn.Desktop.Wpf.exe", "NothingVpn.Tray.exe"]
                .iter()
                .any(|n| dir.join(n).is_file()))
    {
        return Err(io::Error::other("Старая установка не подтверждена"));
    }
    let mut files: Vec<_> = FILES.iter().map(|n| dir.join(n)).collect();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("nothingvpn") && name.ends_with(".pdb") {
            files.push(entry.path());
        }
    }
    if let Some(p) = uninstaller {
        files.push(p.with_extension("dat"));
        files.push(p.with_extension("msg"));
        files.push(p);
    }
    let leftover = files.iter().filter(|p| !remove_file(p)).count();
    remove_empty(&dir);
    Ok(leftover)
}
fn shortcuts(entry: &Entry, folders: &Folders) {
    let group = entry
        .group
        .as_deref()
        .map(str::trim)
        .filter(|s| simple(s))
        .unwrap_or("Nothing VPN");
    let group = folders.programs.join(group);
    if security::no_reparse(&group).is_ok() {
        let _ = remove_file(&group.join("Nothing VPN.lnk"));
        let _ = remove_file(&group.join("Uninstall Nothing VPN.lnk"));
        remove_empty(&group);
    }
    if security::no_reparse(&folders.desktop).is_ok() {
        let _ = remove_file(&folders.desktop.join("Nothing VPN.lnk"));
    }
}
fn migrate(
    reg: &mut impl Registry,
    folders: &Folders,
    new_client: &Path,
    autorun: bool,
) -> io::Result<usize> {
    let mut leftover = 0;
    if let Some(entry) = reg.legacy()? {
        leftover = program_files(&entry, folders, new_client)?;
        shortcuts(&entry, folders);
        // Старый деинсталлятор может удалить данные. Убираем только его конкретную запись.
        reg.delete_legacy()?;
    }
    let existing = reg.autorun()?;
    if autorun || existing.is_some() {
        let new = format!(
            "\"{}\"",
            new_client
                .to_str()
                .ok_or_else(|| io::Error::other("Некорректный путь клиента"))?
        );
        if existing
            .as_deref()
            .is_none_or(|old| !old.eq_ignore_ascii_case(&new))
        {
            reg.write_autorun(&new)?;
        }
    }
    Ok(leftover)
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
fn win(result: u32) -> io::Result<()> {
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result as i32))
    }
}
impl Key {
    fn read(path: &str) -> io::Result<Option<Self>> {
        let path = wide(std::ffi::OsStr::new(path))?;
        let mut h = null_mut();
        let rc =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_QUERY_VALUE, &mut h) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        win(rc)?;
        Ok(Some(Self(h)))
    }
    fn value(&self, name: &str) -> io::Result<Option<String>> {
        let name = wide(std::ffi::OsStr::new(name))?;
        let mut size = 0;
        let mut kind = 0;
        let rc = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null(),
                &mut kind,
                null_mut(),
                &mut size,
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        win(rc)?;
        if kind != REG_SZ || size > 65536 || size % 2 != 0 {
            return Err(io::Error::other("Неподдерживаемое значение реестра"));
        }
        let mut data = vec![0u16; size as usize / 2];
        win(unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut size,
            )
        })?;
        if kind != REG_SZ || size % 2 != 0 || size as usize > data.len() * 2 {
            return Err(io::Error::other("Значение реестра изменилось"));
        }
        data.truncate(size as usize / 2);
        while data.last() == Some(&0) {
            data.pop();
        }
        if data.contains(&0) {
            return Err(io::Error::other("NUL в реестре"));
        }
        String::from_utf16(&data)
            .map(Some)
            .map_err(|_| io::Error::other("Некорректный UTF-16"))
    }
}
struct CurrentUser;
impl Registry for CurrentUser {
    fn legacy(&mut self) -> io::Result<Option<Entry>> {
        let Some(key) = Key::read(LEGACY_KEY)? else {
            return Ok(None);
        };
        let directory = match key.value("Inno Setup: App Path")? {
            Some(v) => Some(v),
            None => key.value("InstallLocation")?,
        };
        Ok(Some(Entry {
            directory,
            uninstaller: key.value("UninstallString")?,
            group: key.value("Inno Setup: Icon Group")?,
        }))
    }
    fn delete_legacy(&mut self) -> io::Result<()> {
        let path = wide(std::ffi::OsStr::new(LEGACY_KEY))?;
        let result = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, path.as_ptr()) };
        if result == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            win(result)
        }
    }
    fn autorun(&mut self) -> io::Result<Option<String>> {
        match Key::read(RUN_KEY)? {
            Some(k) => k.value(RUN_VALUE),
            None => Ok(None),
        }
    }
    fn write_autorun(&mut self, command: &str) -> io::Result<()> {
        let path = wide(std::ffi::OsStr::new(RUN_KEY))?;
        let mut raw = null_mut();
        win(unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                0,
                null(),
                0,
                KEY_SET_VALUE,
                null(),
                &mut raw,
                null_mut(),
            )
        })?;
        let key = Key(raw);
        let name = wide(std::ffi::OsStr::new(RUN_VALUE))?;
        let value = wide(std::ffi::OsStr::new(command))?;
        win(unsafe {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        })
    }
}
pub fn run_user_migration(autorun: bool) -> io::Result<i32> {
    if security::is_local_system()? || security::is_elevated()? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Миграция только от исходного пользователя без повышения",
        ));
    }
    let exe = std::env::current_exe()?;
    let parent = exe
        .parent()
        .ok_or_else(|| io::Error::other("Нет каталога установки"))?;
    let new_client = parent.join("NothingVpn.Desktop.Wpf.exe");
    security::no_reparse(&new_client)?;
    let local = security::known_folder(&FOLDERID_LocalAppData)?;
    let folders = Folders {
        programs: security::known_folder(&FOLDERID_Programs)?,
        desktop: security::known_folder(&FOLDERID_Desktop)?,
        legacy_default: local.join("Programs").join("NothingVpn"),
        data: local.join("NothingVpn.Tray"),
    };
    let remaining = migrate(&mut CurrentUser, &folders, &new_client, autorun)?;
    Ok(if remaining == 0 { 0 } else { 2 })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake {
        entry: Option<Entry>,
        deleted: bool,
        autorun: Option<String>,
    }
    impl Registry for Fake {
        fn legacy(&mut self) -> io::Result<Option<Entry>> {
            Ok(self.entry.take())
        }
        fn delete_legacy(&mut self) -> io::Result<()> {
            self.deleted = true;
            Ok(())
        }
        fn autorun(&mut self) -> io::Result<Option<String>> {
            Ok(self.autorun.clone())
        }
        fn write_autorun(&mut self, s: &str) -> io::Result<()> {
            self.autorun = Some(s.into());
            Ok(())
        }
    }
    #[test]
    fn deletes_only_legacy_program_and_preserves_data() {
        let temp = std::env::temp_dir().join(format!(
            "nothing-vpn-migration-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir(&temp).unwrap();
        let temp = temp.canonicalize().unwrap();
        let folders = Folders {
            programs: temp.join("Programs"),
            desktop: temp.join("Desktop"),
            legacy_default: temp.join("old"),
            data: temp.join("NothingVpn.Tray"),
        };
        let new = temp.join("new");
        for dir in [
            &folders.programs,
            &folders.desktop,
            &folders.legacy_default,
            &folders.data,
            &new,
        ] {
            fs::create_dir(dir).unwrap();
        }
        let client = new.join("NothingVpn.Desktop.Wpf.exe");
        fs::write(&client, []).unwrap();
        let old = folders.legacy_default.join("NothingVpn.Tray.exe");
        fs::write(&old, []).unwrap();
        let unknown = folders.legacy_default.join("my-file.txt");
        fs::write(&unknown, b"keep").unwrap();
        let data = folders.data.join("state.json");
        fs::write(&data, b"keep").unwrap();
        let mut reg = Fake {
            entry: Some(Entry {
                directory: Some(folders.legacy_default.to_string_lossy().into()),
                ..Entry::default()
            }),
            autorun: Some("old".into()),
            ..Fake::default()
        };
        assert_eq!(migrate(&mut reg, &folders, &client, false).unwrap(), 0);
        assert!(reg.deleted);
        assert!(!old.exists());
        assert!(unknown.exists());
        assert!(data.exists());
        assert!(reg.autorun.unwrap().contains("NothingVpn.Desktop.Wpf.exe"));
        let mut unsafe_entry = Fake {
            entry: Some(Entry {
                directory: Some(folders.data.to_string_lossy().into()),
                ..Entry::default()
            }),
            ..Fake::default()
        };
        assert!(migrate(&mut unsafe_entry, &folders, &client, false).is_err());
        assert!(!unsafe_entry.deleted);
        assert!(data.exists());
        fs::remove_dir_all(&temp).unwrap();
    }
}
