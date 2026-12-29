use super::catalog::quota_summary;
use super::*;
use crate::Entry;
use nothing_vpn_storage::{Feed, Subscription};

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
        probe_cancel: None,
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
    // Only the isolated loopback listener is contacted by the real UI probe.
    let probe_listener =
        std::net::TcpListener::bind("127.0.0.1:0").map_err(|_| Error::Unavailable)?;
    probe_listener
        .set_nonblocking(true)
        .map_err(|_| Error::Unavailable)?;
    let probe_port = probe_listener
        .local_addr()
        .map_err(|_| Error::Unavailable)?
        .port();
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
                        format!("vless://11111111-1111-1111-1111-111111111111@127.0.0.1:{probe_port}#First").into(),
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
                    let entry=lib.get_profiles().row_data(0).unwrap();
                    lib.invoke_probe(entry.id);
                    assert!(lib.get_probing());
                    assert_eq!(lib.get_profiles().row_data(0).unwrap().probe_state,1);
                }
                3 => {
                    if lib.get_probing(){return;}
                    let entry=lib.get_profiles().row_data(0).unwrap();
                    assert_eq!(entry.probe_state,2);
                    assert!(entry.probe_text.ends_with(" мс"));
                    assert!(probe_listener.accept().is_ok());
                    lib.invoke_probe_all();
                    assert!(lib.get_probing());
                }
                4 => {
                    if lib.get_probing(){return;}
                    assert_eq!(lib.get_profiles().row_data(0).unwrap().probe_state,2);
                    assert!(probe_listener.accept().is_ok());
                    // Cancelling a repeated measurement keeps the last confirmed value.
                    let previous=lib.get_profiles().row_data(0).unwrap().probe_text;
                    lib.invoke_probe_all();
                    assert!(lib.get_probing());
                    lib.invoke_stop_probes();
                    assert!(!lib.get_probing());
                    assert_eq!(lib.get_profiles().row_data(0).unwrap().probe_text,previous);
                    send("select",0);
                }
                5 => {
                    assert_eq!((ui.get_page(), ui.get_selected()), (0, 0));
                    assert_eq!(lib.get_profiles().row_data(0).unwrap().probe_state,2);
                    crate::desktop::smoke(&ui, simulated.clone(), launches.take().unwrap());
                    assert!(ui.get_working());
                    ui.invoke_toggle();
                }
                6 => {
                    assert!(ui.get_connected());
                    assert!(
                        simulated
                            .load_settings()
                            .unwrap()
                            .value
                            .proxy_was_enabled_by_us
                    );
                    ui.set_in_tray(true);
                    ui.hide().unwrap();
                    assert!(!ui.window().is_visible());
                    assert!(
                        instance::acquire(&app, &[], |_| panic!())
                            .unwrap()
                            .is_none()
                    );
                }
                7 => {
                    if !ui.window().is_visible() {
                        return;
                    }
                    assert!(ui.get_connected());
                    assert!(!ui.get_in_tray());
                    crate::tray::action(&ui, "power");
                }
                8 => {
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
                9 => {
                    assert_eq!(simulated.load_settings().unwrap().value.mode, Mode::Tun);
                    assert_eq!(ui.get_page(), 0);
                    send("subscription", -1);
                    assert_eq!(ui.get_page(), 8);
                    lib.set_enabled(false);
                    lib.set_link("https://example.invalid/test".into());
                    send("save-sub", -1);
                }
                10 => {
                    assert_eq!(lib.get_subscriptions().row_count(), 1);
                    assert_eq!(lib.get_profiles().row_count(), 2);
                    send("subscription", 0);
                    assert!(!lib.get_enabled());
                    lib.set_confirm(true);
                    send("delete-sub", 0);
                }
                11 => {
                    assert_eq!(lib.get_subscriptions().row_count(), 0);
                    send("profile", 0);
                    assert_eq!(lib.get_engine(), 2);
                    lib.set_confirm(true);
                    send("delete-profile", 0);
                }
                12 => {
                    assert_eq!(lib.get_profiles().row_count(), 0);
                    ui.set_page(2);
                    let options = ui.global::<crate::Options>();
                    assert!(!options.get_dirty());
                    let original = options.get_mtu();
                    options.set_mtu("2".into());
                    assert!(options.get_dirty());
                    options.set_mtu(original);
                    assert!(!options.get_dirty());
                    options.set_mtu("2".into());
                    options.invoke_command("save".into(), 0);
                }
                13 => {
                    let options = ui.global::<crate::Options>();
                    assert!(!options.get_note().is_empty());
                    assert_eq!(simulated.load_settings().unwrap().value.tun_mtu, 1500);
                    options.set_section(5);
                    options.invoke_command("discover".into(), 0);
                    options.invoke_command("stop-search".into(), 0);
                    assert!(!options.get_discovering());
                    options.invoke_command("discover".into(), 0);
                }
                14 => {
                    let options = ui.global::<crate::Options>();
                    if options.get_searching() {
                        return;
                    }
                    options.set_filter("нет совпадений".into());
                }
                15 => {
                    let options = ui.global::<crate::Options>();
                    assert_eq!(options.get_results().row_count(), 0);
                    options.set_filter("БРАУЗЕР".into());
                }
                16 => {
                    let options = ui.global::<crate::Options>();
                    assert_eq!(options.get_results().row_count(), 1);
                    options.set_filter("browser.exe".into());
                }
                17 => {
                    let options = ui.global::<crate::Options>();
                    assert_eq!(options.get_results().row_count(), 1);
                    options.set_mtu("1500".into());
                    assert!(!options.get_dirty());
                    options.invoke_command("add-app".into(), 0);
                    assert!(options.get_dirty());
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
                18 => {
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
                    assert!(!o.get_dirty());
                    o.set_mtu("1234".into());
                    o.invoke_command("cancel".into(), 0);
                }
                _ => {
                    assert_eq!(ui.global::<crate::Options>().get_mtu().as_str(), "1420");
                    assert!(!ui.global::<crate::Options>().get_dirty());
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
        ..Default::default()
    };
    lib.set_profiles(
        [
            Entry {
                id: "sample-1".into(),
                probe_state: 2,
                probe_text: "48 мс".into(),
                ..entry("Хельсинки", "TCP  ·  Вручную")
            },
            Entry {
                id: "sample-2".into(),
                probe_state: 3,
                probe_text: "Нет связи".into(),
                ..entry("Франкфурт", "XHTTP  ·  Европа")
            },
            Entry {
                id: "sample-3".into(),
                ..entry("Амстердам", "WS  ·  Европа")
            },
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
