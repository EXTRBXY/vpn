use reqwest::{Client, Url, redirect::Policy};
use serde::Deserialize;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::{
        fs::OpenOptionsExt,
        io::{FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use windows_sys::Win32::{
    Security::{
        Cryptography::*, GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    },
    Storage::FileSystem::FILE_SHARE_READ,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

pub type Result<T> = std::result::Result<T, &'static str>;
const URL: &str = "https://api.github.com/repos/EXTRBXY/vpn/releases/latest";
const ASSET: &str = "NothingVpnSetup.exe";
const CHECK: &str = "Не удалось проверить обновления на GitHub.";
const DOWNLOAD: &str = "Ошибка загрузки установщика.";
const INVALID: &str = "Установщик не прошёл проверку.";
const ELEVATED: &str = "Запустите клиент без прав администратора.";
const LIMIT: u64 = 512 * 1024 * 1024;
const ARGS: [&str; 5] = [
    "/SILENT",
    "/SP-",
    "/SUPPRESSMSGBOXES",
    "/CLOSEAPPLICATIONS",
    "/NORESTART",
];

pub fn version() -> &'static str {
    include_str!("../../../Directory.Build.props")
        .split_once("<Version>")
        .unwrap()
        .1
        .split_once("</Version>")
        .unwrap()
        .0
        .trim()
}
fn triple(input: &str) -> Option<[u32; 3]> {
    let s = input
        .trim()
        .strip_prefix(['v', 'V'])
        .unwrap_or(input.trim());
    let mut parts = s.split('.');
    let mut out = [0; 3];
    for (i, n) in out.iter_mut().enumerate() {
        let Some(p) = parts.next() else {
            return (i == 2).then_some(out);
        };
        if !p.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *n = p.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

#[derive(Deserialize)]
struct Metadata {
    tag_name: String,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}
#[derive(Clone)]
pub struct Release {
    pub tag: String,
    pub notes: String,
    asset: Asset,
}

fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "objects.githubusercontent.com"
                    | "release-assets.githubusercontent.com"
            )
        )
}
fn parse(bytes: &[u8], current: &str) -> Result<Option<Release>> {
    let meta: Metadata = serde_json::from_slice(bytes).map_err(|_| CHECK)?;
    if meta.draft || meta.prerelease {
        return Ok(None);
    }
    let tag = meta.tag_name;
    if triple(&tag).ok_or(CHECK)? <= triple(current).ok_or(CHECK)? {
        return Ok(None);
    }
    let asset = meta
        .assets
        .into_iter()
        .find(|a| a.name == ASSET)
        .ok_or(INVALID)?;
    let expected = format!("https://github.com/EXTRBXY/vpn/releases/download/{tag}/{ASSET}");
    if asset.browser_download_url != expected || !(1..=LIMIT).contains(&asset.size) {
        return Err(INVALID);
    }
    if let Some(digest) = &asset.digest {
        if !digest
            .strip_prefix("sha256:")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Err(INVALID);
        }
    }
    Ok(Some(Release {
        tag,
        notes: meta.body.unwrap_or_default().chars().take(12000).collect(),
        asset,
    }))
}

fn client(installer: bool) -> Result<Client> {
    let redirects = if installer {
        Policy::custom(|a| {
            if a.previous().len() < 6 && allowed(a.url()) {
                a.follow()
            } else {
                a.stop()
            }
        })
    } else {
        Policy::none()
    };
    Client::builder()
        .user_agent(format!("NothingVpn/{}", version()))
        .no_proxy()
        .https_only(true)
        .redirect(redirects)
        .timeout(Duration::from_secs(if installer { 600 } else { 45 }))
        .build()
        .map_err(|_| CHECK)
}

pub async fn check(installed: Option<&str>) -> Result<Option<Release>> {
    let mut response = client(false)?.get(URL).send().await.map_err(|_| CHECK)?;
    if response.status() != 200 {
        return Err(CHECK);
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| CHECK)? {
        if data.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(CHECK);
        }
        data.extend_from_slice(&chunk);
    }
    let current = installed
        .filter(|s| triple(s) > triple(version()))
        .unwrap_or(version());
    parse(&data, current)
}

