use crate::{
    AppRow, Journal, Library, Options, Preview, RuleRow, app_identity, discovery,
    journal::event,
    native::{self, FileKind},
};
use nothing_vpn_storage::{
    AppState, CloseBehavior, Detour, DnsMode, DomainException, Error, LogLevel, Result, RuleAction,
    Store, TunStack,
};
use slint::{ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

const STACKS: [TunStack; 4] = [
    TunStack::Default,
    TunStack::System,
    TunStack::Mixed,
    TunStack::Gvisor,
];
const LEVELS: [LogLevel; 7] = [
    LogLevel::Trace,
    LogLevel::Debug,
    LogLevel::Info,
    LogLevel::Warn,
    LogLevel::Error,
    LogLevel::Fatal,
    LogLevel::Panic,
];

fn app_row(path: &str, identity: app_identity::Identity, resolved: bool) -> AppRow {
    let has_icon = identity.rgba.is_some();
    let icon = identity
        .rgba
        .map(|pixels| {
            Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                &pixels,
                app_identity::SIDE,
                app_identity::SIDE,
            ))
        })
        .unwrap_or_default();
    AppRow {
        title: identity.name.into(),
        detail: path.into(),
        icon,
        has_icon,
        resolved,
    }
}

fn fallback_row(path: &str, title: &str) -> AppRow {
    app_row(
        path,
        app_identity::Identity {
            name: if title.is_empty() {
                app_identity::fallback(path)
            } else {
                title.into()
            },
            rgba: None,
        },
        false,
    )
}

fn lists(o: &Options, s: &AppState) {
    // Не выбрасываем уже загруженные иконки при редактировании других настроек.
    let previous: HashMap<_, _> = o
        .get_apps()
        .iter()
        .chain(o.get_candidates().iter())
        .map(|row| (row.detail.to_string(), row))
        .collect();
    let apps = s
        .tun_app_process_paths
        .iter()
        .map(|path| {
            previous
                .get(path)
                .cloned()
                .unwrap_or_else(|| fallback_row(path, ""))
        })
        .collect::<Vec<_>>();
    o.set_apps(apps.as_slice().into());
    if o.get_section() == 5 {
        o.invoke_app_details();
    }
    let domains = s
        .domain_exceptions
        .iter()
        .map(|v| RuleRow {
            name: v.domain.as_str().into(),
            active: v.enabled,
            alternate: v.include_subdomains,
            builtin: false,
        })
        .collect::<Vec<_>>();
    o.set_domains(domains.as_slice().into());
    let rules = s
        .user_rule_sets
        .iter()
        .map(|v| RuleRow {
            name: v.name.as_str().into(),
            active: v.enabled,
            alternate: v.action == RuleAction::Block,
            builtin: v.builtin_id.is_some(),
        })
        .collect::<Vec<_>>();
    o.set_rules(rules.as_slice().into());
}

fn xmux(o: &Options, s: &AppState) {
    o.set_concurrency(s.xhttp_xmux_max_concurrency.as_str().into());
    o.set_connections(s.xhttp_xmux_max_connections.as_str().into());
    o.set_reuse(s.xhttp_xmux_c_max_reuse_times.as_str().into());
    o.set_requests(s.xhttp_xmux_h_max_request_times.as_str().into());
    o.set_seconds(s.xhttp_xmux_h_max_reusable_secs.as_str().into());
}

pub fn load(ui: &Preview, s: &AppState) {
    let o = ui.global::<Options>();
    o.set_to_tray(s.close_behavior == CloseBehavior::Tray);
    o.set_level(
        LEVELS
            .iter()
            .position(|v| v == &s.sing_box_log_level)
            .unwrap_or(3) as i32,
    );
    o.set_debug(s.debug_logs);
    o.set_doh(s.dns_mode == DnsMode::Doh);
    o.set_detour(s.dns_detour == Detour::Proxy);
    o.set_server(s.doh_server.as_str().into());
    o.set_path(s.doh_path.as_str().into());
    o.set_sni(s.doh_sni.as_str().into());
    o.set_port(s.local_mixed_port.to_string().into());
    o.set_bypass(s.proxy_override.as_str().into());
    o.set_interface_name(s.tun_interface_name.as_str().into());
    o.set_address(s.tun_address_cidr.as_str().into());
    o.set_mtu(s.tun_mtu.to_string().into());
    o.set_stack(STACKS.iter().position(|v| v == &s.tun_stack).unwrap_or(0) as i32);
    o.set_auto_route(s.tun_auto_route);
    o.set_strict_route(s.tun_strict_route);
    o.set_hours(s.builtin_rule_sets_update_interval_hours.to_string().into());
    o.set_automatic(s.builtin_rule_sets_auto_update);
    o.set_domain("".into());
    o.set_discovering(false);
    o.set_candidates(Default::default());
    o.set_results(Default::default());
    xmux(&o, s);
    lists(&o, s);
    o.invoke_remember();
}

