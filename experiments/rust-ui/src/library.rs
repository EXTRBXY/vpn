mod catalog;
mod jobs;
mod preview;
mod probe_net;
mod probe_route;
mod probes;

use crate::{Library, Preview, instance, startup::Startup};
pub use catalog::show_selection;
use catalog::{Catalog, subscription_details};
use jobs::{Fetch, Job};
use nothing_vpn_storage::{Engine, Error, HttpClient, Mode, Result, Store};
pub use preview::{sample, smoke};
use slint::{CloseRequestResponse, ComponentHandle, SharedString};
use std::sync::mpsc;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime};

const APP: &str = "NothingVpn.Desktop.Wpf";
const CLIPBOARD: Error = Error::Invalid("Буфер обмена недоступен.");
const INSTANCE: Error = Error::Invalid("Не удалось открыть канал окна. Повторите запуск клиента.");
const INTERVAL: Duration = Duration::from_secs(15 * 60);

fn storage_alert(recovered: bool) {
    let text = if recovered {
        "Повреждённый файл данных восстановлен из резервной копии."
    } else {
        "Некоторые данные не удалось прочитать. Резервные файлы сохранены для восстановления."
    };
    crate::journal::event("app/storage", if recovered { 3 } else { 4 }, text);
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide.as_ptr(),
            windows_sys::core::w!("Connecting Bridge"),
            if recovered {
                MB_ICONWARNING
            } else {
                MB_ICONERROR
            },
        );
    }
}

struct Session {
    _guard: instance::Primary,
    fetch: Fetch,
    store: Arc<Store>,
    catalog: Catalog,
    next_check: Instant,
    cancelled: Arc<AtomicBool>,
    probe_cancel: Option<Arc<AtomicBool>>,
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(ticket) = self.probe_cancel.take() {
            ticket.store(true, Ordering::Release);
        }
    }
}

type Slot = Arc<Mutex<Option<Session>>>;
fn cancel(slot: &Slot) {
    if let Some(session) = slot.lock().unwrap().as_ref() {
        session.cancelled.store(true, Ordering::Release);
        session.store.cancel_refreshes();
    }
}

// Copy the entire draft, not the displayed (possibly scrolled/masked) text or a saved profile.
pub(crate) fn clipboard_action(
    lib: &Library<'_>,
    action: &str,
    read: impl FnOnce() -> Result<String>,
    write: impl FnOnce(String) -> Result<()>,
) -> Result<()> {
    match action {
        "copy" => {
            let value = lib.get_link();
            if value.is_empty() {
                return Err(Error::Invalid("Нет ссылки для копирования."));
            }
            write(value.to_string())?;
            lib.set_notice("Ссылка скопирована. Она содержит ключи доступа.".into());
        }
        "paste" => {
            let value = read()?;
            if value.len() > 4 * 1024 * 1024 {
                return Err(Error::Invalid("Слишком большой объём текста."));
            }
            if value.trim().is_empty() {
                return Err(Error::Invalid("В буфере обмена нет ссылки."));
            }
            lib.set_link(value.trim().into());
            lib.set_notice("".into());
        }
        _ => return Err(Error::Superseded),
    }
    Ok(())
}

