use crate::{
    Library, Preview,
    connection::{Connection, Engine},
    proxy::{Proxy, WinInet},
    service::PipeEngine,
    startup::Startup,
    tray,
};
use nothing_vpn_protocol::Mode;
use nothing_vpn_storage::{Error, Store};
use slint::ComponentHandle;
use std::{
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

enum Action {
    Check,
    Launch(Startup),
    Connect(String),
    Disconnect,
    Quit,
}
pub fn smoke(ui: &Preview, store: Arc<Store>, launches: Receiver<Startup>) {
    let engine = crate::simulation::Service::new(ui.get_profile_id().into(), Mode::Proxy);
    let connection = Connection::new(
        store.clone(),
        engine,
        crate::simulation::Settings::default(),
    );
    assert!(bind(ui, store, connection, launches));
}

pub fn start(ui: &Preview, store: Arc<Store>, launches: Receiver<Startup>) {
    let Ok(engine) = PipeEngine::new() else {
        return failed(ui);
    };
    let vpn = Connection::new(store.clone(), engine, WinInet);
    if !bind(ui, store, vpn, launches) {
        return failed(ui);
    }
    let _ = tray::attach(ui);
}

fn failed(ui: &Preview) {
    ui.set_connection_note("Ошибка запуска. Перезапустите клиент.".into());
    ui.set_uncertain(true);
    ui.on_shutdown(|| {
        let _ = slint::quit_event_loop();
    });
}

fn send(ui: &Preview, tx: &Sender<Action>, action: Action) {
    if tx.send(action).is_err() {
        ui.set_quitting(false);
        ui.set_working(false);
        failed(ui);
        tray::show(ui);
        return;
    }
    ui.set_working(true);
    ui.set_connection_note("".into());
    ui.invoke_update_tray();
}

fn quit(ui: &Preview, tx: Sender<Action>) {
    let lib = ui.global::<Library>();
    let updates = ui.global::<crate::Updates>();
    if updates.get_busy() {
        updates.invoke_command("cancel".into());
    }
    ui.global::<crate::Options>()
        .invoke_command("stop".into(), 0);
    if lib.get_busy() || updates.get_busy() || ui.global::<crate::Options>().get_refreshing() {
        if lib.get_network() {
            lib.invoke_dispatch("stop".into(), -1);
        }
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(100), move || {
            if let Some(ui) = weak.upgrade() {
                quit(&ui, tx);
            }
        });
    } else {
        send(ui, &tx, Action::Quit);
    }
}

fn bind<E: Engine + Send + 'static, P: Proxy + Send + 'static>(
    ui: &Preview,
    store: Arc<Store>,
    vpn: Connection<E, P>,
    launches: Receiver<Startup>,
) -> bool {
    let (tx, rx) = mpsc::channel();
    let target = ui.as_weak();
    if std::thread::Builder::new()
        .name("vpn-session".into())
        .spawn(move || worker(target, store, vpn, rx))
        .is_err()
    {
        return false;
    }
    ui.set_connection_note("Проверяем состояние службы…".into());
    ui.set_uncertain(true);
    let weak = ui.as_weak();
    let launch = tx.clone();
    let retry = slint::Timer::default();
    ui.on_process_launch(move || {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_quitting() || ui.get_working() {
            return;
        }
        if ui.global::<Library>().get_busy() || ui.get_loading() {
            let weak = ui.as_weak();
            retry.start(
                slint::TimerMode::SingleShot,
                Duration::from_millis(100),
                move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.invoke_process_launch();
                    }
                },
            );
        } else if let Ok(options) = launches.try_recv() {
            if ui.get_page() < 7 {
                ui.set_page(0);
            }
            send(&ui, &launch, Action::Launch(options));
        }
    });
    ui.invoke_process_launch();
    let weak = ui.as_weak();
    let power = tx.clone();
    ui.on_power(move || {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        if !ui.get_can_toggle() {
            return;
        }
        let action = if ui.get_connected() {
            Action::Disconnect
        } else {
            Action::Connect(ui.get_profile_id().into())
        };
        send(&ui, &power, action);
    });
    let weak = ui.as_weak();
    ui.on_shutdown(move || {
        if let Some(ui) = weak.upgrade() {
            if ui.get_quitting() {
                return;
            }
            ui.set_quitting(true);
            ui.invoke_update_tray();
            quit(&ui, tx.clone());
        }
    });
    true
}

