//! Защита границы LocalSystem. Не исправляем ACL чужого каталога и не следуем reparse point.
use std::{
    ffi::OsString,
    fs, io,
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GENERIC_ALL, GENERIC_WRITE, HANDLE,
            INVALID_HANDLE_VALUE, LocalFree,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
                GetSecurityInfo, SE_FILE_OBJECT,
            },
            *,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, DELETE, FILE_APPEND_DATA,
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA,
            FILE_WRITE_EA, GetFileInformationByHandle, OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
            WRITE_OWNER,
        },
        System::{
            Com::CoTaskMemFree,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
        UI::Shell::{FOLDERID_ProgramData, FOLDERID_ProgramFiles, SHGetKnownFolderPath},
    },
    core::GUID,
};

pub(super) const PIPE_SDDL: &str =
    "O:SYD:P(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012019B;;;IU)";
const DIRECTORY_SDDL: &str = "O:SYG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
pub(super) const SERVICE_NAME: &str = "NothingVpn";
const SERVICE_DIRECTORY: &str = "NothingVpn";
const RUNTIME_DIRECTORY: &str = "rust-runtime-v1";

pub(super) fn wide(s: &std::ffi::OsStr) -> io::Result<Vec<u16>> {
    let mut buffer: Vec<_> = s.encode_wide().collect();
    if buffer.contains(&0) {
        return Err(io::Error::other("NUL"));
    }
    buffer.push(0);
    Ok(buffer)
}
fn owned(h: HANDLE) -> io::Result<OwnedHandle> {
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    }
}
fn checked(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Недоверенный владелец, ACL или путь службы",
    )
}

pub(super) struct Descriptor(PSECURITY_DESCRIPTOR);
impl Descriptor {
    pub fn from_sddl(s: &str) -> io::Result<Self> {
        let s = wide(std::ffi::OsStr::new(s))?;
        let mut sd = null_mut();
        checked(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(s.as_ptr(), 1, &mut sd, null_mut())
        })?;
        Ok(Self(sd))
    }
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
struct Sid(PSID);
impl Sid {
    fn from_string(s: &str) -> io::Result<Self> {
        let s = wide(std::ffi::OsStr::new(s))?;
        let mut sid = null_mut();
        checked(unsafe { ConvertStringSidToSidW(s.as_ptr(), &mut sid) })?;
        Ok(Self(sid))
    }
}
impl Drop for Sid {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
fn system(sid: PSID) -> bool {
    !sid.is_null() && unsafe { IsWellKnownSid(sid, WinLocalSystemSid) } != 0
}
fn admins(sid: PSID) -> bool {
    !sid.is_null() && unsafe { IsWellKnownSid(sid, WinBuiltinAdministratorsSid) } != 0
}
fn trusted(sid: PSID, installer: Option<&Sid>) -> bool {
    system(sid)
        || admins(sid)
        || installer.is_some_and(|s| !sid.is_null() && unsafe { EqualSid(sid, s.0) } != 0)
}

pub(super) fn is_local_system() -> io::Result<bool> {
    let mut raw = null_mut();
    checked(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) })?;
    let token = owned(raw)?;
    let mut length = 0;
    unsafe {
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut length);
    }
    if length == 0 || length > 65536 {
        return Err(denied());
    }
    let mut words = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
    checked(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            words.as_mut_ptr().cast(),
            length,
            &mut length,
        )
    })?;
    let info = unsafe { &*words.as_ptr().cast::<TOKEN_USER>() };
    Ok(system(info.User.Sid))
}

pub(super) fn is_elevated() -> io::Result<bool> {
    let mut raw = null_mut();
    checked(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) })?;
    let token = owned(raw)?;
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    checked(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    })?;
    Ok(elevation.TokenIsElevated != 0)
}

pub(super) fn known_folder(id: &GUID) -> io::Result<PathBuf> {
    let mut raw = null_mut();
    let result = unsafe { SHGetKnownFolderPath(id, 0, null_mut(), &mut raw) };
    if result < 0 || raw.is_null() {
        if !raw.is_null() {
            unsafe {
                CoTaskMemFree(raw.cast());
            }
        }
        return Err(io::Error::other("Путь Windows недоступен"));
    }
    let mut n = 0;
    unsafe {
        while *raw.add(n) != 0 {
            n += 1;
        }
    }
    let path = PathBuf::from(OsString::from_wide(unsafe {
        std::slice::from_raw_parts(raw, n)
    }));
    unsafe {
        CoTaskMemFree(raw.cast());
    }
    Ok(path)
}

