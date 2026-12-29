use crate::Preview;
use nothing_vpn_storage::{DnsMode, Mode, Snapshot, Source};
use slint::{ComponentHandle, SharedString};

struct ViewData {
    names: Vec<String>,
    selected: i32,
    mode: i32,
    dns: String,
    enabled_rules: i32,
    backup: bool,
}

impl ViewData {
    // Только данные для отображения покидают рабочий поток.
    fn from_snapshot(data: Snapshot) -> Result<Self, &'static str> {
        if data.settings.source == Source::Missing && data.profiles.source == Source::Missing {
            return Err("Нет сохранённых профилей или настроек. Файлы не создавались.");
        }
        let selected = data.selected_index().map_or(-1, |i| i as i32);
        let state = data.settings.value;
        let names = data
            .profiles
            .value
            .visible
            .into_iter()
            .map(|p| {
                let name = p.name.trim();
                if name.is_empty() {
                    "Без названия".to_owned()
                } else {
                    name.replace(['\r', '\n', '\t'], " ")
                }
            })
            .collect();
        Ok(Self {
            names,
            selected,
            mode: match state.mode {
                Mode::Proxy => 0,
                Mode::Tun => 1,
                Mode::TunApps => 2,
            },
            dns: match state.dns_mode {
                DnsMode::System => "Системный".into(),
                DnsMode::Doh => format!("DoH · {}", state.doh_server),
            },
            enabled_rules: state.user_rule_sets.iter().filter(|r| r.enabled).count() as i32,
            backup: data.profiles.source == Source::Backup
                || data.settings.source == Source::Backup,
        })
    }

    fn apply(self, ui: &Preview) {
        let count = self.names.len();
        let names = self
            .names
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>();
        ui.set_connected(false);
        ui.set_selected(-1);
        ui.set_saved_profiles(names.as_slice().into());
        ui.set_empty(count == 0);
        ui.set_local_data(true);
        ui.set_selected(self.selected);
        ui.set_mode(self.mode);
        ui.set_saved_dns(self.dns.into());
        ui.set_saved_rules(self.enabled_rules);
        let note = if self.backup {
            "Использована резервная копия. Файлы не изменены."
        } else {
            "Изменения останутся в этом окне."
        };
        ui.set_storage_message(format!("Профилей — {count}. {note}").into());
    }
}

pub fn bind(ui: &Preview) {
    let weak = ui.as_weak();
    ui.on_read_storage(move || {
        let Some(window) = weak.upgrade() else { return };
        if window.get_loading() {
            return;
        }
        window.set_loading(true);
        let target = weak.clone();
        let worker = std::thread::Builder::new()
            .name("storage-preview".into())
            .spawn(move || {
                let result = Snapshot::current_user()
                    .map_err(|_| "Не удалось прочитать данные. Файлы не изменены.")
                    .and_then(ViewData::from_snapshot);
                let _ = target.upgrade_in_event_loop(move |window| {
                    window.set_loading(false);
                    match result {
                        Ok(data) => data.apply(&window),
                        Err(message) => window.set_storage_message(message.into()),
                    }
                });
            });
        if worker.is_err() {
            window.set_loading(false);
            window.set_storage_message("Не удалось начать чтение.".into());
        }
    });
}

pub fn sample(ui: &Preview) {
    ViewData {
        names: (1..=100)
            .map(|i| format!("Тестовый профиль с длинным именем · {i}"))
            .collect(),
        selected: 1,
        mode: 2,
        dns: "Системный".into(),
        enabled_rules: 2,
        backup: true,
    }
    .apply(ui);
}

#[cfg(test)]
mod tests {
    use super::*;
    use nothing_vpn_storage::{Profile, Store};

    #[test]
    fn preview_reads_the_selected_profile_and_settings_without_writing() {
        let root = std::env::temp_dir().join(format!("NothingVpn.UI.{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let read = || ViewData::from_snapshot(Snapshot::read(&root).unwrap());
        assert!(read().is_err());
        let store = Store::new(&root);
        for id in ["one", "two"] {
            store
                .upsert(
                    Profile {
                        id: id.into(),
                        name: format!("Узел {id}"),
                        ..Default::default()
                    },
                    false,
                )
                .unwrap();
        }
        store
            .update_settings(|s| {
                s.active_profile_id = Some("TWO".into());
                s.mode = Mode::TunApps;
                s.dns_mode = DnsMode::System;
                s.user_rule_sets[0].enabled = true;
            })
            .unwrap();
        let state = root.join("state.json");
        std::fs::rename(&state, root.join("state.json.bak")).unwrap();
        let view = read().unwrap();
        assert!(view.backup && !state.exists());
        assert_eq!(view.names, ["Узел one", "Узел two"]);
        assert_eq!((view.selected, view.mode, view.enabled_rules), (1, 2, 1));
        assert_eq!(view.dns, "Системный");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