fn collect(o: &Options, mut s: AppState) -> Result<AppState> {
    s.close_behavior = if o.get_to_tray() {
        CloseBehavior::Tray
    } else {
        CloseBehavior::Exit
    };
    s.debug_logs = o.get_debug();
    s.sing_box_log_level = *LEVELS
        .get(o.get_level() as usize)
        .ok_or(Error::Invalid("Выберите уровень журнала."))?;
    s.dns_mode = if o.get_doh() {
        DnsMode::Doh
    } else {
        DnsMode::System
    };
    s.dns_detour = if o.get_detour() {
        Detour::Proxy
    } else {
        Detour::Direct
    };
    s.doh_server = o.get_server().into();
    s.doh_sni = o.get_sni().into();
    s.doh_path = o.get_path().into();
    s.local_mixed_port = o
        .get_port()
        .trim()
        .parse()
        .map_err(|_| Error::Invalid("Проверьте порт прокси."))?;
    s.proxy_override = o.get_bypass().into();
    s.tun_interface_name = o.get_interface_name().into();
    s.tun_address_cidr = o.get_address().into();
    s.tun_mtu = o
        .get_mtu()
        .trim()
        .parse()
        .map_err(|_| Error::Invalid("MTU должен быть целым числом."))?;
    s.tun_stack = STACKS[o.get_stack() as usize];
    s.tun_auto_route = o.get_auto_route();
    s.tun_strict_route = o.get_strict_route();
    s.builtin_rule_sets_auto_update = o.get_automatic();
    if s.builtin_rule_sets_auto_update {
        s.builtin_rule_sets_update_interval_hours = o
            .get_hours()
            .trim()
            .parse()
            .map_err(|_| Error::Invalid("Укажите интервал обновления списков."))?;
    }
    s.xhttp_xmux_max_concurrency = o.get_concurrency().into();
    s.xhttp_xmux_max_connections = o.get_connections().into();
    s.xhttp_xmux_c_max_reuse_times = o.get_reuse().into();
    s.xhttp_xmux_h_max_request_times = o.get_requests().into();
    s.xhttp_xmux_h_max_reusable_secs = o.get_seconds().into();
    Ok(s)
}

fn add_app(s: &mut AppState, path: String) {
    let key = path.to_lowercase();
    if !s
        .tun_app_process_paths
        .iter()
        .any(|p| p.to_lowercase() == key)
    {
        s.tun_app_process_paths.push(path);
    }
}