fn prepare(ui: &Preview, session: &mut Session, action: &str, index: i32) -> Result<Option<Job>> {
    let lib = ui.global::<Library>();
    let catalog = &session.catalog;
    let profile = || {
        catalog
            .profiles()
            .get(index as usize)
            .ok_or(Error::Superseded)
    };
    let subscription = || catalog.subs.get(index as usize).ok_or(Error::Superseded);
    let job = match action {
        "profile" => {
            lib.invoke_clear_fields();
            lib.set_index(index);
            if index >= 0 {
                let p = profile()?;
                lib.set_name(p.name.as_str().into());
                lib.set_link(p.to_vless()?.into());
                lib.set_engine(match p.engine {
                    Engine::Auto => 0,
                    Engine::SingBox => 1,
                    Engine::Xray => 2,
                });
                let detail = if p.subscription_id.is_some() {
                    "При сохранении будет создана ручная версия.".into()
                } else {
                    catalog.sources(p)
                };
                lib.set_detail(detail.into());
            } else {
                lib.set_engine(-1);
                lib.set_detail("Кнопка вставки принимает несколько ссылок. При повторном импорте сохраняется выбранный ранее движок.".into());
            }
            ui.set_page(7);
            return Ok(None);
        }
        "subscription" => {
            lib.invoke_clear_fields();
            lib.set_index(index);
            if index >= 0 {
                let s = subscription()?;
                lib.set_name(s.name.as_str().into());
                lib.set_link(s.url.as_str().into());
                lib.set_enabled(s.enabled);
                lib.set_proxy(s.use_system_proxy);
                lib.set_detail(subscription_details(s).into());
            } else {
                lib.set_name("Подписка".into());
            }
            ui.set_page(8);
            return Ok(None);
        }
        "paste" | "copy" => {
            clipboard_action(
                &lib,
                action,
                || {
                    arboard::Clipboard::new()
                        .and_then(|mut c| c.get_text())
                        .map_err(|_| CLIPBOARD)
                },
                |text| {
                    arboard::Clipboard::new()
                        .and_then(|mut c| c.set_text(text))
                        .map_err(|_| CLIPBOARD)
                },
            )?;
            return Ok(None);
        }
        "mode" => Job::Mode(match index {
            0 => Mode::Proxy,
            1 => Mode::Tun,
            2 => Mode::TunApps,
            _ => return Err(Error::Superseded),
        }),
        "select" => Job::Select(profile()?.id.clone()),
        "delete-profile" => Job::Delete(profile()?.clone()),
        "delete-sub" => Job::DeleteSub(subscription()?.clone()),
        "save-profile" => Job::Import(
            if index < 0 {
                None
            } else {
                Some(profile()?.clone())
            },
            lib.get_link().to_string(),
            lib.get_name().to_string(),
            match lib.get_engine() {
                0 => Some(Engine::Auto),
                1 => Some(Engine::SingBox),
                2 => Some(Engine::Xray),
                _ => None,
            },
        ),
        "save-sub" => Job::SaveSub(
            if index < 0 {
                None
            } else {
                Some(subscription()?.clone())
            },
            lib.get_name().to_string(),
            lib.get_link().to_string(),
            lib.get_enabled(),
            lib.get_proxy(),
        ),
        "refresh" => Job::Refresh(vec![subscription()?.id.clone()], false),
        "all" | "due" => {
            let due = action == "due";
            if due {
                if Instant::now() < session.next_check {
                    return Ok(None);
                }
                session.next_check = Instant::now() + INTERVAL;
            }
            let ids = catalog
                .subs
                .iter()
                .filter(|s| !due || s.due(SystemTime::now()))
                .map(|s| s.id.clone())
                .collect::<Vec<_>>();
            if ids.is_empty() {
                return Ok(None);
            }
            Job::Refresh(ids, due)
        }
        _ => return Err(Error::Superseded),
    };
    Ok(Some(job))
}

fn busy(ui: &Preview, value: bool, network: bool) {
    let lib = ui.global::<Library>();
    lib.set_busy(value);
    lib.set_network(value && network);
    ui.invoke_update_tray();
    if value {
        lib.set_notice(
            if network {
                "Загрузка подписок…"
            } else {
                "Обработка…"
            }
            .into(),
        );
    }
}

fn close(ui: &Preview, slot: &Slot) {
    let lib = ui.global::<Library>();
    lib.invoke_clear_fields();
    lib.set_active(false);
    lib.set_probing(false);
    lib.set_profiles(Default::default());
    lib.set_subscriptions(Default::default());
    lib.set_quotas(Default::default());
    ui.invoke_reset_demo();
    ui.set_page(1);
    *slot.lock().unwrap() = None;
}

fn acquire_window(
    app: &str,
    args: &[String],
    window: slint::Weak<Preview>,
    tx: mpsc::SyncSender<Startup>,
) -> Result<Option<instance::Primary>> {
    let first = Startup::parse(args);
    if first != Startup::default() {
        tx.try_send(first).map_err(|_| INSTANCE)?;
    }
    instance::acquire(app, args, move |args| {
        let options = Startup::parse(&args);
        let full = options != Startup::default() && tx.try_send(options).is_err();
        let _ = window.upgrade_in_event_loop(move |ui| {
            if !ui.get_quitting() {
                crate::tray::show(&ui);
                if full {
                    ui.set_connection_note("Слишком много запросов. Повторите запуск.".into());
                } else {
                    ui.invoke_process_launch();
                }
            }
        });
    })
    .map_err(|_| INSTANCE)
}

