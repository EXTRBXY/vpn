use crate::{
    Preview,
    mark::{self, State},
};
use slint::ComponentHandle;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

pub fn show(ui: &Preview) {
    let _ = ui.show();
    ui.window().set_minimized(false);
    ui.set_in_tray(false);
    ui.invoke_refresh_traffic();
}

fn icon(state: State) -> Result<Icon, tray_icon::BadIcon> {
    Icon::from_rgba(mark::rgba(32, state), 32, 32)
}

pub fn action(ui: &Preview, id: &str) {
    match id {
        "open" => show(ui),
        "power" => ui.invoke_toggle(),
        "updates" if ui.get_page() < 7 && !ui.get_quitting() => {
            ui.global::<crate::Options>().set_section(9);
            ui.set_page(2);
            show(ui);
        }
        "quit" => ui.invoke_shutdown(),
        _ => {}
    }
}

pub fn attach(ui: &Preview) -> Result<(), Box<dyn std::error::Error>> {
    let open = MenuItem::with_id("open", "Открыть Connecting Bridge", true, None);
    let power = MenuItem::with_id("power", "Подключить", false, None);
    let exit = MenuItem::with_id("quit", "Выйти", true, None);
    let updates = MenuItem::with_id("updates", "Обновления", true, None);
    let menu = Menu::with_items(&[
        &open,
        &power,
        &updates,
        &PredefinedMenuItem::separator(),
        &exit,
    ])?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_icon(icon(State::Offline)?)
        .with_tooltip("Connecting Bridge")
        .build()?;
    let target = ui.as_weak();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        let _ = target.upgrade_in_event_loop(move |ui| action(&ui, event.id.0.as_str()));
    })));
    let target = ui.as_weak();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        ) {
            let _ = target.upgrade_in_event_loop(|ui| show(&ui));
        }
    }));
    let target = ui.as_weak();
    let last = std::cell::Cell::new(State::Offline);
    ui.on_update_tray(move || {
        let Some(ui) = target.upgrade() else { return };
        let running = ui.get_connected();
        let state = if ui.get_uncertain() || ui.get_proxy_missing() {
            State::Warning
        } else if running {
            State::Online
        } else {
            State::Offline
        };
        if state != last.get()
            && let Ok(image) = icon(state)
            && tray.set_icon(Some(image)).is_ok()
        {
            last.set(state);
        }
        let status = if ui.get_quitting() {
            "Завершение…"
        } else if ui.get_working() {
            "Подождите…"
        } else if ui.get_uncertain() {
            "Нет связи со службой"
        } else if ui.get_proxy_missing() {
            "Прокси не настроен"
        } else if running {
            "Подключён"
        } else {
            "Отключён"
        };
        let u = ui.global::<crate::Updates>();
        updates.set_text(if u.get_offer() {
            format!("Обновление {}", u.get_tag())
        } else {
            "Обновления".to_string()
        });
        let suffix = if u.get_offer() {
            " · Есть обновление"
        } else {
            ""
        };
        let _ = tray.set_tooltip(Some(format!("Connecting Bridge · {status}{suffix}")));
        power.set_text(if running {
            "Отключить"
        } else {
            "Подключить"
        });
        power.set_enabled(ui.get_can_toggle());
        exit.set_enabled(!ui.get_quitting());
    });
    ui.set_tray_ready(true);
    ui.invoke_update_tray();
    Ok(())
}
