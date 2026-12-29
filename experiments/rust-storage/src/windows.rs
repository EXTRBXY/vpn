use crate::{Error, Result};
use std::ffi::OsString;
use std::io::Write;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::*,
    Storage::FileSystem::{MoveFileW, ReplaceFileW},
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

pub(crate) fn user_root() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|p| !p.to_string_lossy().trim().is_empty());
    if let Some(dir) = local.or_else(local_app_data) {
        return Ok(PathBuf::from(dir).join("NothingVpn.Tray"));
    }
    let exe = std::env::current_exe().map_err(|_| Error::Read)?;
    Ok(exe.parent().ok_or(Error::Read)?.join(".data"))
}

fn local_app_data() -> Option<OsString> {
    let mut raw = null_mut();
    // KF_FLAG_DONT_VERIFY. Получение пути само по себе не создаёт каталог.
    unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0x4000, null_mut(), &mut raw);
        let result = if hr >= 0 && !raw.is_null() {
            let mut size = 0;
            while *raw.add(size) != 0 {
                size += 1;
            }
            Some(OsString::from_wide(std::slice::from_raw_parts(raw, size)))
        } else {
            None
        };
        CoTaskMemFree(raw.cast());
        result
    }
}

fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
}

pub(crate) struct Plaintext(pub Vec<u8>);
impl Drop for Plaintext {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

pub(crate) fn protect(data: &[u8]) -> Result<Vec<u8>> {
    dpapi(data, true)
}

pub(crate) fn unprotect(data: &[u8]) -> Result<Plaintext> {
    dpapi(data, false).map(Plaintext)
}

fn dpapi(data: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let error = if encrypt { Error::Write } else { Error::Read };
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().map_err(|_| error)?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // Нет дополнительной энтропии и CRYPTPROTECT_LOCAL_MACHINE. Схема .NET CurrentUser.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err(error);
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = bytes.to_vec();
        if !encrypt {
            wipe(bytes);
        }
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

pub(crate) fn sha256(key: &[u8]) -> Result<[u8; 32]> {
    let mut digest = [0; 32];
    let len = key.len().try_into().map_err(|_| Error::Identity)?;
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            null(),
            0,
            key.as_ptr(),
            len,
            digest.as_mut_ptr(),
            32,
        )
    };
    if status < 0 {
        Err(Error::Identity)
    } else {
        Ok(digest)
    }
}

fn wide(path: &Path) -> Result<Vec<u16>> {
    let mut units: Vec<u16> = path.as_os_str().encode_wide().collect();
    if units.contains(&0) {
        return Err(Error::Write);
    }
    units.push(0);
    Ok(units)
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

// Во временный файл попадает только шифротекст. При восстановлении не затираем хорошую .bak.
pub(crate) fn atomic_write(path: &Path, encrypted: &[u8], backup: Option<&Path>) -> Result<()> {
    let dir = path.parent().ok_or(Error::Write)?;
    std::fs::create_dir_all(dir).map_err(|_| Error::Write)?;
    let mut random = [0; 16];
    if unsafe {
        BCryptGenRandom(
            null_mut(),
            random.as_mut_ptr(),
            16,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } < 0
    {
        return Err(Error::Write);
    }
    let tmp = dir.join(format!(".{:032x}.tmp", u128::from_le_bytes(random)));
    let mut file = std::fs::File::create_new(&tmp).map_err(|_| Error::Write)?;
    let guard = Temp(tmp);
    let written = file.write_all(encrypted).and_then(|_| file.sync_all());
    drop(file);
    written.map_err(|_| Error::Write)?;
    let from = wide(&guard.0)?;
    let to = wide(path)?;
    let bak = backup.map(wide).transpose()?;
    let exists = path.try_exists().map_err(|_| Error::Write)?;
    let ok = unsafe {
        if exists {
            ReplaceFileW(
                to.as_ptr(),
                from.as_ptr(),
                bak.as_ref().map_or(null(), |p| p.as_ptr()),
                0,
                null(),
                null(),
            )
        } else {
            MoveFileW(from.as_ptr(), to.as_ptr())
        }
    };
    if ok == 0 { Err(Error::Write) } else { Ok(()) }
}
