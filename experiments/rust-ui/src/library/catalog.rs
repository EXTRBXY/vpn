use super::{probe_net::Target, probes::Probe};
use crate::{Entry, Library, Preview, Quota};
use nothing_vpn_storage::{
    CloseBehavior, DnsMode, Mode, Profile, Result, Snapshot, Source, Store, Subscription,
};
use slint::ComponentHandle;
use std::collections::{HashMap, HashSet};

pub(super) struct Catalog {
    pub(super) data: Snapshot,
    pub(super) subs: Vec<Subscription>,
    pub(super) backup: bool,
    pub(super) probes: HashMap<Target, Probe>,
}
impl Catalog {
    pub(super) fn load(store: &Store) -> Result<Self> {
        let data = store.snapshot()?;
        let subs = store.subscriptions()?;
        let backup =
            [data.settings.source, data.profiles.source, subs.source].contains(&Source::Backup);
        Ok(Self {
            data,
            subs: subs.value,
            backup,
            probes: HashMap::new(),
        })
    }
    pub(super) fn profiles(&self) -> &[Profile] {
        &self.data.profiles.value.visible
    }
    pub(super) fn sources(&self, profile: &Profile) -> String {
        self.data
            .profiles
            .value
            .sources(&profile.id)
            .iter()
            .map(|id| match id {
                None => "Вручную",
                Some(id) => self
                    .subs
                    .iter()
                    .find(|s| s.id.eq_ignore_ascii_case(id))
                    .map(|s| s.name.as_str())
                    .unwrap_or("Подписка"),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
    pub(super) fn inherit_probes(&mut self, previous: &mut Self) {
        let valid: HashSet<_> = self
            .profiles()
            .iter()
            .filter_map(Target::from_profile)
            .collect();
        self.probes = std::mem::take(&mut previous.probes);
        self.probes.retain(|target, _| valid.contains(target));
    }
    pub(super) fn show(&self, ui: &Preview) {
        let lib = ui.global::<Library>();
        let entries = self
            .profiles()
            .iter()
            .map(|p| {
                let (probe_state, probe_text) = Target::from_profile(p)
                    .and_then(|target| self.probes.get(&target).copied())
                    .map_or((0, slint::SharedString::default()), Probe::fields);
                Entry {
                    id: p.id.as_str().into(),
                    probe_state,
                    probe_text,
                    title: display(&p.name).into(),
                    detail: format!(
                        "{}  ·  {}",
                        p.transport.to_ascii_uppercase(),
                        self.sources(p)
                    )
                    .into(),
                }
            })
            .collect::<Vec<_>>();
        let names = entries.iter().map(|v| v.title.clone()).collect::<Vec<_>>();
        lib.set_profiles(entries.as_slice().into());
        lib.set_subscriptions(
            self.subs
                .iter()
                .map(|s| {
                    let status = if s.last_error.is_some() {
                        "Ошибка"
                    } else if s.last_sync_utc.is_some() {
                        "Обновлено"
                    } else {
                        "Не загружено"
                    };
                    let detail = if s.enabled {
                        format!("{status}  ·  каждые {} ч", s.update_interval_hours)
                    } else {
                        format!("{status}  ·  вручную")
                    };
                    Entry {
                        title: display(&s.name).into(),
                        detail: detail.into(),
                        ..Default::default()
                    }
                })
                .collect::<Vec<_>>()
                .as_slice()
                .into(),
        );
        lib.set_quotas(
            self.subs
                .iter()
                .map(quota_summary)
                .collect::<Vec<_>>()
                .as_slice()
                .into(),
        );
        let s = &self.data.settings.value;
        ui.set_to_tray(s.close_behavior == CloseBehavior::Tray);
        ui.set_selected(-1);
        ui.set_local_data(true);
        ui.set_saved_profiles(names.as_slice().into());
        ui.set_empty(names.is_empty());
        show_selection(ui, &self.data);
        ui.set_saved_dns(if s.dns_mode == DnsMode::System {
            "Системный".into()
        } else {
            format!("DoH · {}", s.doh_server).into()
        });
        ui.set_saved_rules(s.user_rule_sets.iter().filter(|r| r.enabled).count() as i32);
    }
}
pub fn show_selection(ui: &Preview, data: &Snapshot) {
    let selected = data.selected_index();
    ui.set_profile_id(
        selected
            .map(|i| data.profiles.value.visible[i].id.as_str())
            .unwrap_or_default()
            .into(),
    );
    ui.set_selected(selected.map_or(-1, |i| i as i32));
    ui.set_mode(match data.settings.value.mode {
        Mode::Proxy => 0,
        Mode::Tun => 1,
        Mode::TunApps => 2,
    });
}

fn display(name: &str) -> String {
    if name.trim().is_empty() {
        "Без названия".into()
    } else {
        name.replace(['\r', '\n', '\t'], " ")
    }
}

// Для графика используются только сведения, полученные от сервера подписки.
// Не подменяем неизвестное значение нулём и не выдаём расход за текущую скорость.
pub(super) fn quota_summary(row: &Subscription) -> Quota {
    let valid = |v: Option<i64>| v.filter(|n| *n >= 0);
    let upload = valid(row.upload);
    let download = valid(row.download);
    let used = upload.zip(download).map(|(a, b)| a.saturating_add(b));
    let total = valid(row.total);
    let gib = |n: i64| format!("{:.2} ГиБ", n as f64 / 1073741824.);
    let spent = used
        .map(|n| format!("{} израсходовано", gib(n)))
        .or_else(|| upload.or(download).map(|n| format!("Известно {}", gib(n))))
        .unwrap_or_else(|| "Нет данных о расходе".to_string());
    let limit = match total {
        Some(0) => "Без лимита".to_string(),
        Some(n) => format!("Лимит {}", gib(n)),
        None => "Лимит неизвестен".to_string(),
    };
    let fraction = used
        .zip(total.filter(|n| *n > 0))
        .map(|(a, b)| (a as f64 / b as f64) as f32);
    let synced = row.last_sync_utc.as_ref().map(|sync| {
        format!(
            "{} UTC",
            sync.as_str()
                .chars()
                .take(16)
                .collect::<String>()
                .replace('T', " ")
        )
    });
    let detail = match (row.last_error.is_some(), synced) {
        (true, Some(date)) => format!("Ошибка обновления · данные от {date}"),
        (true, None) => "Ошибка обновления".into(),
        (false, Some(date)) => format!("Данные от {date}"),
        (false, None) => "Не синхронизировано".into(),
    };
    let expiry = if let Some(date) = &row.expire_utc {
        format!(
            "Действует до {}",
            date.as_str().chars().take(10).collect::<String>()
        )
    } else if row.expiration_known == Some(true) {
        "Бессрочно".into()
    } else {
        String::new()
    };
    Quota {
        title: display(&row.name).into(),
        spent: spent.into(),
        limit: limit.into(),
        detail: detail.into(),
        expiry: expiry.into(),
        fraction: fraction.unwrap_or(0.),
        bounded: fraction.is_some(),
        warning: row.last_error.is_some() || fraction.is_some_and(|p| p >= 1.),
    }
}
pub(super) fn subscription_details(row: &Subscription) -> String {
    let mut fields = Vec::new();
    if row.last_error.is_some() {
        fields.push("Ошибка обновления".into());
    }
    if let Some(sync) = &row.last_sync_utc {
        fields.push(format!(
            "Синхронизация {}",
            sync.as_str()
                .chars()
                .take(16)
                .collect::<String>()
                .replace('T', " ")
        ));
    }
    let gib = |n: i64| format!("{:.2} ГиБ", n as f64 / 1073741824.);
    if row.upload.is_some() || row.download.is_some() {
        fields.push(format!(
            "Расход {}",
            gib(row
                .upload
                .unwrap_or(0)
                .saturating_add(row.download.unwrap_or(0)))
        ));
    }
    if let Some(n) = row.total {
        fields.push(if n == 0 {
            "Без лимита".into()
        } else {
            format!("Лимит {}", gib(n))
        });
    }
    if let Some(expire) = &row.expire_utc {
        fields.push(format!(
            "До {}",
            expire.as_str().chars().take(10).collect::<String>()
        ));
    } else if row.expiration_known == Some(true) {
        fields.push("Бессрочно".into());
    }
    fields.join("  ·  ")
}

#[cfg(test)]
mod quota_tests {
    use super::*;
    #[test]
    fn only_complete_nonnegative_traffic_and_positive_limit_form_a_meter() {
        let mut row = Subscription {
            name: "Тест".into(),
            upload: Some(20),
            download: Some(30),
            total: Some(100),
            ..Default::default()
        };
        let q = quota_summary(&row);
        assert!(q.bounded);
        assert!((q.fraction - 0.5).abs() < 0.0001);
        assert!(!q.warning);
        row.download = None;
        let q = quota_summary(&row);
        assert!(!q.bounded);
        assert!(q.spent.as_str().starts_with("Известно"));
        row.download = Some(30);
        row.total = Some(0);
        let q = quota_summary(&row);
        assert!(!q.bounded);
        assert_eq!(q.limit.as_str(), "Без лимита");
        row.total = Some(25);
        let q = quota_summary(&row);
        assert!(q.bounded && q.warning);
        assert_eq!(q.fraction, 2.);
        row.upload = Some(-1);
        row.download = Some(-2);
        row.last_error = Some("тайный адрес".into());
        let q = quota_summary(&row);
        assert!(!q.bounded && q.warning);
        assert_eq!(q.spent.as_str(), "Нет данных о расходе");
        assert!(!q.detail.as_str().contains("тайный адрес"));
    }
}
