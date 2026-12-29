// Display preference is local to the Rust UI. No change to the shared DPAPI
// settings schema or to the system appearance. Demo and snapshot never write.
use crate::{Library, Options, Preview};
use nothing_vpn_storage::Store;
use slint::ComponentHandle;
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

fn read_dark(value: Option<bool>, system_light: Option<u32>) -> bool {
    value.unwrap_or(system_light == Some(0))
}

pub fn load() -> bool {
    let value = Store::current_user()
        .and_then(|store| store.load_dark_theme())
        .ok()
        .flatten();
    let system = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(PERSONALIZE)
        .and_then(|key| key.get_value("AppsUseLightTheme"))
        .ok();
    read_dark(value, system)
}

pub fn bind(ui: &Preview, live: bool) {
    let weak = ui.as_weak();
    ui.on_theme_changed(move |dark| {
        let Some(ui) = weak.upgrade() else { return };
        // Library.active implies the single-instance lock was acquired.
        if !live || !ui.global::<Library>().get_active() {
            return;
        }
        if Store::current_user()
            .and_then(|store| store.save_dark_theme(dark))
            .is_err()
        {
            ui.set_dark(!dark);
            ui.global::<Options>()
                .set_note("Не удалось сохранить тему.".into());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_theme_wins_and_missing_value_falls_back_to_windows() {
        assert!(read_dark(Some(true), Some(1)));
        assert!(!read_dark(Some(false), Some(0)));
        assert!(read_dark(None, Some(0)));
        assert!(!read_dark(None, None));
    }
}
