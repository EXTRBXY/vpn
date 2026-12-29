#![windows_subsystem = "windows"]

use slint::ComponentHandle;
mod app_identity;
mod appearance;
mod archive;
mod connection;
mod desktop;
mod diagnostics;
mod discovery;
mod installer;
mod instance;
#[cfg(test)]
mod instance_tests;
mod journal;
mod library;
mod mark;
mod native;
mod preferences;
mod proxy;
mod service;
mod simulation;
mod startup;
mod storage;
mod telemetry;
mod tray;
mod updates;

slint::slint! {
    #[edition = "1.19"]
    export { Options, Journal, Updates, RuleRow, AppRow } from "panels.slint";
    export { Preview } from "preview.slint";
    export { Library, Entry, Quota } from "library.slint";
    export { Telemetry, TrafficBar } from "telemetry.slint";
    export { FieldCheck, ToggleCheck, StandardCheck, SelectionAudit, AlignmentAudit } from "ui-checks.slint";
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ui = Preview::new()?;
    storage::bind(&ui);
    journal::bind(&ui);
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let live = !args
        .iter()
        .any(|a| a == "--demo" || a == "--snapshot" || a == "--smoke-test");
    library::bind(
        &ui,
        if live {
            args.iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        } else {
            Vec::new()
        },
    );
    let weak = ui.as_weak();
    ui.on_check_service(move || {
        let Some(window) = weak.upgrade() else { return };
        if window.get_checking() {
            return;
        }
        window.set_checking(true);
        window.set_service_message("Проверяем подключение…".into());
        let target = weak.clone();
        let worker = std::thread::Builder::new()
            .name("connection-check".into())
            .spawn(move || {
                let result = diagnostics::check();
                // Если пользователь закрыл окно, доставлять результат уже некому.
                let _ = target.upgrade_in_event_loop(move |window| {
                    window.set_service_message(result.into());
                    window.set_checking(false);
                });
            });
        if worker.is_err() {
            window.set_service_message("Не удалось начать проверку.".into());
            window.set_checking(false);
        }
    });
    ui.set_dark(args.iter().any(|arg| arg == "--dark") || (live && appearance::load()));
    appearance::bind(&ui, live);
    if args.iter().any(|arg| arg == "--connected") {
        ui.set_connected(true);
    }
    if args.iter().any(|arg| arg == "--empty") {
        ui.set_empty(true);
        ui.set_connected(false);
    }
    if let Some(i) = args.iter().position(|arg| arg == "--page") {
        let page = match args.get(i + 1).and_then(|arg| arg.to_str()) {
            Some("home") => 0,
            Some("profiles") => 1,
            Some("settings") => 2,
            Some("diagnostics") => 3,
            Some("mode") => 4,
            Some("manage") => 5,
            Some("subscriptions") => 6,
            Some("edit") => 7,
            Some("feed") => 8,
            _ => return Err("Неизвестный раздел".into()),
        };
        ui.set_page(page);
    }
    if let Some(i) = args.iter().position(|arg| arg == "--snapshot") {
        if args
            .iter()
            .any(|arg| arg == "--sample-segment-hover" || arg == "--sample-profile-hover")
        {
            let audit = SelectionAudit::new()?;
            audit.set_dark(args.iter().any(|arg| arg == "--dark"));
            let width = if args.iter().any(|arg| arg == "--small") {
                360.
            } else if args.iter().any(|arg| arg == "--medium") {
                393.
            } else {
                960.
            };
            audit
                .window()
                .set_size(slint::LogicalSize::new(width, 220.));
            audit.window().take_snapshot()?;
            let (x, y) = if args.iter().any(|arg| arg == "--sample-profile-hover") {
                (
                    audit.get_row_x() + audit.get_row_w() * 0.22,
                    audit.get_row_y() + audit.get_row_h() / 2.,
                )
            } else {
                (
                    audit.get_segment_x() + audit.get_segment_w() / 2.,
                    audit.get_segment_y() + audit.get_segment_h() / 2.,
                )
            };
            audit
                .window()
                .dispatch_event(slint::platform::WindowEvent::PointerMoved {
                    position: slint::LogicalPosition::new(x, y),
                });
            let frame = audit.window().take_snapshot()?;
            let path = args.get(i + 1).ok_or("Укажите имя файла PNG")?;
            let mut encoder = png::Encoder::new(
                std::fs::File::create_new(path)?,
                frame.width(),
                frame.height(),
            );
            encoder.set_color(png::ColorType::Rgba);
            encoder.write_header()?.write_image_data(frame.as_bytes())?;
            return Ok(());
        }
        if args.iter().any(|arg| arg == "--sample-storage") {
            storage::sample(&ui);
        }
        if args.iter().any(|arg| arg == "--sample-library") {
            library::sample(&ui);
            sample_panels(&ui);
            if ui.get_connected() {
                telemetry::sample(&ui);
            }
            if let Some(i) = args.iter().position(|v| v == "--section") {
                let section = args
                    .get(i + 1)
                    .and_then(|v| v.to_str())
                    .and_then(|s| s.parse::<i32>().ok())
                    .filter(|v| (0..=9).contains(v))
                    .ok_or("Нет такого раздела")?;
                ui.global::<Options>().set_section(section);
            }
            if args.iter().any(|arg| arg == "--sample-app-search") {
                let options = ui.global::<Options>();
                options.set_discovering(true);
                options.set_results(options.get_apps());
            }
            if args.iter().any(|arg| arg == "--sample-confirm") {
                ui.global::<Library>().set_confirm(true);
            }
            if args.iter().any(|arg| arg == "--sample-empty-library") {
                let lib = ui.global::<Library>();
                lib.set_profiles(Default::default());
                lib.set_subscriptions(Default::default());
                lib.set_quotas(Default::default());
                ui.set_empty(true);
            }
            if args.iter().any(|arg| arg == "--sample-available-update") {
                let updates = ui.global::<Updates>();
                updates.set_available(true);
                updates.set_offer(true);
                updates.set_tag("v0.9.0 (демо)".into());
                updates.set_note("Доступна новая версия (демо).".into());
                updates.set_notes(
                    "Исправления интерфейса и устойчивости.
Демонстрационные данные."
                        .into(),
                );
            }
        }
        let path = args.get(i + 1).ok_or("Укажите имя файла PNG")?;
        let size = if args.iter().any(|arg| arg == "--small") {
            slint::LogicalSize::new(360., 546.)
        } else if args.iter().any(|arg| arg == "--medium") {
            slint::LogicalSize::new(410., 586.)
        } else {
            slint::LogicalSize::new(960., 832.)
        };
        ui.window().set_size(size);
        let frame = ui.window().take_snapshot()?;
        let file = std::fs::File::create_new(path)?;
        let mut encoder = png::Encoder::new(file, frame.width(), frame.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.write_header()?.write_image_data(frame.as_bytes())?;
    } else if args.iter().any(|arg| arg == "--smoke-test") {
        verify_field_layout()?;
        verify_toggle_layout()?;
        verify_ui_standard()?;
        verify_interactive_geometry()?;
        ui.show()?;
        ui.window().take_snapshot()?;
        ui.set_connected(false);
        ui.set_empty(true);
        ui.invoke_toggle();
        assert!(!ui.get_connected());
        ui.set_empty(false);
        ui.set_page(1);
        ui.invoke_choose(2);
        assert_eq!((ui.get_page(), ui.get_selected()), (0, 2));
        ui.set_page(4);
        ui.invoke_choose(1);
        assert_eq!((ui.get_page(), ui.get_mode()), (0, 1));
        ui.invoke_toggle();
        assert!(ui.get_connected());
        ui.set_page(1);
        ui.invoke_choose(0);
        assert_eq!(ui.get_selected(), 2);
        ui.invoke_toggle();
        assert!(!ui.get_connected());
        for dark in [false, true] {
            ui.set_dark(dark);
            for page in 0..=4 {
                ui.set_page(page);
                ui.window().take_snapshot()?;
            }
        }
        storage::sample(&ui);
        assert!(ui.get_local_data());
        assert_eq!((ui.get_selected(), ui.get_mode()), (1, 2));
        for page in [2, 1, 0] {
            ui.set_page(page);
            ui.window().take_snapshot()?;
        }
        ui.set_page(1);
        ui.invoke_choose(99);
        assert_eq!(ui.get_selected(), 99);
        ui.invoke_reset_demo();
        assert!(!ui.get_local_data());
        assert_eq!((ui.get_selected(), ui.get_mode()), (0, 0));
        ui.set_page(5);
        ui.window().take_snapshot()?;
        for dark in [false, true] {
            ui.set_dark(dark);
            for page in [1, 6, 7, 8] {
                ui.set_page(page);
                library::sample(&ui);
                ui.window().take_snapshot()?;
                if page >= 7 {
                    ui.global::<Library>().set_confirm(true);
                    ui.window().take_snapshot()?;
                }
                ui.global::<Library>().invoke_clear_fields();
            }
        }
        sample_panels(&ui);
        for (width, height) in [(360., 546.), (960., 704.)] {
            ui.window().set_size(slint::LogicalSize::new(width, height));
            for dark in [false, true] {
                ui.set_dark(dark);
                for page in [0, 1, 6, 7, 8, 2, 3] {
                    ui.set_page(page);
                    if page == 2 {
                        for section in 0..=9 {
                            ui.global::<Options>().set_section(section);
                            ui.window().take_snapshot()?;
                        }
                    } else {
                        if page >= 7 {
                            library::sample(&ui);
                        }
                        ui.window().take_snapshot()?;
                    }
                }
            }
        }
        ui.global::<Library>().invoke_clear_fields();
        library::smoke(&ui, args.iter().any(|a| a == "--test-tray"))?;
    } else {
        if live {
            ui.invoke_reset_demo();
            ui.set_page(5);
            let lib = ui.global::<Library>();
            lib.set_live(true);
            lib.invoke_dispatch("open".into(), -1);
        } else {
            ui.show()?;
        }
        slint::run_event_loop_until_quit()?;
        let _ = ui.hide();
        ui.on_update_tray(|| {});
        journal::stop_archive();
        ui.global::<Library>().invoke_dispatch("release".into(), -1);
        drop(ui);
        updates::after_exit();
    }
    Ok(())
}
// Прогоняем реальный компонент ввода при минимальном размере окна, с маской и без.
fn verify_field_layout() -> Result<(), Box<dyn std::error::Error>> {
    use slint::platform::{PointerEventButton, WindowEvent};
    use std::{cell::RefCell, rc::Rc};

    let check = FieldCheck::new()?;
    let value = format!("https://example.invalid/{}?suffix=end", "a".repeat(1024));
    let clipboard = Rc::new(RefCell::new(String::new()));
    let fake = clipboard.clone();
    let weak = check.as_weak();
    check.global::<Library>().on_dispatch(move |action, _| {
        let check = weak.upgrade().unwrap();
        let lib = check.global::<Library>();
        if let Err(error) = library::clipboard_action(
            &lib,
            action.as_str(),
            || Ok(fake.borrow().clone()),
            |text| {
                *fake.borrow_mut() = text;
                Ok(())
            },
        ) {
            lib.set_notice(error.to_string().into());
        }
    });
    let click = |x, y| {
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        check
            .window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        check
            .window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    check.set_value(value.as_str().into());
    for width in [360., 410., 960.] {
        check
            .window()
            .set_size(slint::LogicalSize::new(width, 120.));
        for dark in [false, true] {
            check.set_dark(dark);
            for reveal in [false, true] {
                check.set_show(reveal);
                let frame = check.window().take_snapshot()?;
                assert!(frame.width() > 0 && frame.height() > 0);
                assert!(check.get_layout_valid(), "Long input overflowed its field");
                assert_eq!(check.get_value().as_str(), value);
                // Old clipboard contents must never replace a link when Copy is clicked.
                *clipboard.borrow_mut() = "unrelated clipboard contents".into();
                click(check.get_copy_x(), check.get_copy_y());
                assert_eq!(*clipboard.borrow(), value);
                assert_eq!(check.get_value().as_str(), value);
            }
        }
    }
    let replacement = format!("https://example.invalid/{}?tail=complete", "b".repeat(2048));
    *clipboard.borrow_mut() = replacement.clone();
    click(check.get_paste_x(), check.get_paste_y());
    assert_eq!(check.get_value().as_str(), replacement);
    *clipboard.borrow_mut() = "   ".into();
    click(check.get_paste_x(), check.get_paste_y());
    assert_eq!(check.get_value().as_str(), replacement);
    click(check.get_copy_x(), check.get_copy_y());
    assert_eq!(*clipboard.borrow(), replacement);
    assert_eq!(check.get_value().as_str(), replacement);

    Ok(())
}

fn verify_toggle_layout() -> Result<(), Box<dyn std::error::Error>> {
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    let check = ToggleCheck::new()?;
    check.window().set_size(slint::LogicalSize::new(360., 140.));
    check.set_dark(true);
    check.window().take_snapshot()?;
    let position = slint::LogicalPosition::new(check.get_first_x(), check.get_first_y());
    let button = PointerEventButton::Left;
    check
        .window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    check
        .window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    assert!(check.get_first_checked());
    assert!(
        !check.get_first_focused(),
        "Pointer activation should not display a keyboard focus ring"
    );
    let press = |key: Key| {
        check
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        check
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    };
    press(Key::Space);
    assert!(!check.get_first_checked());
    assert!(check.get_first_focused());
    press(Key::Tab);
    assert!(!check.get_first_focused());
    assert!(check.get_second_focused());
    press(Key::Space);
    assert!(check.get_second_checked());
    check.window().take_snapshot()?;
    Ok(())
}

fn verify_ui_standard() -> Result<(), Box<dyn std::error::Error>> {
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    let ui = StandardCheck::new()?;
    let click = |x, y| {
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    let press = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    };
    for scale_factor in [1., 1.25, 1.5, 2.] {
        ui.window()
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        for width in [360., 410., 960.] {
            ui.window().set_size(slint::LogicalSize::new(width, 400.));
            for dark in [false, true] {
                ui.set_dark(dark);
                ui.window().take_snapshot()?;
                assert!(
                    ui.get_valid(),
                    "Control geometry violated the shared standard"
                );
                assert_eq!(ui.get_segment_choice(), 1);
            }
        }
    }
    ui.window()
        .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1. });
    ui.window().set_size(slint::LogicalSize::new(360., 400.));
    ui.window().take_snapshot()?;
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(ui.get_select_x(), ui.get_select_y()),
        delta_x: 0.,
        delta_y: -96.,
    });
    assert_eq!(
        ui.get_select_choice(),
        1,
        "Scrolling a closed selector must not change its value"
    );
    click(ui.get_select_x(), ui.get_select_y());
    press(Key::DownArrow);
    press(Key::Escape);
    assert_eq!(ui.get_select_choice(), 1, "Escape must not change a value");
    assert_eq!(ui.get_select_commits(), 0);
    click(ui.get_select_x(), ui.get_select_y());
    press(Key::DownArrow);
    press(Key::Return);
    assert_eq!(ui.get_select_choice(), 2);
    assert_eq!(ui.get_select_commits(), 1);
    click(ui.get_select_x(), ui.get_select_y());
    press(Key::Return);
    assert_eq!(
        ui.get_select_commits(),
        1,
        "Reselecting same item is a no-op"
    );
    // Pointer movement within the popup is preview only; a click commits.
    click(ui.get_select_x(), ui.get_select_y());
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(ui.get_select_x(), ui.get_select_first_y()),
    });
    assert_eq!(ui.get_select_choice(), 2);
    click(ui.get_select_x(), ui.get_select_first_y());
    assert_eq!(ui.get_select_choice(), 0);
    assert_eq!(ui.get_select_commits(), 2);
    let scroll = |x, y| {
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(x, y),
            delta_x: 0.,
            delta_y: -96.,
        });
    };
    scroll(ui.get_form_x(), ui.get_form_center_y());
    assert!(
        ui.get_form_y() < 0.,
        "Form should scroll without overlaying its contents"
    );
    scroll(ui.get_list_x(), ui.get_list_center_y());
    assert!(ui.get_list_y() < 0., "Virtualized list should scroll");
    let was = ui.get_list_y();
    click(ui.get_scrollbar_x(), ui.get_scrollbar_bottom());
    assert!(
        ui.get_list_y() < was,
        "Scrollbar track click should move content"
    );
    ui.window().take_snapshot()?;
    Ok(())
}