fn edit(o: &Options, cmd: &str, i: usize, s: &mut AppState, store: &Store) -> Result<()> {
    match cmd {
        "reset" => xmux(o, &AppState::default()),
        "preset" => {
            let (ip, sni) = [
                ("1.1.1.1", "cloudflare-dns.com"),
                ("8.8.8.8", "dns.google"),
                ("9.9.9.9", "dns.quad9.net"),
                ("94.140.14.14", "dns.adguard.com"),
            ][i];
            o.set_server(ip.into());
            o.set_sni(sni.into());
            o.set_path("/dns-query".into());
        }
        "domain-add" => {
            let mut clone = s.clone();
            clone.domain_exceptions.push(DomainException {
                domain: o.get_domain().into(),
                include_subdomains: o.get_subdomains(),
                enabled: true,
            });
            clone.validate_preferences()?;
            s.domain_exceptions = clone.domain_exceptions;
            o.set_domain("".into());
        }
        "domain-toggle" | "domain-scope-all" | "domain-scope-exact" | "domain-remove" => {
            let v = s.domain_exceptions.get_mut(i).ok_or(Error::Superseded)?;
            match cmd {
                "domain-toggle" => v.enabled = !v.enabled,
                "domain-scope-all" => v.include_subdomains = true,
                "domain-scope-exact" => v.include_subdomains = false,
                _ => {
                    s.domain_exceptions.remove(i);
                }
            }
        }
        "rule-toggle" | "rule-action-block" | "rule-action-direct" | "rule-remove" => {
            let v = s.user_rule_sets.get_mut(i).ok_or(Error::Superseded)?;
            match cmd {
                "rule-toggle" => v.enabled = !v.enabled,
                "rule-action-block" => v.action = RuleAction::Block,
                "rule-action-direct" => v.action = RuleAction::Direct,
                _ if v.builtin_id.is_none() => {
                    s.user_rule_sets.remove(i);
                }
                _ => {
                    v.enabled = false;
                    v.remote_etag = None;
                    v.last_downloaded_utc = None;
                }
            }
        }
        "import" => {
            if let Some(path) = native::choose(FileKind::Rules) {
                s.user_rule_sets.push(store.import_rule(&path)?);
            }
        }
        "pick" => {
            if let Some(path) = native::choose(FileKind::Program) {
                add_app(s, path.to_string_lossy().into());
            }
        }
        "add-app" => {
            let app = o.get_results().row_data(i).ok_or(Error::Superseded)?;
            add_app(s, app.detail.into());
        }
        "remove-app" if i < s.tun_app_process_paths.len() => {
            s.tun_app_process_paths.remove(i);
        }
        _ => return Err(Error::Superseded),
    }
    lists(o, s);
    Ok(())
}

fn close_search(o: &Options, cancel: &AtomicBool) {
    cancel.store(true, Ordering::Relaxed);
    o.set_discovering(false);
    o.set_searching(false);
    o.set_candidates(Default::default());
    o.set_results(Default::default());
    o.set_filter("".into());
}

fn search(ui: &Preview, paths: Vec<String>, cancel: Arc<AtomicBool>, live: bool) {
    let o = ui.global::<Options>();
    o.set_discovering(true);
    o.set_searching(true);
    let target = ui.as_weak();
    let worker = std::thread::Builder::new()
        .name("tun-apps".into())
        .spawn(move || {
            let apps = if live {
                discovery::find(&paths, &cancel)
            } else {
                vec![discovery::Candidate {
                    name: "Тестовый браузер".into(),
                    path: r"C:\Apps\Browser.exe".into(),
                }]
            };
            // Ресурсы приложений читаются только после команды поиска, вне UI-потока.
            // Верхний предел расхода памяти для очень больших каталогов; сами пути не отбрасываем.
            let rows = apps
                .into_iter()
                .enumerate()
                .take_while(|_| !cancel.load(Ordering::Relaxed))
                .map(|(i, app)| {
                    let resolved = live && i < 512;
                    let visual = if resolved {
                        app_identity::describe(&app.path, &app.name)
                    } else {
                        app_identity::Identity {
                            name: app.name,
                            rgba: None,
                        }
                    };
                    (app.path, visual, resolved)
                })
                .collect::<Vec<_>>();
            let _ = target.upgrade_in_event_loop(move |ui| {
                if cancel.load(Ordering::Relaxed) || ui.get_quitting() {
                    return;
                }
                let o = ui.global::<Options>();
                let entries: Vec<_> = rows
                    .into_iter()
                    .map(|(path, visual, resolved)| app_row(&path, visual, resolved))
                    .collect();
                o.set_candidates(entries.as_slice().into());
                o.set_searching(false);
                o.invoke_filter_apps();
            });
        });
    if worker.is_err() {
        o.set_searching(false);
        o.set_note("Не удалось запустить поиск программ.".into());
    }
}

fn enrich_selected(ui: &Preview, cancel: Arc<AtomicBool>) {
    let o = ui.global::<Options>();
    let paths = o
        .get_apps()
        .iter()
        .filter(|row| !row.resolved)
        .map(|row| (row.detail.to_string(), row.title.to_string()))
        .collect::<Vec<_>>();
    if paths.is_empty() {
        return;
    }
    let weak = ui.as_weak();
    let _ = std::thread::Builder::new()
        .name("tun-app-details".into())
        .spawn(move || {
            let details: Vec<_> = paths
                .into_iter()
                .take_while(|_| !cancel.load(Ordering::Relaxed))
                .map(|(path, title)| {
                    let identity = app_identity::describe(&path, &title);
                    (path, identity)
                })
                .collect();
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if cancel.load(Ordering::Relaxed) || ui.get_quitting() {
                    return;
                }
                let o = ui.global::<Options>();
                let mut details: HashMap<_, _> = details.into_iter().collect();
                // При удалении/добавлении во время чтения используем только актуальные строки.
                let rows: Vec<_> = o
                    .get_apps()
                    .iter()
                    .map(|row| {
                        if !row.resolved
                            && let Some(identity) = details.remove(row.detail.as_str())
                        {
                            app_row(row.detail.as_str(), identity, true)
                        } else {
                            row
                        }
                    })
                    .collect();
                o.set_apps(rows.as_slice().into());
            });
        });
}