fn ensure_user() -> Result<()> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(ELEVATED);
        }
        let _owned = OwnedHandle::from_raw_handle(token);
        let mut data = TOKEN_ELEVATION::default();
        let mut n = 0;
        if GetTokenInformation(
            token,
            TokenElevation,
            (&mut data as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut n,
        ) == 0
            || n != size_of::<TOKEN_ELEVATION>() as u32
            || data.TokenIsElevated != 0
        {
            return Err(ELEVATED);
        }
    }
    Ok(())
}

struct Hash(BCRYPT_HASH_HANDLE);
impl Drop for Hash {
    fn drop(&mut self) {
        unsafe {
            BCryptDestroyHash(self.0);
        }
    }
}
impl Hash {
    fn new() -> Result<Self> {
        let mut h = null_mut();
        if unsafe {
            BCryptCreateHash(
                BCRYPT_SHA256_ALG_HANDLE,
                &mut h,
                null_mut(),
                0,
                null(),
                0,
                0,
            )
        } < 0
        {
            return Err(INVALID);
        }
        Ok(Self(h))
    }
    fn add(&self, data: &[u8]) -> Result<()> {
        if unsafe { BCryptHashData(self.0, data.as_ptr(), data.len() as u32, 0) } < 0 {
            return Err(INVALID);
        }
        Ok(())
    }
    fn finish(self) -> Result<String> {
        let mut out = [0; 32];
        if unsafe { BCryptFinishHash(self.0, out.as_mut_ptr(), 32, 0) } < 0 {
            return Err(INVALID);
        }
        Ok(format!(
            "sha256:{}",
            out.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ))
    }
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}

pub struct Prepared {
    // Дескриптор закрывается до удаления неиспользованного установщика.
    _lock: File,
    path: Temp,
}
fn valid_file(path: &Path) -> bool {
    path.is_absolute()
        && path.is_file()
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == ASSET || n.starts_with("NothingVpnSetup-") && n.ends_with(".exe"))
}
fn verify(path: &Path, expected: &str) -> Result<File> {
    if !valid_file(path) {
        return Err(INVALID);
    }
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|_| INVALID)?;
    let hash = Hash::new()?;
    let mut bytes = vec![0; 65536];
    let mut start = true;
    loop {
        let n = file.read(&mut bytes).map_err(|_| INVALID)?;
        if n == 0 {
            break;
        }
        if start && !bytes[..n].starts_with(b"MZ") {
            return Err(INVALID);
        }
        start = false;
        hash.add(&bytes[..n])?;
    }
    if start || hash.finish()? != expected {
        return Err(INVALID);
    }
    Ok(file)
}

pub async fn download(
    release: &Release,
    cancel: &AtomicBool,
    progress: impl Fn(i32),
) -> Result<Prepared> {
    ensure_user()?;
    let asset = &release.asset;
    let mut response = client(true)?
        .get(&asset.browser_download_url)
        .send()
        .await
        .map_err(|_| DOWNLOAD)?;
    if response.status() != 200
        || !allowed(response.url())
        || response.content_length().is_some_and(|n| n != asset.size)
    {
        return Err(INVALID);
    }
    let dir = std::env::temp_dir().join("NothingVpn");
    fs::create_dir_all(&dir).map_err(|_| DOWNLOAD)?;
    let id = uuid::Uuid::new_v4().simple();
    let tmp = dir.join(format!(".{id}.tmp"));
    let created = OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .open(&tmp)
        .map_err(|_| DOWNLOAD)?;
    let guard = Temp(tmp);
    let mut file = created;
    let result = async {
        let hash = Hash::new()?;
        let mut got = 0;
        let mut last = -1;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err("Загрузка отменена.");
            }
            let Some(chunk) = response.chunk().await.map_err(|_| DOWNLOAD)? else {
                break;
            };
            got += chunk.len() as u64;
            if got > asset.size {
                return Err(INVALID);
            }
            hash.add(&chunk)?;
            file.write_all(&chunk).map_err(|_| DOWNLOAD)?;
            let percent = (got * 100 / asset.size) as i32;
            if percent != last {
                progress(percent);
                last = percent;
            }
        }
        let digest = hash.finish()?;
        if got != asset.size
            || asset
                .digest
                .as_ref()
                .is_some_and(|d| !d.eq_ignore_ascii_case(&digest))
        {
            return Err(INVALID);
        }
        file.sync_all().map_err(|_| DOWNLOAD)?;
        Ok(digest)
    }
    .await;
    drop(file);
    let digest = result?;
    let path = dir.join(format!("NothingVpnSetup-{}-{id}.exe", release.tag));
    fs::rename(&guard.0, &path).map_err(|_| DOWNLOAD)?;
    let cleanup = Temp(path.clone());
    let lock = verify(&path, &digest)?;
    ensure_user()?;
    if cancel.load(Ordering::Acquire) {
        return Err("Загрузка отменена.");
    }
    Ok(Prepared {
        path: cleanup,
        _lock: lock,
    })
}

