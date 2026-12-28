use std::{
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt,
        io::{FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::{Diagnostics::ToolHelp::*, Threading::*},
    UI::Controls::Dialogs::*,
};

pub enum FileKind {
    Program,
    Rules,
    Log,
}

pub fn choose(kind: FileKind) -> Option<PathBuf> {
    let filter = match kind {
        FileKind::Program => "Программы (*.exe)\0*.exe\0\0",
        FileKind::Rules => "Правила (*.srs)\0*.srs\0\0",
        FileKind::Log => "Текстовый журнал (*.txt)\0*.txt\0\0",
    }
    .encode_utf16()
    .collect::<Vec<_>>();
    let mut name = vec![0u16; 32768];
    let save = matches!(kind, FileKind::Log);
    if save {
        for (slot, c) in name.iter_mut().zip("NothingVpn-log.txt".encode_utf16()) {
            *slot = c;
        }
    }
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: name.as_mut_ptr(),
        nMaxFile: name.len() as u32,
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        ..Default::default()
    };
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut dialog)
        } else {
            GetOpenFileNameW(&mut dialog)
        }
    };
    if ok == 0 {
        return None;
    }
    Some(OsString::from_wide(&name[..name.iter().position(|v| *v == 0)?]).into())
}

// Только по команде пользователя. Пути остаются в памяти до выбора программы.
pub fn running_apps() -> Vec<String> {
    let mut paths = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return paths;
        }
        let _snapshot = OwnedHandle::from_raw_handle(snap);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snap, &mut entry);
        let mut name = vec![0u16; 32768];
        while more != 0 {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
            if !process.is_null() {
                let _owned = OwnedHandle::from_raw_handle(process);
                let mut n = name.len() as u32;
                if QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut n) != 0 {
                    let path = String::from_utf16_lossy(&name[..n as usize]);
                    if path.to_ascii_lowercase().ends_with(".exe") {
                        paths.push(path);
                    }
                }
            }
            more = Process32NextW(snap, &mut entry);
        }
    }
    paths.sort_by_cached_key(|p| p.rsplit('\\').next().unwrap_or("").to_lowercase());
    let mut seen = std::collections::HashSet::new();
    paths.retain(|p| seen.insert(p.to_lowercase()));
    paths
}