fn worker<E: Engine, P: Proxy>(
    target: slint::Weak<Preview>,
    store: Arc<Store>,
    mut vpn: Connection<E, P>,
    rx: Receiver<Action>,
) {
    let mut last = None;
    let mut last_traffic = None;
    let mut delay = Duration::ZERO;
    loop {
        let action = match rx.recv_timeout(delay) {
            Ok(action) => action,
            Err(mpsc::RecvTimeoutError::Timeout) => Action::Check,
            Err(_) => return,
        };
        let passive = matches!(action, Action::Check);
        let exiting = matches!(action, Action::Quit);
        let was_running = vpn.running();
        let result = match &action {
            Action::Check => vpn.sync(),
            Action::Launch(options) => vpn.launch(options),
            Action::Connect(id) => vpn.connect(id),
            Action::Disconnect | Action::Quit => vpn.disconnect(),
        };
        if exiting {
            crate::updates::exit_result(result.is_ok());
        }
        if exiting && result.is_ok() {
            let _ = slint::quit_event_loop();
            return;
        }
        let running = vpn.running();
        let selection = if matches!(action, Action::Launch(_)) {
            store.snapshot().ok()
        } else {
            None
        };
        delay = Duration::from_secs(if running || result.is_err() { 2 } else { 6 });
        let traffic = if vpn.available {
            vpn.status.as_ref().and_then(|s| s.traffic.clone())
        } else {
            None
        };
        if traffic != last_traffic {
            last_traffic = traffic.clone();
            if target
                .upgrade_in_event_loop(move |ui| crate::telemetry::apply(&ui, traffic))
                .is_err()
            {
                return;
            }
        }
        let key = (
            vpn.status.clone().map(|mut s| {
                s.traffic = None;
                s
            }),
            vpn.available,
            if passive || result == Err(crate::connection::RECOVERY) {
                result.err()
            } else {
                None
            },
        );
        if passive && last.as_ref() == Some(&key) {
            continue;
        }
        match result {
            Err(e) => crate::journal::event("app/connection", 3, &e.to_string()),
            Ok(()) => crate::journal::event(
                "app/connection",
                2,
                if running {
                    "VPN подключён."
                } else {
                    "VPN отключён."
                },
            ),
        }
        last = Some(key);
        // Имя читается один раз при смене сессии, в обычном цикле диск не нужен.
        let mut mode = 0;
        let mut name = String::new();
        if let Some(status) = vpn.status.as_ref().filter(|s| s.is_running) {
            mode = match status.mode {
                Mode::Proxy => 0,
                Mode::Tun => 1,
                Mode::TunApps => 2,
            };
            name = store
                .snapshot()
                .ok()
                .and_then(|s| {
                    s.profiles.value.visible.into_iter().find(|p| {
                        status
                            .profile_id
                            .as_ref()
                            .is_some_and(|id| p.id.eq_ignore_ascii_case(id))
                    })
                })
                .map(|p| p.name.replace(['\r', '\n', '\t'], " "))
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| "Профиль службы".into());
        }
        let uncertain = !vpn.available;
        let missing = !uncertain && vpn.proxy_missing();
        let note = match result {
            _ if missing => "Системный прокси не активен. Переподключитесь.".into(),
            Err(e) => e.to_string(),
            Ok(()) if passive && was_running && !running => "Служба завершила подключение.".into(),
            Ok(()) => String::new(),
        };
        let reveal = !passive && result.is_err()
            || matches!(
                result,
                Err(Error::Write | Error::Rollback | crate::connection::RECOVERY)
            );
        if target
            .upgrade_in_event_loop(move |ui| {
                if let Some(snapshot) = selection {
                    crate::library::show_selection(&ui, &snapshot);
                }
                ui.set_uncertain(uncertain);
                ui.set_proxy_missing(missing);
                ui.set_session_mode(mode);
                ui.set_session_name(name.into());
                ui.set_connected(running);
                if exiting {
                    ui.set_quitting(false);
                }
                if !passive && !ui.get_quitting() {
                    ui.set_working(false);
                }
                ui.set_connection_note(note.into());
                if reveal {
                    if ui.get_page() < 7 {
                        ui.set_page(0);
                    }
                    tray::show(&ui);
                }
                ui.invoke_update_tray();
                if !passive {
                    ui.invoke_process_launch();
                }
            })
            .is_err()
        {
            return;
        }
    }
}
