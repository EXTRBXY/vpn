//! Поиск выполняется только по запросу на отдельном потоке. Ярлыки и команды не запускаются.
use nothing_vpn_storage::normalize_app_path;
use std::{
    collections::HashSet,
    fs,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::{GUID, Interface, PCWSTR},
};
use winreg::{RegKey, enums::*};

pub struct Candidate {
    pub name: String,
    pub path: String,
}

struct Search<'a> {
    cancelled: &'a AtomicBool,
    seen: HashSet<String>,
    apps: Vec<Candidate>,
}

pub fn find(selected: &[String], cancelled: &AtomicBool) -> Vec<Candidate> {
    let mut search = Search::new(selected, cancelled);
    for uninstall in [true, false] {
        for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
                if search.stopped() {
                    return vec![];
                }
                let branch = if uninstall { "Uninstall" } else { "App Paths" };
                let path = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\{branch}");
                if let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ | view)
                {
                    search.registry(&key, uninstall);
                }
            }
        }
    }
    if !search.stopped()
        && let Some(_com) = Apartment::open()
    {
        for id in [
            FOLDERID_Programs,
            FOLDERID_CommonPrograms,
            FOLDERID_Desktop,
            FOLDERID_PublicDesktop,
        ] {
            if search.stopped() {
                return vec![];
            }
            if let Some(root) = folder(&id) {
                search.shortcuts(&root, 5);
            }
        }
    }
    if search.stopped() {
        return vec![];
    }
    for path in crate::native::running_apps() {
        if search.stopped() {
            return vec![];
        }
        search.add("", &path);
    }
    search
        .apps
        .sort_by_cached_key(|app| (app.name.to_lowercase(), app.path.to_lowercase()));
    search.apps
}

impl<'a> Search<'a> {
    fn new(selected: &[String], cancelled: &'a AtomicBool) -> Self {
        Self {
            cancelled,
            seen: selected
                .iter()
                .filter_map(|s| existing_local_exe(s).or_else(|| normalize_app_path(s)))
                .map(|p| p.to_lowercase())
                .collect(),
            apps: Vec::new(),
        }
    }

    fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn add(&mut self, label: &str, path: &str) -> bool {
        let Some(path) = existing_local_exe(path) else {
            return false;
        };
        let key = path.to_lowercase();
        if self.seen.contains(&key) {
            return true;
        }
        self.seen.insert(key);
        let name = if label.trim().is_empty() {
            stem(Path::new(&path))
        } else {
            label.trim()
        };
        self.apps.push(Candidate {
            name: name.into(),
            path,
        });
        true
    }

    fn registry(&mut self, root: &RegKey, uninstall: bool) {
        for sub in root.enum_keys().flatten() {
            if self.stopped() {
                return;
            }
            let Ok(key) = root.open_subkey(&sub) else {
                continue;
            };
            let value = |name: &str| key.get_value::<String, _>(name).unwrap_or_default();
            if !uninstall {
                if sub.to_ascii_lowercase().ends_with(".exe") {
                    self.add(stem(Path::new(&sub)), &expand(&value("")));
                }
                continue;
            }
            let label = value("DisplayName");
            if label.trim().is_empty() {
                continue;
            }
            if ["DisplayIcon", "QuietUninstallString", "UninstallString"]
                .iter()
                .any(|name| {
                    let raw = expand(&value(name));
                    executable(&raw).is_some_and(|p| self.add(&label, p))
                })
            {
                continue;
            }
            let dir = expand(&value("InstallLocation"));
            let dir = dir.trim().trim_matches('"');
            if local(dir) {
                self.install_dir(dir, &label, &value("ProductName"));
            }
        }
    }

    fn install_dir(&mut self, dir: &str, label: &str, product: &str) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let tokens: HashSet<_> = [label, product]
            .into_iter()
            .flat_map(|s| s.split(|c: char| !c.is_alphanumeric()))
            .filter(|s| s.chars().count() >= 3)
            .map(str::to_lowercase)
            .collect();
        let best = entries
            .flatten()
            .take_while(|_| !self.stopped())
            .map(|e| e.path())
            .filter(|p| program(p) && p.is_file())
            .min_by_key(|p| {
                let name = stem(p).to_lowercase();
                let score = tokens.iter().filter(|t| name.contains(t.as_str())).count();
                (std::cmp::Reverse(score), name.len(), name)
            });
        if let Some(path) = best.and_then(|p| p.into_os_string().into_string().ok()) {
            self.add(label, &path);
        }
    }

    fn shortcuts(&mut self, dir: &Path, depth: u8) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if self.stopped() {
                return;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() && depth > 1 {
                self.shortcuts(&path, depth - 1);
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
                && let Some(target) = shortcut(&path)
            {
                self.add(stem(&path), &expand(&target));
            }
        }
    }
}

