// Проверка конечной точки только по явной команде пользователя. Не меняет
// соединение, WinINET, службу, профиль или сохранённые настройки. TCP RTT
// измеряется отдельно от DNS; это не ICMP и не проверка работы VLESS.
use super::{
    Catalog, Slot,
    probe_net::{Outcome, Target, batch},
};
use crate::{Library, Preview};
use nothing_vpn_storage::Profile;
use slint::{ComponentHandle, Model, SharedString};
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

impl Target {
    pub(super) fn from_profile(p: &Profile) -> Option<Self> {
        let port = u16::try_from(p.port).ok().filter(|p| *p != 0)?;
        let host = p.host.trim().trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() || host.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return None;
        }
        Some(Self {
            id: p.id.clone(),
            host: host.into(),
            port,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Probe {
    Checking(Option<Outcome>),
    Done(Outcome),
}
impl Probe {
    pub(super) fn fields(self) -> (i32, SharedString) {
        match self {
            Self::Checking(_) => (1, "".into()),
            Self::Done(Outcome::Millis(0)) => (2, "<1 мс".into()),
            Self::Done(Outcome::Millis(ms)) => (2, format!("{ms} мс").into()),
            Self::Done(Outcome::Failed) => (3, "Нет связи".into()),
            Self::Done(Outcome::TimedOut) => (3, "Тайм-аут".into()),
        }
    }
    fn previous(self) -> Option<Outcome> {
        match self {
            Self::Checking(value) => value,
            Self::Done(value) => Some(value),
        }
    }
}

fn update_row(ui: &Preview, target: &Target, value: Option<Probe>) {
    let model = ui.global::<Library>().get_profiles();
    let (state, text) = value.map_or((0, SharedString::default()), Probe::fields);
    for i in 0..model.row_count() {
        let Some(mut item) = model.row_data(i) else {
            continue;
        };
        if item.id.as_str() == target.id {
            item.probe_state = state;
            item.probe_text = text.clone();
            model.set_row_data(i, item);
            break;
        }
    }
}

fn set_result(ui: &Preview, catalog: &mut Catalog, target: Target, value: Outcome) {
    if catalog
        .profiles()
        .iter()
        .any(|p| Target::from_profile(p).as_ref() == Some(&target))
    {
        update_row(ui, &target, Some(Probe::Done(value)));
        catalog.probes.insert(target, Probe::Done(value));
    }
}

fn clear_pending(ui: &Preview, catalog: &mut Catalog) {
    catalog.probes.retain(|target, value| {
        if let Probe::Checking(previous) = *value {
            let restored = previous.map(Probe::Done);
            update_row(ui, target, restored);
            if let Some(restored) = restored {
                *value = restored;
                true
            } else {
                false
            }
        } else {
            true
        }
    });
}

pub(super) fn start(ui: &Preview, slot: &Slot, id: Option<&str>) {
    let lib = ui.global::<Library>();
    if !lib.get_active() || lib.get_busy() || ui.get_quitting() || ui.get_working() {
        return;
    }
    let mut locked = slot.lock().unwrap();
    let Some(session) = locked.as_mut() else {
        return;
    };
    if session.probe_cancel.is_some() {
        return;
    }
    let targets: Vec<_> = session
        .catalog
        .profiles()
        .iter()
        .filter(|p| id.is_none_or(|id| p.id == id))
        .filter_map(Target::from_profile)
        .collect();
    if targets.is_empty() {
        return;
    }
    let ticket = Arc::new(AtomicBool::new(false));
    session.probe_cancel = Some(ticket.clone());
    // Update the model in a single pass rather than scanning it once for
    // every profile in a large subscription.
    let ids: HashSet<_> = targets.iter().map(|t| t.id.as_str()).collect();
    for target in &targets {
        let previous = session
            .catalog
            .probes
            .get(target)
            .copied()
            .and_then(Probe::previous);
        session
            .catalog
            .probes
            .insert(target.clone(), Probe::Checking(previous));
    }
    let model = lib.get_profiles();
    for i in 0..model.row_count() {
        let Some(mut item) = model.row_data(i) else {
            continue;
        };
        if ids.contains(item.id.as_str()) {
            item.probe_state = 1;
            item.probe_text = "".into();
            model.set_row_data(i, item);
        }
    }
    lib.set_probing(true);
    drop(locked);
    let weak = ui.as_weak();
    let slot_for_worker = slot.clone();
    let ticket_for_worker = ticket.clone();
    let worker = std::thread::Builder::new()
        .name("profile-tcp-probe".into())
        .spawn(move || {
            let ticket = ticket_for_worker;
            let slot = slot_for_worker;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let failed = runtime.is_err();
            if let Ok(rt) = runtime {
                rt.block_on(batch(targets, &ticket, |target, value| {
                    let slot = slot.clone();
                    let ticket = ticket.clone();
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        let mut state = slot.lock().unwrap();
                        let Some(session) = state.as_mut() else {
                            return;
                        };
                        if session
                            .probe_cancel
                            .as_ref()
                            .is_some_and(|active| Arc::ptr_eq(active, &ticket))
                            && !ticket.load(Ordering::Acquire)
                            && !ui.get_quitting()
                        {
                            set_result(&ui, &mut session.catalog, target, value);
                        }
                    });
                }));
                rt.shutdown_timeout(Duration::from_millis(100));
            }
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let mut state = slot.lock().unwrap();
                let Some(session) = state.as_mut() else {
                    return;
                };
                if session
                    .probe_cancel
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &ticket))
                {
                    clear_pending(&ui, &mut session.catalog);
                    session.probe_cancel = None;
                    let lib = ui.global::<Library>();
                    lib.set_probing(false);
                    if failed {
                        lib.set_notice("Не удалось запустить проверку TCP.".into());
                    }
                }
            });
        });
    if worker.is_err() {
        let mut locked = slot.lock().unwrap();
        if let Some(session) = locked.as_mut() {
            clear_pending(ui, &mut session.catalog);
            session.probe_cancel = None;
        }
        lib.set_probing(false);
        lib.set_notice("Не удалось запустить проверку TCP.".into());
    }
}

pub(super) fn stop(ui: &Preview, slot: &Slot) {
    let mut locked = slot.lock().unwrap();
    if let Some(session) = locked.as_mut() {
        if let Some(ticket) = session.probe_cancel.take() {
            ticket.store(true, Ordering::Release);
            clear_pending(ui, &mut session.catalog);
        }
    }
    ui.global::<Library>().set_probing(false);
}
