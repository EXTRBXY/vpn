use crate::Preview;
use slint::ComponentHandle;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

pub fn show(ui: &Preview) {
    let _ = ui.show();
    ui.window().set_minimized(false);
}

// Миниатюра озера и солнца. Светлый контур остаётся видимым на тёмной панели.
fn icon(online: bool) -> Result<Icon, tray_icon::BadIcon> {
    let mut pixels = Vec::with_capacity(32 * 32 * 4);
    for y in 0i32..32 {
        for x in 0i32..32 {
            let d = (2 * x - 31).pow(2) + (2 * y - 31).pow(2);
            let color = if d > 980 {
                [0, 0, 0, 0]
            } else if d > 820 {
                [216, 231, 228, 255]
            } else if (x - 16).pow(2) + (y - 12).pow(2) < 39 {
                [255, 229, 173, 255]
            } else if y >= 18 && y < 21 || y == 24 && (10..22).contains(&x) {
                [211, 238, 232, 255]
            } else if online {
                [31, 132, 110, 255]
            } else {
                [68, 86, 110, 255]
            };
            pixels.extend(color);
        }
    }
    Icon::from_rgba(pixels, 32, 32)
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
    let open = MenuItem::with_id("open", "Открыть Nothing VPN", true, None);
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
        .with_icon(icon(false)?)
        .with_tooltip("Nothing VPN")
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
    let last = std::cell::Cell::new(false);
    ui.on_update_tray(move || {
        let Some(ui) = target.upgrade() else { return };
        let running = ui.get_connected();
        let online = running && !ui.get_uncertain() && !ui.get_proxy_missing();
        if last.replace(online) != online {
            if let Ok(image) = icon(online) {
                let _ = tray.set_icon(Some(image));
            }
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
        let _ = tray.set_tooltip(Some(format!("Nothing VPN · {status}{suffix}")));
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