#[derive(Clone, Copy)]
enum Policy {
    PrivateRoot,
    PrivateChild,
    Install,
}
fn audit(owner: PSID, dacl: *mut ACL, sd: PSECURITY_DESCRIPTOR, policy: Policy) -> io::Result<()> {
    let installer = if matches!(policy, Policy::Install) {
        Some(Sid::from_string(TRUSTED_INSTALLER)?)
    } else {
        None
    };
    if !trusted(owner, installer.as_ref()) || dacl.is_null() {
        return Err(denied());
    }
    if matches!(policy, Policy::PrivateRoot) {
        let mut control = 0;
        let mut revision = 0;
        checked(unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut revision) })?;
        if control & SE_DACL_PROTECTED == 0 {
            return Err(denied());
        }
    }
    let mut info = ACL_SIZE_INFORMATION::default();
    checked(unsafe {
        GetAclInformation(
            dacl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    })?;
    let mut has_system = false;
    let mut has_admins = false;
    let write_mask = GENERIC_ALL
        | GENERIC_WRITE
        | FILE_WRITE_DATA
        | FILE_APPEND_DATA
        | FILE_WRITE_EA
        | FILE_WRITE_ATTRIBUTES
        | FILE_DELETE_CHILD
        | DELETE
        | WRITE_DAC
        | WRITE_OWNER;
    for i in 0..info.AceCount {
        let mut raw = null_mut();
        checked(unsafe { GetAce(dacl, i, &mut raw) })?;
        if raw.is_null() {
            return Err(denied());
        }
        let header = unsafe { &*raw.cast::<ACE_HEADER>() };
        // Только стандартные allow/deny ACE. Сложные разрешающие ACE не интерпретируем.
        match header.AceType {
            1 => continue,
            0 => {}
            _ => return Err(denied()),
        }
        if usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>() {
            return Err(denied());
        }
        let ace = unsafe { &*raw.cast::<ACCESS_ALLOWED_ACE>() };
        let sid = (&ace.SidStart as *const u32).cast_mut().cast();
        if unsafe { IsValidSid(sid) } == 0 {
            return Err(denied());
        }
        let is_trusted = trusted(sid, installer.as_ref());
        match policy {
            Policy::PrivateRoot | Policy::PrivateChild => {
                if !is_trusted {
                    return Err(denied());
                }
                if header.AceFlags & (INHERIT_ONLY_ACE as u8) == 0 {
                    has_system |= system(sid) && ace.Mask & FILE_WRITE_DATA != 0;
                    has_admins |= admins(sid) && ace.Mask & FILE_WRITE_DATA != 0;
                }
            }
            Policy::Install => {
                if header.AceFlags & (INHERIT_ONLY_ACE as u8) == 0
                    && !is_trusted
                    && ace.Mask & write_mask != 0
                {
                    return Err(denied());
                }
            }
        }
    }
    if !matches!(policy, Policy::Install) && (!has_system || !has_admins) {
        return Err(denied());
    }
    Ok(())
}

fn inspect(handle: HANDLE, policy: Policy) -> io::Result<()> {
    let mut owner = null_mut();
    let mut acl = null_mut();
    let mut sd = null_mut();
    let result = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd,
        )
    };
    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    let sd = Descriptor(sd);
    audit(owner, acl, sd.0, policy)
}

pub(super) fn no_reparse(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err(denied());
    }
    use std::os::windows::fs::MetadataExt;
    for p in path.ancestors() {
        if fs::symlink_metadata(p)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(denied());
        }
    }
    Ok(())
}

fn guard(path: &Path, directory: bool, policy: Policy) -> io::Result<OwnedHandle> {
    no_reparse(path)?;
    let p = wide(path.as_os_str())?;
    // Запрещаем переименование объекта, пока хост работает. Для EXE/DLL также запрещаем запись.
    let share = if directory {
        FILE_SHARE_READ | FILE_SHARE_WRITE
    } else {
        FILE_SHARE_READ
    };
    let handle = owned(unsafe {
        CreateFileW(
            p.as_ptr(),
            READ_CONTROL | FILE_READ_ATTRIBUTES,
            share,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    })?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    checked(unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) })?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || !directory && info.nNumberOfLinks != 1
    {
        return Err(denied());
    }
    inspect(handle.as_raw_handle(), policy)?;
    Ok(handle)
}

fn private_dir(path: &Path) -> io::Result<OwnedHandle> {
    no_reparse(path.parent().ok_or_else(denied)?)?;
    let sd = Descriptor::from_sddl(DIRECTORY_SDDL)?;
    let p = wide(path.as_os_str())?;
    if unsafe { CreateDirectoryW(p.as_ptr(), &sd.attributes()) } == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
            return Err(e);
        }
    }
    // Не меняем чужой ACL и не удаляем каталог, даже если его заранее создал пользователь.
    guard(path, true, Policy::PrivateRoot)
}