// Compare actual RGBA pixels at multiple scales, including widths not divisible by three.
fn verify_interactive_geometry() -> Result<(), Box<dyn std::error::Error>> {
    use slint::platform::WindowEvent;
    let ui = SelectionAudit::new()?;
    let alignment = AlignmentAudit::new()?;
    let move_to = |x, y| {
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(x, y),
        })
    };
    for scale_factor in [1., 1.25, 1.5, 2.] {
        ui.window()
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        alignment
            .window()
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        for width in [360., 393., 410., 960.] {
            ui.window().set_size(slint::LogicalSize::new(width, 220.));
            for dark in [false, true] {
                ui.set_dark(dark);
                let active = if dark {
                    [0x20, 0x3c, 0x3a]
                } else {
                    [0xdb, 0xe4, 0xff]
                };
                let mut bands = Vec::new();
                for choice in 0..3 {
                    ui.set_choice(choice);
                    // Hover a different segment: it must not paint a second fill.
                    let other = (choice + 1) % 3;
                    move_to(
                        ui.get_segment_x() + ui.get_segment_w() * (other as f32 + 0.5) / 3.,
                        ui.get_segment_y() + ui.get_segment_h() / 2.,
                    );
                    let frame = ui.window().take_snapshot()?;
                    let sx = frame.width() as f32 / ui.get_logical_width();
                    let sy = frame.height() as f32 / ui.get_logical_height();
                    let y = ((ui.get_segment_y() + 8.) * sy).round() as usize;
                    let first = (ui.get_segment_x() * sx).round() as usize;
                    let last = ((ui.get_segment_x() + ui.get_segment_w()) * sx).round() as usize;
                    let pixels = frame.as_bytes();
                    let at = |x: usize, y: usize| {
                        let i = (y * frame.width() as usize + x) * 4;
                        pixels[i..i + 3] == active
                    };
                    let colored: Vec<_> = (first..last).filter(|x| at(*x, y)).collect();
                    assert!(
                        !colored.is_empty(),
                        "Selected segment has no active fill; width={width}, scale={scale_factor}"
                    );
                    let left = colored[0];
                    let right = *colored.last().unwrap() + 1;
                    assert_eq!(
                        colored.len(),
                        right - left,
                        "Hover paints a second segment or breaks a fill"
                    );
                    bands.push((left, right));
                    if choice == 2 {
                        let gaps = [
                            bands[0].0 - first,
                            bands[1].0 - bands[0].1,
                            bands[2].0 - bands[1].1,
                            last - bands[2].1,
                        ];
                        let min = *gaps.iter().min().unwrap();
                        let max = *gaps.iter().max().unwrap();
                        // Fractional DPI rasterizes the logical grid to the nearest pixel.
                        assert!(
                            max - min <= 2 && min > 0,
                            "Unequal visible segment gaps: {gaps:?}, width={width}, scale={scale_factor}"
                        );
                        let widths: Vec<_> = bands.iter().map(|(a, b)| b - a).collect();
                        assert!(
                            widths.iter().max().unwrap() - widths.iter().min().unwrap() <= 3,
                            "Unequal segment widths: {widths:?}"
                        );
                    }
                }
                // A selected row must remain uniformly selected when hovering its
                // title, latency action or pencil. There is only one background.
                for fraction in [0.2, 0.72, 0.94] {
                    move_to(
                        ui.get_row_x() + ui.get_row_w() * fraction,
                        ui.get_row_y() + ui.get_row_h() / 2.,
                    );
                    let frame = ui.window().take_snapshot()?;
                    let sx = frame.width() as f32 / ui.get_logical_width();
                    let sy = frame.height() as f32 / ui.get_logical_height();
                    let y = ((ui.get_row_y() + 4.) * sy).round() as usize;
                    let a = ((ui.get_row_x() + 4.) * sx).round() as usize;
                    let b = ((ui.get_row_x() + ui.get_row_w() - 4.) * sx).round() as usize;
                    let bytes = frame.as_bytes();
                    assert!(
                        (a..b).all(|x| {
                            let i = (y * frame.width() as usize + x) * 4;
                            bytes[i..i + 3] == active
                        }),
                        "Selected profile background is split under hover"
                    );
                }
                move_to(
                    ui.get_nav_x() + ui.get_nav_w() / 2.,
                    ui.get_nav_y() + ui.get_nav_h() / 2.,
                );
                let frame = ui.window().take_snapshot()?;
                let x = ((ui.get_nav_x() + 4.) * frame.width() as f32 / ui.get_logical_width())
                    .round() as usize;
                let y = ((ui.get_nav_y() + 4.) * frame.height() as f32 / ui.get_logical_height())
                    .round() as usize;
                let i = (y * frame.width() as usize + x) * 4;
                assert_eq!(
                    &frame.as_bytes()[i..i + 3],
                    &active,
                    "Selected navigation loses its state on hover"
                );
            }
        }
        for width in [516., 600., 960.] {
            alignment
                .window()
                .set_size(slint::LogicalSize::new(width, 180.));
            for dark in [false, true] {
                alignment.set_dark(dark);
                alignment.window().take_snapshot()?;
                assert!(
                    alignment.get_aligned(),
                    "Rule dropdown, toggle and delete are not on the same axis"
                );
            }
        }
    }
    Ok(())
}

