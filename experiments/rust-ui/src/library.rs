use crate::{Entry, Library, Preview, Quota};
use crate::{instance, startup::Startup};
use nothing_vpn_storage::{
    CloseBehavior, DnsMode, Engine, Error, Feed, HttpClient, Mode, Profile, Result, Snapshot,
    Source, Store, Subscription, SubscriptionClient,
};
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

struct Catalog {
    data: Snapshot,
    subs: Vec<Subscription>,
    backup: bool,
}
impl Catalog {
    fn load(store: &Store) -> Result<Self> {
        let data = store.snapshot()?;
        let subs = store.subscriptions()?;
        let backup =
            [data.settings.source, data.profiles.source, subs.source].contains(&Source::Backup);
        Ok(Self {
            data,
            subs: subs.value,
            backup,
        })
    }
    fn profiles(&self) -> &[Profile] {
        &self.data.profiles.value.visible
    }
    fn sources(&self, profile: &Profile) -> String {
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
    fn show(&self, ui: &Preview) {
        let lib = ui.global::<Library>();
        let entries = self
            .profiles()
            .iter()
            .map(|p| Entry {
                title: display(&p.name).into(),
                detail: format!(
                    "{}  ·  {}",
                    p.transport.to_ascii_uppercase(),
                    self.sources(p)
                )
                .into(),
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
            s.doh_server.as_str().into()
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

struct Session {
    _guard: instance::Primary,
    fetch: Fetch,
    store: Arc<Store>,
    catalog: Catalog,
    next_check: Instant,
    cancelled: Arc<AtomicBool>,
}

type Slot = Arc<Mutex<Option<Session>>>;
fn cancel(slot: &Slot) {
    if let Some(session) = slot.lock().unwrap().as_ref() {
        session.cancelled.store(true, Ordering::Release);
        session.store.cancel_refreshes();
    }
}

type Fetch = fn(&Subscription, &AtomicBool) -> Result<Feed>;
struct Download(Arc<AtomicBool>, Fetch);
impl SubscriptionClient for Download {
    fn fetch(&self, sub: &Subscription) -> Result<Feed> {
        if self.0.load(Ordering::Acquire) {
            return Err(Error::Superseded);
        }
        let result = (self.1)(sub, &self.0);
        if self.0.load(Ordering::Acquire) {
            return Err(Error::Superseded);
        }
        result
    }
}

enum Job {
    Mode(Mode),
    Select(String),
    Import(Option<Profile>, String, String, Option<Engine>),
    Delete(Profile),
    SaveSub(Option<Subscription>, String, String, bool, bool),
    DeleteSub(Subscription),
    Refresh(Vec<String>, bool),
}
impl Job {
    fn run(self, store: &Store, stop: Arc<AtomicBool>, fetch: Fetch) -> Result<String> {
        match self {
            Self::Mode(mode) => {
                store.update_settings(|s| s.mode = mode)?;
                Ok("Режим сохранён.".into())
            }
            Self::Select(id) => {
                store.select_profile(&id)?;
                Ok("Профиль выбран.".into())
            }
            Self::Import(Some(old), link, name, engine) => {
                store.edit_profile(&old, &link, &name, engine.unwrap_or(old.engine))?;
                Ok("Профиль сохранён.".into())
            }
            Self::Import(None, link, name, engine) => {
                let count = store.import_links(&link, &name, engine)?;
                Ok(format!("Импортировано профилей — {count}."))
            }
            Self::Delete(p) => {
                store.remove_profile(&p)?;
                Ok("Профиль удалён.".into())
            }
            Self::SaveSub(old, name, url, enabled, proxy) => {
                store.save_subscription(old.as_ref(), &name, &url, enabled, proxy)?;
                Ok("Подписка сохранена.".into())
            }
            Self::DeleteSub(s) => {
                store.remove_subscription(&s)?;
                Ok("Подписка удалена.".into())
            }
            Self::Refresh(ids, due) => {
                let count = ids.len();
                let mut failed = 0;
                let client = Download(stop.clone(), fetch);
                for id in ids {
                    if stop.load(Ordering::Acquire) {
                        return Err(Error::Superseded);
                    }
                    let result = if due {
                        store.refresh_due(&id, &client)
                    } else {
                        store.refresh(&id, &client)
                    };
                    if count == 1 {
                        let r = result?;
                        return Ok(format!(
                            "Добавлено {}, обновлено {}, удалено {}.",
                            r.added, r.updated, r.removed
                        ));
                    }
                    if matches!(result, Err(Error::Rollback)) {
                        return Err(Error::Rollback);
                    }
                    if result.is_err() {
                        failed += 1;
                    }
                }
                Ok(format!(
                    "Обновлено подписок — {} из {count}.",
                    count - failed
                ))
            }
        }
    }
}

// Для графика используются только сведения, полученные от сервера подписки.
// Не подменяем неизвестное значение нулём и не выдаём расход за текущую скорость.
fn quota_summary(row: &Subscription) -> Quota {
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
fn subscription_details(row: &Subscription) -> String {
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
                            *target.lock().unwrap() = Some(session);
                        }
                        Err(e) => {
                            crate::tray::show(&ui);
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
                let catalog = match updated {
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

// Настоящие команды окна и фоновая запись, изолированные от установленного клиента.
pub fn smoke(ui: &Preview, test_tray: bool) -> Result<()> {
    use slint::Model;
    let id = std::process::id();
    let root = std::env::temp_dir().join(format!("NothingVpn.Library.{id}"));
    std::fs::create_dir(&root).map_err(|_| Error::Write)?;
    let store = Arc::new(Store::new(&root));
    let app = format!("NothingVpn.Library.{id}");
    let (tx, launches) = mpsc::sync_channel(32);
    let mut launches = Some(launches);
    let session = Session {
        fetch: |_, _| {
            Feed::read(
                200,
                &Default::default(),
                &b"vless://11111111-1111-1111-1111-111111111111@feed.example:443#Auto"[..],
            )
        },
        _guard: acquire_window(
            &app,
            &["--start".into(), "--mode=proxy".into()],
            ui.as_weak(),
            tx,
        )?
        .ok_or(INSTANCE)?,
        store: store.clone(),
        catalog: Catalog::load(&store)?,
        next_check: Instant::now() + INTERVAL,
        cancelled: Arc::default(),
    };
    session.catalog.show(ui);
    crate::journal::open_archive(ui, &store);
    let journal = ui.global::<crate::Journal>();
    assert!(!journal.get_archiving());
    journal.invoke_command("archive".into());
    assert!(journal.get_archiving());
    crate::journal::event("app", 2, "Проверка архива token=test-secret");
    journal.invoke_command("clear".into());
    crate::preferences::bind(
        ui,
        store.clone(),
        &session.catalog.data.settings.value,
        false,
    );
    attach(ui, Arc::new(Mutex::new(Some(session))), Vec::new());
    let lib = ui.global::<Library>();
    lib.set_active(true);
    ui.set_tray_ready(false);
    if test_tray {
        crate::tray::attach(ui).map_err(|_| Error::Invalid("Ошибка создания значка."))?;
        assert!(ui.get_tray_ready());
    }
    ui.set_page(1);
    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    let simulated = store.clone();
    let mut step = 0;
    let start = Instant::now();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(25),
        move || {
            let ui = weak.upgrade().unwrap();
            let lib = ui.global::<Library>();
            assert!(start.elapsed() < Duration::from_secs(30));
            if lib.get_busy() || ui.get_working() {
                return;
            }
            let send = |command: &str, idx| lib.invoke_dispatch(command.into(), idx);
            match step {
                0 => {
                    send("profile", -1);
                    assert_eq!(ui.get_page(), 7);
                    lib.set_link(
                        "vless://11111111-1111-1111-1111-111111111111@node.example:443#First"
                            .into(),
                    );
                    send("save-profile", -1);
                }
                1 => {
                    assert_eq!(lib.get_profiles().row_count(), 1);
                    send("profile", 0);
                    assert_eq!(lib.get_name().as_str(), "First");
                    lib.set_name("Второй".into());
                    lib.set_engine(2);
                    send("save-profile", 0);
                }
                2 => {
                    assert_eq!(
                        lib.get_profiles().row_data(0).unwrap().title.as_str(),
                        "Второй"
                    );
                    send("select", 0);
                }
                3 => {
                    assert_eq!((ui.get_page(), ui.get_selected()), (0, 0));
                    crate::desktop::smoke(&ui, simulated.clone(), launches.take().unwrap());
                    assert!(ui.get_working());
                    ui.invoke_toggle();
                }
                4 => {
                    assert!(ui.get_connected());
                    assert!(
                        simulated
                            .load_settings()
                            .unwrap()
                            .value
                            .proxy_was_enabled_by_us
                    );
                    ui.hide().unwrap();
                    assert!(!ui.window().is_visible());
                    assert!(
                        instance::acquire(&app, &[], |_| panic!())
                            .unwrap()
                            .is_none()
                    );
                }
                5 => {
                    if !ui.window().is_visible() {
                        return;
                    }
                    assert!(ui.get_connected());
                    crate::tray::action(&ui, "power");
                }
                6 => {
                    assert!(!ui.get_connected());
                    assert!(
                        !simulated
                            .load_settings()
                            .unwrap()
                            .value
                            .proxy_was_enabled_by_us
                    );
                    ui.set_page(4);
                    ui.invoke_choose(1);
                }
                7 => {
                    assert_eq!(simulated.load_settings().unwrap().value.mode, Mode::Tun);
                    assert_eq!(ui.get_page(), 0);
                    send("subscription", -1);
                    assert_eq!(ui.get_page(), 8);
                    lib.set_enabled(false);
                    lib.set_link("https://example.invalid/test".into());
                    send("save-sub", -1);
                }
                8 => {
                    assert_eq!(lib.get_subscriptions().row_count(), 1);
                    assert_eq!(lib.get_profiles().row_count(), 2);
                    send("subscription", 0);
                    assert!(!lib.get_enabled());
                    lib.set_confirm(true);
                    send("delete-sub", 0);
                }
                9 => {
                    assert_eq!(lib.get_subscriptions().row_count(), 0);
                    send("profile", 0);
                    assert_eq!(lib.get_engine(), 2);
                    lib.set_confirm(true);
                    send("delete-profile", 0);
                }
                10 => {
                    assert_eq!(lib.get_profiles().row_count(), 0);
                    ui.set_page(2);
                    let options = ui.global::<crate::Options>();
                    options.set_mtu("2".into());
                    options.invoke_command("save".into(), 0);
                }
                11 => {
                    let options = ui.global::<crate::Options>();
                    assert!(!options.get_note().is_empty());
                    assert_eq!(simulated.load_settings().unwrap().value.tun_mtu, 1500);
                    options.set_section(5);
                    options.invoke_command("discover".into(), 0);
                    options.invoke_command("stop-search".into(), 0);
                    assert!(!options.get_discovering());
                    options.invoke_command("discover".into(), 0);
                }
                12 => {
                    let options = ui.global::<crate::Options>();
                    if options.get_searching() {
                        return;
                    }
                    options.set_filter("нет совпадений".into());
                }
                13 => {
                    let options = ui.global::<crate::Options>();
                    assert_eq!(options.get_results().row_count(), 0);
                    options.set_filter("БРАУЗЕР".into());
                }
                14 => {
                    let options = ui.global::<crate::Options>();
                    assert_eq!(options.get_results().row_count(), 1);
                    options.set_filter("browser.exe".into());
                }
                15 => {
                    let options = ui.global::<crate::Options>();
                    assert_eq!(options.get_results().row_count(), 1);
                    options.invoke_command("add-app".into(), 0);
                    assert_eq!(options.get_apps().row_count(), 1);
                    let row = options.get_apps().row_data(0).unwrap();
                    assert_eq!(row.title.as_str(), "Тестовый браузер");
                    assert_eq!(row.detail.as_str(), r"C:\Apps\Browser.exe");
                    assert!(
                        simulated
                            .load_settings()
                            .unwrap()
                            .value
                            .tun_app_process_paths
                            .is_empty()
                    );
                    options.set_mtu("1420".into());
                    options.invoke_command("preset".into(), 0);
                    options.set_domain("example.org".into());
                    options.invoke_command("domain-add".into(), 0);
                    // Повторный выбор того же пункта не переключает значение обратно.
                    for _ in 0..2 {
                        options.invoke_command("domain-scope-all".into(), 0);
                        assert!(options.get_domains().row_data(0).unwrap().alternate);
                        options.invoke_command("rule-action-block".into(), 0);
                        assert!(options.get_rules().row_data(0).unwrap().alternate);
                    }
                    for _ in 0..2 {
                        options.invoke_command("domain-scope-exact".into(), 0);
                        assert!(!options.get_domains().row_data(0).unwrap().alternate);
                        options.invoke_command("rule-action-direct".into(), 0);
                        assert!(!options.get_rules().row_data(0).unwrap().alternate);
                    }
                    options.invoke_command("save".into(), 0);
                }
                16 => {
                    let s = simulated.load_settings().unwrap().value;
                    assert_eq!(s.tun_app_process_paths, [r"C:\Apps\Browser.exe"]);
                    assert_eq!(s.tun_mtu, 1420);
                    assert_eq!(s.doh_server, "1.1.1.1");
                    assert_eq!(s.domain_exceptions.len(), 1);
                    assert!(!s.domain_exceptions[0].include_subdomains);
                    assert_eq!(
                        s.user_rule_sets[0].action,
                        nothing_vpn_storage::RuleAction::Direct
                    );
                    assert_eq!(s.mode, Mode::Tun);
                    let o = ui.global::<crate::Options>();
                    o.set_mtu("1234".into());
                    o.invoke_command("cancel".into(), 0);
                }
                _ => {
                    assert_eq!(ui.global::<crate::Options>().get_mtu().as_str(), "1420");
                    crate::tray::action(&ui, "quit");
                }
            }
            step += 1;
        },
    );
    ui.show().map_err(|_| Error::Unavailable)?;
    slint::run_event_loop_until_quit().map_err(|_| Error::Unavailable)?;
    timer.stop();
    journal.invoke_command("archive".into());
    assert!(!journal.get_archiving());
    crate::journal::stop_archive();
    let archive = std::fs::read_to_string(store.logs_directory().join("developer.log")).unwrap();
    assert!(archive.contains("Проверка архива") && !archive.contains("test-secret"));
    assert!(
        !store
            .logs_directory()
            .join("persistent-logging.enabled")
            .exists()
    );
    assert!(store.snapshot()?.profiles.value.visible.is_empty());
    assert!(store.subscriptions()?.value.is_empty());
    std::fs::remove_dir_all(&root).map_err(|_| Error::Write)
}

pub fn sample(ui: &Preview) {
    ui.set_tray_ready(true);
    ui.set_to_tray(true);
    ui.set_session_name("Хельсинки".into());
    let lib = ui.global::<Library>();
    lib.set_active(true);
    let entry = |title: &str, detail: &str| Entry {
        title: title.into(),
        detail: detail.into(),
    };
    lib.set_profiles(
        [
            entry("Хельсинки", "TCP  ·  Вручную"),
            entry("Франкфурт", "XHTTP  ·  Европа"),
            entry("Амстердам", "WS  ·  Европа"),
        ]
        .as_slice()
        .into(),
    );
    lib.set_subscriptions(
        [
            entry("Европа", "Обновлено  ·  каждые 12 ч"),
            entry("Запасная", "Не загружено  ·  вручную"),
        ]
        .as_slice()
        .into(),
    );
    let mut quota = Subscription {
        name: "Европа".into(),
        upload: Some(740_000_000),
        download: Some(2_266_000_000),
        total: Some(53_687_091_200),
        ..Default::default()
    };
    let mut q = quota_summary(&quota);
    q.detail = "Демонстрационные данные".into();
    quota.name = "Запасная".into();
    quota.upload = None;
    quota.download = None;
    quota.total = None;
    let mut reserve = quota_summary(&quota);
    reserve.detail = "Демонстрационные данные".into();
    lib.set_quotas([q, reserve].as_slice().into());
    if ui.get_page() >= 7 {
        lib.set_index(0);
        lib.set_enabled(true);
        lib.set_name(
            if ui.get_page() == 7 {
                "Хельсинки"
            } else {
                "Европа"
            }
            .into(),
        );
        lib.set_link(format!("https://example.invalid/{}", "a".repeat(160)).into());
        lib.set_detail(
            if ui.get_page() == 7 {
                "Вручную"
            } else {
                "Расход 2,8 ГиБ  ·  Лимит 50 ГиБ"
            }
            .into(),
        );
    }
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