fn dispatch(ui: &Preview, slot: &Slot, action: &str, index: i32, initial: &[String]) -> Result<()> {
    let lib = ui.global::<Library>();
    if action == "release" && ui.get_quitting() {
        *slot.lock().unwrap() = None;
        return Ok(());
    }
    if action == "stop" && lib.get_network() {
        cancel(slot);
        lib.set_notice("Остановка загрузки…".into());
        return Ok(());
    }
    if action == "close" && lib.get_live() {
        ui.invoke_shutdown();
        return Ok(());
    }
    if lib.get_busy() || ui.get_loading() || ui.get_quitting() {
        return Ok(());
    }
    if action == "close" {
        close(ui, slot);
        return Ok(());
    }
    let weak = ui.as_weak();
    let target = slot.clone();
    if action == "open" && !lib.get_active() {
        busy(ui, true, false);
        let args = initial.to_vec();
        let window = weak.clone();
        let (tx, launches) = mpsc::sync_channel(32);
        std::thread::Builder::new()
            .name("library-open".into())
            .spawn(move || {
                let result = (|| -> Result<Option<Session>> {
                    let Some(guard) = acquire_window(APP, &args, window, tx)? else {
                        return Ok(None);
                    };
                    let store = Arc::new(Store::current_user()?);
                    let catalog = Catalog::load(&store)?;
                    Ok(Some(Session {
                        _guard: guard,
                        fetch: HttpClient::download,
                        store,
                        catalog,
                        next_check: Instant::now(),
                        cancelled: Arc::default(),
                        probe_cancel: None,
                    }))
                })();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    busy(&ui, false, false);
                    let lib = ui.global::<Library>();
                    match result {
                        Ok(None) => {
                            let _ = slint::quit_event_loop();
                        }
                        Ok(Some(session)) => {
                            crate::tray::show(&ui);
                            ui.set_connected(false);
                            session.catalog.show(&ui);
                            lib.set_active(true);
                            lib.set_live(true);
                            ui.set_page(0);
                            crate::journal::open_archive(&ui, &session.store);
                            crate::preferences::bind(
                                &ui,
                                session.store.clone(),
                                &session.catalog.data.settings.value,
                                true,
                            );
                            crate::updates::bind(&ui, session.store.clone());
                            crate::journal::start();
                            crate::desktop::start(&ui, session.store.clone(), launches);
                            lib.set_notice(
                                if session.catalog.backup {
                                    "Использована резервная копия."
                                } else {
                                    ""
                                }
                                .into(),
                            );
                            if session.catalog.backup {
                                storage_alert(true);
                            }
                            *target.lock().unwrap() = Some(session);
                        }
                        Err(e) => {
                            crate::tray::show(&ui);
                            if matches!(e, Error::Read | Error::Unavailable) {
                                storage_alert(false);
                            }
                            lib.set_notice(e.to_string().into());
                        }
                    }
                });
            })
            .map_err(|_| Error::Unavailable)?;
        return Ok(());
    }
    if ui.get_working() {
        return Ok(());
    }
    if ui.get_connected()
        && matches!(
            action,
            "select" | "mode" | "save-profile" | "delete-profile"
        )
    {
        return Err(Error::Invalid("Сначала отключите VPN."));
    }
    let mut state = slot.lock().unwrap();
    let Some(session) = state.as_mut() else {
        return Ok(());
    };
    let Some(job) = prepare(ui, session, action, index)? else {
        return Ok(());
    };
    let network = matches!(job, Job::Refresh(..));
    let saving_sub = matches!(job, Job::SaveSub(..));
    let source = if network || saving_sub || matches!(job, Job::DeleteSub(..)) {
        "app/subscriptions"
    } else {
        "app/storage"
    };
    let fetch = session.fetch;
    let destination = match action {
        "select" | "mode" => 0,
        "save-profile" | "delete-profile" => 1,
        "save-sub" | "delete-sub" => 6,
        _ => ui.get_page(),
    };
    let store = session.store.clone();
    let stop = Arc::new(AtomicBool::new(false));
    session.cancelled = stop.clone();
    busy(ui, true, network);
    std::thread::Builder::new()
        .name("library-operation".into())
        .spawn(move || {
            let result = job.run(&store, stop.clone(), fetch);
            match &result {
                Ok(text) => crate::journal::event(source, 2, text),
                Err(e) => crate::journal::event(source, 3, &e.to_string()),
            }
            let updated = Catalog::load(&store);
            let _ = weak.upgrade_in_event_loop(move |ui| {
                busy(&ui, false, false);
                let lib = ui.global::<Library>();
                let mut catalog = match updated {
                    Ok(data) => data,
                    Err(_) => {
                        ui.set_page(1);
                        lib.set_notice("Не удалось перечитать файлы. Проверьте данные.".into());
                        return;
                    }
                };
                let mut slot = target.lock().unwrap();
                let Some(session) = slot.as_mut() else { return };
                let refresh = if saving_sub && result.is_ok() {
                    catalog.subs.iter().position(|row| {
                        !session.catalog.subs.iter().any(|old| {
                            old.id.eq_ignore_ascii_case(&row.id) && old.same_address(row)
                        })
                    })
                } else {
                    None
                };
                catalog.inherit_probes(&mut session.catalog);
                session.catalog = catalog;
                session.catalog.show(&ui);
                ui.invoke_update_tray();
                drop(slot);
                match result {
                    Ok(text) => {
                        lib.invoke_clear_fields();
                        if !network {
                            ui.set_page(destination);
                        }
                        lib.set_notice(text.into());
                        if let Some(i) = refresh {
                            lib.invoke_dispatch("refresh".into(), i as i32);
                        }
                    }
                    Err(e) => lib.set_notice(if stop.load(Ordering::Acquire) {
                        "Обновление остановлено.".into()
                    } else {
                        e.to_string().into()
                    }),
                }
            });
        })
        .map_err(|_| Error::Unavailable)?;
    Ok(())
}