fn sample_panels(ui: &Preview) {
    use nothing_vpn_storage::{AppState, DomainException, RuleAction, RuleSet};
    let mut state = AppState::default();
    state.domain_exceptions.push(DomainException {
        domain: "example.org".into(),
        ..Default::default()
    });
    state
        .tun_app_process_paths
        .push(r"C:\Apps\Browser.exe".into());
    for (i, title) in ["Geosite · категория RU", "Geosite · реклама", "GeoIP · RU"]
        .iter()
        .enumerate()
    {
        state.user_rule_sets.push(RuleSet {
            name: title.to_string(),
            builtin_id: Some(i.to_string()),
            enabled: i != 2,
            action: if i == 1 {
                RuleAction::Block
            } else {
                RuleAction::Direct
            },
            ..Default::default()
        });
    }
    preferences::load(ui, &state);
    preferences::sample_app_rows(ui);
    ui.global::<Journal>()
        .set_directory(r"C:\Users\Demo\AppData\Local\NothingVpn.Tray\logs".into());
    ui.global::<Updates>()
        .set_version(installer::version().into());
    journal::event("app", 2, "Клиент запущен.");
    journal::event("app/subscriptions", 2, "Обновлена одна подписка.");
    journal::event("app/connection", 2, "VPN подключён.");
    for i in 0..24 {
        journal::event(
            "sing-box",
            2,
            &format!(
                "Демонстрационная запись {i:02} · соединение через выбранный профиль. Проверка длинной строки в журнале."
            ),
        );
    }
    ui.set_service_message("Служба доступна. VPN подключён.".into());
    ui.global::<Journal>().invoke_command("refresh".into());
}
