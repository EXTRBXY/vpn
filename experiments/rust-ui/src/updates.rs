use crate::{
    Preview, Updates,
    installer::{self, Prepared, Release, Result},
    journal::event,
};
use nothing_vpn_storage::{Store, Timestamp};
use slint::ComponentHandle;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

static INSTALL: Mutex<Option<Prepared>> = Mutex::new(None);
static EXIT_OK: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);

pub(super) fn stage(file: Prepared) {
    EXIT_OK.store(false, Ordering::Release);
    *INSTALL.lock().unwrap() = Some(file);
}

pub fn exit_result(ok: bool) {
    if !ok {
        INSTALL.lock().unwrap().take();
    }
    EXIT_OK.store(ok, Ordering::Release);
}
pub fn after_exit() {
    if !EXIT_OK.load(Ordering::Acquire) {
        return;
    }
    let Some(installer) = INSTALL.lock().unwrap().take() else {
        return;
    };
    if let Err(e) = installer.launch() {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let text: Vec<_> = e.encode_utf16().chain([0]).collect();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                windows_sys::core::w!("Connecting Bridge"),
                MB_ICONERROR,
            );
        }
    }
}

enum Response {
    NotDue,
    Checked(Option<Release>, bool),
    Loaded(Prepared),
    Dismissed,
}

fn run(
    store: &Store,
    cmd: &str,
    release: Option<Release>,
    weak: slint::Weak<Preview>,
) -> Result<Response> {
    let state = store
        .load_settings()
        .map_err(|_| "Не удалось прочитать настройки.")?
        .value;
    if cmd == "due" && !Timestamp::due(state.update_last_check_utc.as_ref(), 84600) {
        return Ok(Response::NotDue);
    }
    if cmd == "later" {
        let r = release.ok_or("Версия не выбрана.")?;
        store
            .update_settings(|s| s.update_dismissed_modal_for_tag = Some(r.tag))
            .map_err(|_| "Не удалось сохранить выбор.")?;
        return Ok(Response::Dismissed);
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Ошибка запуска проверки.")?;
    if cmd == "download" {
        let release = release.ok_or("Сначала проверьте обновления.")?;
        return rt.block_on(async {
            let download = installer::download(&release, &CANCEL, move |percent| {
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.global::<Updates>()
                        .set_note(format!("Загрузка  ·  {percent}%").into());
                });
            });
            let mut download = std::pin::pin!(download);
            loop {
                if CANCEL.load(Ordering::Acquire) {
                    return Err("Загрузка отменена.");
                }
                if let Ok(result) =
                    tokio::time::timeout(Duration::from_millis(200), download.as_mut()).await
                {
                    return result.map(Response::Loaded);
                }
            }
        });
    }
    let available = rt.block_on(async {
        let mut check = std::pin::pin!(installer::check(state.last_recorded_app_semver.as_deref()));
        loop {
            if CANCEL.load(Ordering::Acquire) {
                return Err("Проверка отменена.");
            }
            if let Ok(value) =
                tokio::time::timeout(Duration::from_millis(200), check.as_mut()).await
            {
                return value;
            }
        }
    })?;
    let offer = available
        .as_ref()
        .is_some_and(|r| state.update_dismissed_modal_for_tag.as_ref() != Some(&r.tag));
    store
        .update_settings(|s| s.update_last_check_utc = Some(Timestamp::now()))
        .map_err(|_| "Не удалось записать дату проверки.")?;
    Ok(Response::Checked(available, offer))
}

pub fn bind(ui: &Preview, store: Arc<Store>) {
    let weak = ui.as_weak();
    let release = Arc::new(Mutex::new(None::<Release>));
    let prepared = Arc::new(Mutex::new(None::<Prepared>));
    let updates = ui.global::<Updates>();
    updates.set_version(installer::version().into());
    updates.on_command(move |cmd| {
        let Some(ui) = weak.upgrade() else { return };
        let u = ui.global::<Updates>();
        if cmd == "cancel" {
            CANCEL.store(true, Ordering::Release);
            return;
        }
        if u.get_busy() || ui.get_quitting() {
            return;
        }
        if cmd == "install" {
            let Some(file) = prepared.lock().unwrap().take() else {
                return;
            };
            u.set_ready(false);
            if let Err(e) = file.validate() {
                u.set_note(e.into());
                return;
            }
            stage(file);
            ui.invoke_shutdown();
            return;
        }
        if cmd == "due" && u.get_ready() {
            return;
        }
        let task = cmd.to_string();
        let data = store.clone();
        let target = weak.clone();
        let pending = release.lock().unwrap().clone();
        let loading = cmd == "download";
        CANCEL.store(false, Ordering::Release);
        u.set_busy(true);
        u.set_downloading(loading);
        if cmd != "due" {
            u.set_note(
                if loading {
                    "Загрузка…"
                } else {
                    "Проверка…"
                }
                .into(),
            );
        }
        let prepared = prepared.clone();
        let release = release.clone();
        if std::thread::Builder::new()
            .name("release-check".into())
            .spawn(move || {
                let reply = run(&data, &task, pending, target.clone());
                let _ = target.upgrade_in_event_loop(move |ui| {
                    let u = ui.global::<Updates>();
                    u.set_busy(false);
                    u.set_downloading(false);
                    match reply {
                        Ok(Response::NotDue) => {}
                        Ok(Response::Dismissed) => {
                            u.set_offer(false);
                            u.set_note("Напоминание скрыто.".into());
                        }
                        Ok(Response::Checked(next, offer)) => {
                            prepared.lock().unwrap().take();
                            u.set_ready(false);
                            u.set_available(next.is_some());
                            u.set_offer(offer);
                            if let Some(r) = &next {
                                u.set_tag(r.tag.as_str().into());
                                u.set_notes(r.notes.as_str().into());
                                u.set_note("Доступна новая версия.".into());
                                event("app/update", 2, "Доступно обновление.");
                            } else {
                                u.set_note("Установлена актуальная версия.".into());
                                event("app/update", 2, "Проверка обновлений завершена.");
                            }
                            *release.lock().unwrap() = next;
                        }
                        Ok(Response::Loaded(file)) => {
                            *prepared.lock().unwrap() = Some(file);
                            u.set_ready(true);
                            u.set_note("Установщик готов.".into());
                            event("app/update", 2, "Установщик загружен.");
                        }
                        Err(e) => {
                            u.set_note(e.into());
                            event("app/update", 3, e);
                        }
                    }
                    ui.invoke_update_tray();
                });
            })
            .is_err()
        {
            u.set_busy(false);
            u.set_downloading(false);
            u.set_note("Не удалось начать проверку.".into());
        }
    });
    updates.invoke_command("due".into());
}