pub fn bind(ui: &Preview, initial: Vec<String>) {
    attach(ui, Slot::default(), initial);
}

fn attach(ui: &Preview, slot: Slot, initial: Vec<String>) {
    let weak = ui.as_weak();
    let on_exit = slot.clone();
    let window = weak.clone();
    ui.window().on_close_requested(move || {
        if let Some(ui) = window.upgrade() {
            let lib = ui.global::<Library>();
            if lib.get_live() {
                if lib.get_active() {
                    if ui.get_to_tray() && ui.get_tray_ready() {
                        ui.set_in_tray(true);
                        return CloseRequestResponse::HideWindow;
                    }
                    ui.invoke_shutdown();
                } else if !lib.get_busy() {
                    let _ = slint::quit_event_loop();
                }
                return CloseRequestResponse::KeepWindowShown;
            }
            if lib.get_network() {
                cancel(&on_exit);
            } else if lib.get_busy() {
                return CloseRequestResponse::KeepWindowShown;
            }
            let _ = slint::quit_event_loop();
        }
        CloseRequestResponse::HideWindow
    });
    let weak_probe = ui.as_weak();
    let slot_probe = slot.clone();
    ui.global::<Library>().on_probe(move |id| {
        if let Some(ui) = weak_probe.upgrade() {
            probes::start(&ui, &slot_probe, Some(id.as_str()));
        }
    });
    let weak_all = ui.as_weak();
    let slot_all = slot.clone();
    ui.global::<Library>().on_probe_all(move || {
        if let Some(ui) = weak_all.upgrade() {
            probes::start(&ui, &slot_all, None);
        }
    });
    let weak_stop = ui.as_weak();
    let slot_stop = slot.clone();
    ui.global::<Library>().on_stop_probes(move || {
        if let Some(ui) = weak_stop.upgrade() {
            probes::stop(&ui, &slot_stop);
        }
    });
    ui.global::<Library>()
        .on_dispatch(move |action: SharedString, index| {
            if let Some(ui) = weak.upgrade() {
                if let Err(e) = dispatch(&ui, &slot, action.as_str(), index, &initial) {
                    if action == "open" {
                        crate::tray::show(&ui);
                    }
                    busy(&ui, false, false);
                    ui.global::<Library>().set_notice(e.to_string().into());
                }
            }
        });
}