pub(super) struct Installation {
    pub path: PathBuf,
    _guards: Vec<OwnedHandle>,
}
impl Installation {
    pub fn open() -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        let parent = exe.parent().ok_or_else(denied)?;
        let expected = known_folder(&FOLDERID_ProgramFiles)?.join(SERVICE_DIRECTORY);
        no_reparse(parent)?;
        no_reparse(&expected)?;
        let a = parent.canonicalize()?;
        let b = expected.canonicalize()?;
        if !a
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
        {
            return Err(denied());
        }
        let mut guards = vec![
            guard(parent, true, Policy::Install)?,
            guard(&exe, false, Policy::Install)?,
        ];
        for name in ["sing-box.exe", "xray.exe", "wintun.dll"] {
            guards.push(guard(&parent.join(name), false, Policy::Install)?);
        }
        Ok(Self {
            path: parent.to_owned(),
            _guards: guards,
        })
    }
}

pub(super) struct DataDirectory {
    pub path: PathBuf,
    _guards: Vec<OwnedHandle>,
}
impl DataDirectory {
    pub fn open() -> io::Result<Self> {
        let root = known_folder(&FOLDERID_ProgramData)?.join(SERVICE_DIRECTORY);
        let root_guard = private_dir(&root)?;
        let path = root.join(RUNTIME_DIRECTORY);
        let guard = private_dir(&path)?;
        Ok(Self {
            path,
            _guards: vec![root_guard, guard],
        })
    }
    /// Только наши временные каталоги и известные имена файлов; неизвестное/заблокированное оставляем.
    pub fn cleanup_orphans(&self) -> io::Result<usize> {
        cleanup_orphans(&self.path)
    }
}

fn session_name(name: &str) -> bool {
    name.strip_prefix("session-")
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn config_name(name: &str) -> bool {
    if matches!(name, "sing-box.json" | "xray.json") {
        return true;
    }
    let Some((index, digest)) = name.strip_suffix(".srs").and_then(|s| s.split_once('-')) else {
        return false;
    };
    index.len() >= 2
        && index.bytes().all(|b| b.is_ascii_digit())
        && digest.len() == 16
        && digest.bytes().all(|b| b.is_ascii_hexdigit())
}
fn cleanup_orphans(root: &Path) -> io::Result<usize> {
    let mut left = 0;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !session_name(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let path = entry.path();
        let Ok(dir_guard) = guard(&path, true, Policy::PrivateChild) else {
            left += 1;
            continue;
        };
        let Ok(children) = fs::read_dir(&path).and_then(|r| r.collect::<io::Result<Vec<_>>>())
        else {
            left += 1;
            continue;
        };
        let mut files = vec![];
        let mut safe = true;
        for child in children {
            if !config_name(&child.file_name().to_string_lossy()) {
                safe = false;
                break;
            }
            let p = child.path();
            match guard(&p, false, Policy::PrivateChild) {
                Ok(h) => files.push((p, h)),
                Err(_) => {
                    safe = false;
                    break;
                }
            }
        }
        if !safe {
            left += 1;
            continue;
        }
        for (p, h) in files {
            drop(h);
            if fs::remove_file(p).is_err() {
                safe = false;
            }
        }
        drop(dir_guard);
        if !safe || fs::remove_dir(path).is_err() {
            left += 1;
        }
    }
    Ok(left)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_sid_policy_rejects_writable_or_untrusted_acl() {
        fn audit_descriptor(sddl: &str, policy: Policy) -> io::Result<()> {
            let d = Descriptor::from_sddl(sddl)?;
            let mut owner = null_mut();
            let mut acl = null_mut();
            let mut defaulted = 0;
            let mut present = 0;
            checked(unsafe { GetSecurityDescriptorOwner(d.0, &mut owner, &mut defaulted) })?;
            checked(unsafe {
                GetSecurityDescriptorDacl(d.0, &mut present, &mut acl, &mut defaulted)
            })?;
            audit(owner, acl, d.0, policy)
        }
        assert!(audit_descriptor(DIRECTORY_SDDL, Policy::PrivateRoot).is_ok());
        assert!(
            audit_descriptor(
                "O:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;GW;;;BU)",
                Policy::PrivateRoot
            )
            .is_err()
        );
        assert!(
            audit_descriptor(
                "O:BUD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
                Policy::PrivateRoot
            )
            .is_err()
        );
        assert!(
            audit_descriptor(
                "O:SYD:(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
                Policy::PrivateRoot
            )
            .is_err()
        );
        assert!(
            audit_descriptor(
                "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;BU)",
                Policy::Install
            )
            .is_ok()
        );
        assert!(
            audit_descriptor(
                "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;GW;;;BU)",
                Policy::Install
            )
            .is_err()
        );
    }
    #[test]
    fn orphan_names_never_accept_unrelated_files() {
        assert!(session_name("session-0123456789abcdef0123456789abcdef"));
        assert!(!session_name("session-../secret"));
        assert!(config_name("sing-box.json"));
        assert!(config_name("01-0123456789abcdef.srs"));
        assert!(!config_name("../sing-box.json"));
        assert!(!config_name("state.json"));
    }
}
