//! Метаданные PE для списка TUN Apps. Ничего не запускаем, читаем локальные ресурсы.
use std::{ffi::c_void, path::Path, ptr::null_mut, slice};
use windows_sys::Win32::{
    Graphics::Gdi::*,
    Storage::FileSystem::{
        GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    },
    System::WindowsProgramming::{DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
    UI::{
        Shell::ExtractIconExW,
        WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON},
    },
};

pub const SIDE: u32 = 32;
const PIXEL_BYTES: usize = SIDE as usize * SIDE as usize * 4;

pub struct Identity {
    pub name: String,
    pub rgba: Option<Vec<u8>>,
}

fn clean_name(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(128)
        .collect()
}

pub fn fallback(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let stem = name
        .get(..name.len().saturating_sub(4))
        .filter(|_| name.to_ascii_lowercase().ends_with(".exe"))
        .unwrap_or(name);
    let title = clean_name(stem);
    if title.is_empty() {
        "Программа".into()
    } else {
        title
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn local_drive(path: &str) -> bool {
    if !matches!(
        path.as_bytes(),
        [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\' | b'/', ..]
    ) {
        return false;
    }
    let root = wide(&format!("{}\\", &path[..2]));
    matches!(
        unsafe { GetDriveTypeW(root.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_CDROM | DRIVE_RAMDISK
    )
}

fn local_exe(input: &str) -> Option<String> {
    let path = nothing_vpn_storage::normalize_app_path(input)?;
    if !local_drive(&path) || !path.to_ascii_lowercase().ends_with(".exe") {
        return None;
    }
    let canonical = std::fs::canonicalize(path).ok()?;
    let text = canonical.to_str()?;
    let text = text.strip_prefix(r"\\?\").unwrap_or(text);
    if !local_drive(text)
        || !text.to_ascii_lowercase().ends_with(".exe")
        || !Path::new(text).is_file()
    {
        return None;
    }
    Some(text.into())
}

pub fn describe(path: &str, preferred: &str) -> Identity {
    let preferred = clean_name(preferred);
    let fallback = if preferred.is_empty() {
        fallback(path)
    } else {
        preferred
    };
    let Some(path) = local_exe(path) else {
        return Identity {
            name: fallback,
            rgba: None,
        };
    };
    let file = wide(&path);
    Identity {
        name: description(&file).unwrap_or(fallback),
        rgba: icon(&file),
    }
}

// VerQueryValue возвращает указатель внутрь буфера: проверяем границы и выравнивание.
fn query<'a>(block: &'a [u32], key: &str, units: bool) -> Option<&'a [u16]> {
    let mut ptr = null_mut();
    let mut n = 0u32;
    if unsafe { VerQueryValueW(block.as_ptr().cast(), wide(key).as_ptr(), &mut ptr, &mut n) } == 0
        || ptr.is_null()
        || (ptr as usize) % 2 != 0
    {
        return None;
    }
    let bytes = if units {
        (n as usize).checked_mul(2)?
    } else {
        n as usize
    };
    let start = (ptr as usize).checked_sub(block.as_ptr() as usize)?;
    if bytes % 2 != 0 || start.checked_add(bytes)? > std::mem::size_of_val(block) {
        return None;
    }
    Some(unsafe { slice::from_raw_parts(ptr.cast::<u16>(), bytes / 2) })
}

fn description(path: &[u16]) -> Option<String> {
    let mut ignored = 0;
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), &mut ignored) };
    if size == 0 || size > 1024 * 1024 {
        return None;
    }
    let mut block = vec![0u32; (size as usize).div_ceil(4)];
    if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, block.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let languages = query(&block, r"\VarFileInfo\Translation", false).unwrap_or(&[]);
    let mut pairs: Vec<_> = languages
        .chunks_exact(2)
        .take(32)
        .map(|p| (p[0], p[1]))
        .collect();
    // Стандартные варианты для PE без таблицы переводов.
    pairs.extend([(0x0409, 0x04b0), (0x0409, 0x04e4)]);
    for (lang, code) in pairs {
        let key = format!(r"\StringFileInfo\{lang:04x}{code:04x}\FileDescription");
        if let Some(raw) = query(&block, &key, true) {
            let raw = raw.split(|v| *v == 0).next().unwrap_or(&[]);
            let name = clean_name(&String::from_utf16_lossy(raw));
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

struct OwnedIcon(HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut c_void,
}
impl Surface {
    fn new() -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIDE as i32,
                biHeight: -(SIDE as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            if old.is_null() || old as isize == -1 {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                old,
                bits,
            })
        }
    }
    fn draw(&self, icon: HICON, background: u8) -> Option<Vec<u8>> {
        unsafe {
            // GDI может откладывать записи в DIB; синхронизируем перед доступом к памяти.
            GdiFlush();
            std::ptr::write_bytes(self.bits.cast::<u8>(), background, PIXEL_BYTES);
            if DrawIconEx(
                self.dc,
                0,
                0,
                icon,
                SIDE as i32,
                SIDE as i32,
                0,
                null_mut(),
                DI_NORMAL,
            ) == 0
            {
                return None;
            }
            GdiFlush();
            Some(slice::from_raw_parts(self.bits.cast::<u8>(), PIXEL_BYTES).to_vec())
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

// Разность рисунков на белом и чёрном фоне восстанавливает прозрачность
// как современных alpha-иконок, так и обычной AND/XOR маски. Цвет — RGBA, не BGRA.
fn recover_rgba(black: &[u8], white: &[u8]) -> Vec<u8> {
    black
        .chunks_exact(4)
        .zip(white.chunks_exact(4))
        .flat_map(|(b, w)| {
            let delta = (0..3)
                .map(|i| w[i].saturating_sub(b[i]) as u32)
                .sum::<u32>();
            let alpha = 255 - ((delta + 1) / 3).min(255);
            let channel = |i: usize| {
                if alpha == 0 {
                    0
                } else {
                    ((b[i] as u32 * 255 + alpha / 2) / alpha).min(255) as u8
                }
            };
            [channel(2), channel(1), channel(0), alpha as u8]
        })
        .collect()
}

fn icon(path: &[u16]) -> Option<Vec<u8>> {
    let mut raw = null_mut();
    let count = unsafe { ExtractIconExW(path.as_ptr(), 0, &mut raw, null_mut(), 1) };
    if raw.is_null() {
        return None;
    }
    let icon = OwnedIcon(raw);
    if count != 1 {
        return None;
    }
    let surface = Surface::new()?;
    let black = surface.draw(icon.0, 0)?;
    let white = surface.draw(icon.0, 255)?;
    let rgba = recover_rgba(&black, &white);
    rgba.chunks_exact(4).any(|p| p[3] != 0).then_some(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_path_fallback_and_alpha_reconstruction() {
        assert_eq!(fallback(r"C:\Программы\Browser.EXE"), "Browser");
        assert_eq!(fallback(r"C:\Missing\test.exe"), "test");
        assert_eq!(
            recover_rgba(
                &[0, 0, 0, 0, 0, 0, 128, 0, 30, 20, 10, 0],
                &[255, 255, 255, 0, 127, 127, 255, 255, 30, 20, 10, 255]
            ),
            [0, 0, 0, 0, 255, 0, 0, 128, 10, 20, 30, 255]
        );
        let bad = describe(r"C:\Missing\test.exe", "");
        assert_eq!(bad.name, "test");
        assert!(bad.rgba.is_none());
        assert!(!local_drive(r"\\server\share\app.exe"));
    }

    #[test]
    fn native_windows_exe_icon_and_description() {
        // Сам PE тестов Rust может не содержать icon/version; Explorer содержит.
        let root = std::env::var("SystemRoot").unwrap();
        let path = format!(r"{root}\explorer.exe");
        assert!(description(&wide(&path)).is_some());
        let row = describe(&path, "");
        assert!(!row.name.is_empty());
        let rgba = row.rgba.expect("native PE icon");
        assert_eq!(rgba.len(), PIXEL_BYTES);
        assert!(rgba.chunks_exact(4).any(|p| p[3] > 0));
    }
}