fn command(path: &Path) -> Command {
    let mut process = Command::new(path);
    process.args(ARGS);
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("NOTHINGVPN_")
        {
            process.env_remove(key);
        }
    }
    process
}
impl Prepared {
    pub fn validate(&self) -> Result<()> {
        ensure_user()?;
        if valid_file(&self.path.0) {
            Ok(())
        } else {
            Err(INVALID)
        }
    }
    pub fn launch(mut self) -> Result<()> {
        self.validate()?;
        command(&self.path.0)
            .spawn()
            .map_err(|_| "Не удалось запустить обновление. Откройте Nothing VPN снова.")?;
        // Запущенный установщик удалит штатная очистка при следующем запуске WPF.
        self.path.0.clear();
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prepared_file_rejects_rewrites_and_is_removed_on_failed_exit() {
        let path =
            std::env::temp_dir().join(format!("NothingVpnSetup-{}.exe", uuid::Uuid::new_v4()));
        fs::write(&path, b"MZtest").unwrap();
        let hash = Hash::new().unwrap();
        hash.add(b"MZtest").unwrap();
        let prepared = Prepared {
            _lock: verify(&path, &hash.finish().unwrap()).unwrap(),
            path: Temp(path.clone()),
        };
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        crate::updates::stage(prepared);
        assert!(path.exists());
        crate::updates::exit_result(false);
        assert!(!path.exists());
    }

    #[test]
    fn only_release_asset_and_trusted_redirects() {
        let data=br#"{"tag_name":"v1.10.0","body":"ok","draft":false,"prerelease":false,"assets":[{"name":"NothingVpnSetup.exe","size":20,"browser_download_url":"https://github.com/EXTRBXY/vpn/releases/download/v1.10.0/NothingVpnSetup.exe"}]}"#;
        assert!(parse(data, "1.9.9").unwrap().is_some());
        assert!(parse(data, "1.11").unwrap().is_none());
        let bad = String::from_utf8_lossy(data).replace("EXTRBXY", "other");
        assert!(parse(bad.as_bytes(), "1.0.0").is_err());
        assert!(triple(version()).is_some());
        for v in [
            "http://github.com/a",
            "https://github.com.attacker.test",
            "https://user@github.com",
            "https://github.com:4433",
        ] {
            assert!(!allowed(&Url::parse(v).unwrap()));
        }
        assert!(allowed(
            &Url::parse("https://release-assets.githubusercontent.com/test").unwrap()
        ));
    }
    #[test]
    fn checks_digest_name_and_direct_arguments_without_launching() {
        let hash = Hash::new().unwrap();
        hash.add(b"abc").unwrap();
        assert_eq!(
            hash.finish().unwrap(),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let p = std::env::temp_dir().join(format!("NothingVpnSetup-{}.exe", uuid::Uuid::new_v4()));
        fs::write(&p, b"MZtest").unwrap();
        let temp = Temp(p);
        assert!(verify(&temp.0, "wrong").is_err());
        let cmd = command(&temp.0);
        assert_eq!(cmd.get_program(), temp.0.as_os_str());
        assert!(cmd.get_args().eq(ARGS.iter().map(std::ffi::OsStr::new)));
        assert!(!valid_file(Path::new("other.exe")));
    }
}