pub fn sample_app_rows(ui: &Preview) {
    let o = ui.global::<Options>();
    // Только для снимков: реальные ресурсы системного EXE, без чтения пользовательского списка.
    let mut rows = vec![fallback_row(r"C:\Apps\Browser\Browser.exe", "Браузер")];
    if let Ok(root) = std::env::var("SystemRoot") {
        for path in [
            format!(r"{root}\explorer.exe"),
            format!(r"{root}\System32\notepad.exe"),
        ] {
            let identity = app_identity::describe(&path, "");
            rows.push(app_row(&path, identity, true));
        }
    }
    rows.push(fallback_row(
        r"C:\Very long application directory\Tools\Network Assistant\NetworkAssistant.exe",
        "Network Assistant",
    ));
    o.set_apps(rows.as_slice().into());
}

pub fn bind(ui: &Preview, store: Arc<Store>, initial: &AppState, live: bool) {
    load(ui, initial);
    let details_cancel = std::cell::RefCell::new(Arc::new(AtomicBool::new(false)));
    let weak_details = ui.as_weak();
    ui.global::<Options>().on_app_details(move || {
        let Some(ui) = weak_details.upgrade() else {
            return;
        };
        if !live || ui.get_page() != 2 || ui.get_quitting() {
            return;
        }
        details_cancel.borrow().store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        details_cancel.replace(cancel.clone());
        enrich_selected(&ui, cancel);
    });
    let target = ui.as_weak();
    ui.global::<Options>().on_filter_apps(move || {
        let Some(ui) = target.upgrade() else { return };
        let o = ui.global::<Options>();
        let query = o.get_filter().trim().to_lowercase();
        let entries = o.get_candidates();
        if query.is_empty() {
            o.set_results(entries);
        } else {
            let rows: Vec<_> = entries
                .iter()
                .filter(|e| {
                    e.title.to_lowercase().contains(&query)
                        || e.detail.to_lowercase().contains(&query)
                })
                .collect();
            o.set_results(rows.as_slice().into());
        }
    });
    ui.global::<Journal>()
        .set_minimum(if initial.debug_logs { 1 } else { 2 });
    let weak = ui.as_weak();
    let draft = Arc::new(Mutex::new(initial.clone()));
    let saved = Arc::new(Mutex::new(initial.clone()));
    let removed = Arc::new(Mutex::new(Vec::new()));
    let scan = std::cell::RefCell::new(Arc::new(AtomicBool::new(false)));
    ui.global::<Options>().on_command(move |cmd, index| {
        let Some(ui) = weak.upgrade() else { return };
        let o = ui.global::<Options>();
        let lib = ui.global::<Library>();
        let cmd = cmd.as_str();
        if matches!(cmd, "stop" | "stop-search") {
            close_search(&o, &scan.borrow());
            if cmd == "stop" {
                store.cancel_rule_transfers();
            }
            return;
        }
        let rules = matches!(cmd, "due" | "refresh");
        let save = cmd == "save";
        if ui.get_quitting() || lib.get_busy() || (rules || save) && o.get_refreshing() {
            return;
        }
        if cmd != "due" {
            o.set_note("".into());
        }
        if cmd == "discover" {
            if o.get_discovering() {
                close_search(&o, &scan.borrow());
            } else {
                let cancel = Arc::new(AtomicBool::new(false));
                scan.replace(cancel.clone());
                let paths = draft.lock().unwrap().tun_app_process_paths.clone();
                search(&ui, paths, cancel, live);
            }
            return;
        }
        if matches!(cmd, "pick" | "cancel" | "save") && o.get_discovering() {
            close_search(&o, &scan.borrow());
        }
        if !(rules || save || cmd == "cancel") {
            let mut state = draft.lock().unwrap();
            if cmd == "rule-remove"
                && let Some(rule) = state.user_rule_sets.get(index as usize)
            {
                removed.lock().unwrap().push(rule.clone());
                o.set_note("Файл будет удалён при сохранении.".into());
            }
            if let Err(e) = edit(&o, cmd, index as usize, &mut state, &store) {
                o.set_note(e.to_string().into());
            } else if cmd == "add-app" {
                close_search(&o, &scan.borrow());
                o.set_note("Программа добавлена. Сохраните настройки.".into());
            }
            let baseline = saved.lock().unwrap();
            o.set_lists_changed(
                state.user_rule_sets != baseline.user_rule_sets
                    || state.tun_app_process_paths != baseline.tun_app_process_paths
                    || state.domain_exceptions != baseline.domain_exceptions,
            );
            return;
        }
        let mut data = None;
        if save {
            if ui.get_working() {
                return;
            }
            let mut snapshot = draft.lock().unwrap().clone();
            snapshot.mode = match ui.get_mode() {
                1 => nothing_vpn_storage::Mode::Tun,
                2 => nothing_vpn_storage::Mode::TunApps,
                _ => nothing_vpn_storage::Mode::Proxy,
            };
            match collect(&o, snapshot) {
                Ok(value) => data = Some(value),
                Err(e) => {
                    o.set_note(e.to_string().into());
                    return;
                }
            }
        }
        let manual = cmd == "refresh";
        if rules || save {
            store.begin_rule_transfers();
        }
        if rules {
            o.set_refreshing(true);
        } else {
            lib.set_busy(true);
            ui.invoke_update_tray();
            o.set_note("Обработка…".into());
        }
        let target = weak.clone();
        let draft = draft.clone();
        let saved = saved.clone();
        let removed = removed.clone();
        let deletions = removed.lock().unwrap().clone();
        let store = store.clone();
        if std::thread::Builder::new()
            .name("preferences".into())
            .spawn(move || {
                let result = if rules {
                    store.refresh_rules(manual).map(|_| None)
                } else if let Some(value) = data {
                    store.save_preferences(value, &deletions).map(Some)
                } else {
                    store.load_settings().map(|s| Some(s.value))
                };
                if save || manual || result.is_err() {
                    event(
                        if rules {
                            "app/rule-sets"
                        } else {
                            "app/storage"
                        },
                        if result.is_err() { 3 } else { 2 },
                        if result.is_err() {
                            "Ошибка обработки настроек."
                        } else if rules {
                            "Списки обновлены."
                        } else {
                            "Настройки сохранены."
                        },
                    );
                }
                let _ = target.upgrade_in_event_loop(move |ui| {
                    let o = ui.global::<Options>();
                    if rules {
                        o.set_refreshing(false);
                    } else {
                        ui.global::<Library>().set_busy(false);
                        ui.invoke_update_tray();
                    }
                    match result {
                        Ok(Some(s)) => {
                            removed.lock().unwrap().clear();
                            ui.set_to_tray(s.close_behavior == CloseBehavior::Tray);
                            ui.set_saved_dns(if s.dns_mode == DnsMode::System {
                                "Системный".into()
                            } else {
                                format!("DoH · {}", s.doh_server).into()
                            });
                            ui.set_saved_rules(
                                s.user_rule_sets.iter().filter(|r| r.enabled).count() as i32,
                            );
                            if save {
                                ui.global::<Journal>().set_minimum(if s.debug_logs {
                                    1
                                } else {
                                    2
                                });
                            }
                            load(&ui, &s);
                            *saved.lock().unwrap() = s.clone();
                            *draft.lock().unwrap() = s;
                            o.set_note(
                                if save && ui.get_connected() {
                                    "Сохранено. Переподключитесь для применения."
                                } else if save {
                                    "Настройки сохранены."
                                } else {
                                    "Изменения отменены."
                                }
                                .into(),
                            );
                        }
                        Ok(None) => {
                            if manual {
                                o.set_note("Встроенные списки обновлены.".into());
                            }
                        }
                        Err(e) => {
                            if !rules || manual {
                                o.set_note(e.to_string().into());
                            }
                        }
                    }
                });
            })
            .is_err()
        {
            o.set_refreshing(false);
            lib.set_busy(false);
            o.set_note("Ошибка запуска операции.".into());
        }
    });
    if live {
        ui.global::<Options>().invoke_command("due".into(), 0);
    }
}