fn local(path: &str) -> bool {
    matches!(
        path.as_bytes(),
        [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\' | b'/', ..]
    )
}

// Shell может вернуть путь с коротким 8.3-именем или через junction.
// Для правил процесса и устранения дублей используем имя существующего файла;
// префикс Win32 verbatim не нужен конфигурации sing-box. UNC и устройства не добавляем.
fn existing_local_exe(input: &str) -> Option<String> {
    let path = normalize_app_path(input)?;
    if !local(&path) || !program(Path::new(&path)) || !Path::new(&path).is_file() {
        return None;
    }
    let canonical = fs::canonicalize(&path).ok()?;
    let canonical = canonical.to_str()?;
    let canonical = canonical.strip_prefix(r"\\?\").unwrap_or(canonical);
    if !local(canonical) || !program(Path::new(canonical)) {
        return None;
    }
    Some(canonical.to_owned())
}

fn stem(path: &Path) -> &str {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}

fn program(path: &Path) -> bool {
    let name = stem(path).to_ascii_lowercase();
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        && !name.is_empty()
        && !name.starts_with("unins")
        && !name.ends_with("uninstall")
        && !matches!(name.as_str(), "msiexec" | "rundll32" | "setup")
}

fn expand(raw: &str) -> String {
    static VAR: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"%([^%]+)%").unwrap());
    VAR.replace_all(raw, |m: &regex::Captures| {
        std::env::var(&m[1]).unwrap_or_else(|_| m[0].into())
    })
    .into_owned()
}

fn executable(raw: &str) -> Option<&str> {
    let raw = raw.trim();
    if let Some(quoted) = raw.strip_prefix('"') {
        return quoted.split_once('"').map(|(path, _)| path);
    }
    let lower = raw.to_ascii_lowercase();
    let end = lower
        .match_indices(".exe")
        .map(|(i, _)| i + 4)
        .find(|i| lower[*i..].starts_with([',', ' ', '\t']) || *i == lower.len())?;
    Some(&raw[..end])
}

struct Apartment;
impl Apartment {
    fn open() -> Option<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        }
        Some(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let path = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        path.filter(|s| local(s)).map(PathBuf::from)
    }
}

fn shortcut(path: &Path) -> Option<String> {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut target = vec![0u16; 32768];
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(PCWSTR(path.as_ptr()), STGM_READ).ok()?;
        // RAWPATH не требует поиска отсутствующей цели и не показывает диалоги Shell.
        link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
    }
    String::from_utf16(&target[..target.iter().position(|v| *v == 0)?]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_icons_and_commands_without_using_arguments() {
        assert_eq!(
            executable(r#""C:\My App\client.exe",-1"#),
            Some(r"C:\My App\client.exe")
        );
        assert_eq!(
            executable(r"C:\Игры\Мой клиент.EXE,0"),
            Some(r"C:\Игры\Мой клиент.EXE")
        );
        assert_eq!(
            executable(r"C:\Tools\a.exe /remove"),
            Some(r"C:\Tools\a.exe")
        );
        assert_eq!(executable("app.dll,0"), None);
        assert!(!local(r"\\server\share\tool.exe"));
        assert!(!local(r"C:tool.exe"));
        for name in [
            "unins000.exe",
            "appUninstall.exe",
            "msiexec.exe",
            "setup.exe",
        ] {
            assert!(!program(Path::new(name)));
        }
        assert!(expand(r"%SystemRoot%\file.exe").ends_with(r"\file.exe"));
    }

    #[test]
    fn directory_matches_product_and_excludes_selected_duplicates_and_missing_files() {
        let root =
            std::env::temp_dir().join(format!("NothingVpn.discovery.{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        for file in ["Браузер.exe", "helper.exe", "unins001.exe"] {
            fs::write(root.join(file), []).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let selected = root.join("helper.exe").to_str().unwrap().to_uppercase();
        let mut search = Search::new(&[selected], &cancel);
        search.install_dir(root.to_str().unwrap(), "Мой браузер", "Браузер");
        for file in ["Браузер.exe", "helper.exe", "unins001.exe", "missing.exe"] {
            search.add("Другой источник", root.join(file).to_str().unwrap());
        }
        assert_eq!(search.apps.len(), 1);
        assert_eq!(search.apps[0].name, "Мой браузер");
        assert!(search.apps[0].path.ends_with("Браузер.exe"));
        cancel.store(true, Ordering::Relaxed);
        assert!(find(&[], &cancel).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reads_shortcut_target_without_starting_it() {
        let _com = Apartment::open().unwrap();
        let root = std::env::temp_dir().join(format!("NothingVpn.links.{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let exe = root.join("app.exe");
        fs::write(&exe, []).unwrap();
        let link_path = root.join("Тест.lnk");
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(PCWSTR(wide(&exe).as_ptr())).unwrap();
            let file: IPersistFile = link.cast().unwrap();
            file.Save(PCWSTR(wide(&link_path).as_ptr()), true).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let mut search = Search::new(&[], &cancel);
        search.shortcuts(&root, 5);
        assert_eq!(search.apps.len(), 1);
        assert_eq!(search.apps[0].name, "Тест");
        let actual = &search.apps[0].path;
        let expected = fs::canonicalize(&exe).unwrap();
        assert_eq!(fs::canonicalize(actual).unwrap(), expected);
        assert!(local(actual));
        assert!(search.add("Same file", exe.to_str().unwrap()));
        assert_eq!(search.apps.len(), 1);
        let mut selected = Search::new(&[exe.to_str().unwrap().to_owned()], &cancel);
        selected.shortcuts(&root, 5);
        assert!(selected.apps.is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
