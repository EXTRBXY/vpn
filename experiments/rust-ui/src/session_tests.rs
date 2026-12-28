use super::*;
use crate::simulation::{Service, Settings};
use nothing_vpn_storage::{Mode as SavedMode, RuleSet};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Temp(std::path::PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Client = Connection<Service, Settings>;

fn client(mode: Mode) -> (Temp, Client, String) {
    static INDEX: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "NothingVpn.session.{}.{}",
        std::process::id(),
        INDEX.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&path).unwrap();
    let store = Arc::new(Store::new(&path));
    store
        .import_links(
            "vless://11111111-1111-1111-1111-111111111111@vpn.example:443#First",
            "",
            None,
        )
        .unwrap();
    let id = store.snapshot().unwrap().profiles.value.visible[0]
        .id
        .clone();
    store
        .update_settings(|s| {
            s.local_mixed_port = 23080;
            s.mode = match mode {
                Mode::Proxy => SavedMode::Proxy,
                Mode::Tun => SavedMode::Tun,
                Mode::TunApps => SavedMode::TunApps,
            };
            s.tun_app_process_paths = vec![r"C:\Apps\sample.exe".into()];
        })
        .unwrap();
    let proxy = Settings {
        value: ProxySnapshot {
            proxy_enable: true,
            proxy_server: Some("corp.example:8080".into()),
            proxy_override: None,
        },
        forbid: mode != Mode::Proxy,
        ..Default::default()
    };
    (
        Temp(path),
        Connection::new(store, Service::new(id.clone(), mode), proxy),
        id,
    )
}

#[test]
fn adoption_does_not_claim_active_proxy_after_interrupted_start() {
    let (_temp, mut c, _) = client(Mode::Proxy);
    c.engine.current = c.engine.next.clone();
    c.sync().unwrap();
    assert!(c.running() && c.proxy_missing());
    c.disconnect().unwrap();
    assert_eq!(c.proxy.writes, 0);
    assert!(!c.proxy_missing());
}

#[test]
fn proxy_restore_after_restart_preserves_updated_settings() {
    let (_temp, mut c, id) = client(Mode::Proxy);
    let old = c.proxy.value.clone();
    c.connect(&id).unwrap();
    assert_eq!(
        c.proxy.value.proxy_server.as_deref(),
        Some("127.0.0.1:23080")
    );
    c.store
        .update_settings(|s| {
            s.debug_logs = true;
            s.previous_proxy_settings = None;
            s.proxy_was_enabled_by_us = false;
        })
        .unwrap();
    let mut restarted = Connection::new(c.store, c.engine, c.proxy);
    restarted.sync().unwrap();
    assert!(restarted.running());
    assert!(!restarted.proxy_missing());
    assert_eq!(restarted.proxy.writes, 1);
    assert!(
        restarted
            .store
            .load_settings()
            .unwrap()
            .value
            .previous_proxy_settings
            .as_ref()
            == Some(&old)
    );
    assert!(restarted.connect(&id).is_err());
    assert_eq!(restarted.engine.starts, 1);
    restarted.disconnect().unwrap();
    assert!(restarted.proxy.value == old);
    let state = restarted.store.load_settings().unwrap().value;
    assert!(!state.proxy_was_enabled_by_us && state.previous_proxy_settings.is_none());
    assert!(state.debug_logs && state.active_profile_id.is_none());
    assert_eq!(state.disconnected_profile_id, Some(id));
    restarted.sync().unwrap();
    assert_eq!(restarted.proxy.writes, 2);
}

#[test]
fn partial_enable_rolls_back_both_engine_and_proxy() {
    let (_temp, mut c, id) = client(Mode::Proxy);
    let old = c.proxy.value.clone();
    c.proxy.fail = true;
    assert!(c.connect(&id).is_err());
    assert!(!c.running() && c.proxy.value == old);
    assert_eq!(c.engine.stops, 1);
    assert!(
        !c.store
            .load_settings()
            .unwrap()
            .value
            .proxy_was_enabled_by_us
    );
}

#[test]
fn stopped_engine_retries_failed_recovery_without_losing_snapshot() {
    let (_temp, mut c, id) = client(Mode::Proxy);
    let old = c.proxy.value.clone();
    c.connect(&id).unwrap();
    c.proxy.fail = true;
    c.engine.current = EngineStatus::stopped();
    assert_eq!(c.sync(), Err(RECOVERY));
    assert!(
        c.store
            .load_settings()
            .unwrap()
            .value
            .previous_proxy_settings
            .as_ref()
            == Some(&old)
    );
    c.sync().unwrap();
    assert!(c.proxy.value == old);
    assert!(
        !c.store
            .load_settings()
            .unwrap()
            .value
            .proxy_was_enabled_by_us
    );
}

#[test]
fn lost_pipe_does_not_mean_service_stopped() {
    let (_temp, mut c, id) = client(Mode::Proxy);
    let old = c.proxy.value.clone();
    c.connect(&id).unwrap();
    c.engine.unavailable = true;
    assert!(c.disconnect().is_err());
    assert!(c.running());
    assert_eq!(c.proxy.writes, 1);
    c.engine.stopped = true;
    assert!(c.sync().is_err());
    assert!(!c.running() && c.proxy.value == old);
    c.disconnect().unwrap();
}

#[test]
fn stale_runtime_at_startup_and_newer_manual_proxy() {
    for manual in [true, false] {
        let (_temp, mut c, id) = client(Mode::Proxy);
        let mut expected = c.proxy.value.clone();
        c.connect(&id).unwrap();
        if manual {
            expected.proxy_server = Some("other.example:9000".into());
            c.proxy.value = expected.clone();
        }
        let mut fresh = Connection::new(c.store, Service::new(id, Mode::Proxy), c.proxy);
        fresh.sync().unwrap();
        assert!(fresh.proxy.value == expected);
        assert!(
            !fresh
                .store
                .load_settings()
                .unwrap()
                .value
                .proxy_was_enabled_by_us
        );
    }
}

#[test]
fn tun_modes_never_read_or_change_wininet() {
    for mode in [Mode::Tun, Mode::TunApps] {
        let (_temp, mut c, id) = client(mode);
        c.connect(&id).unwrap();
        assert!(c.running());
        c.disconnect().unwrap();
        assert_eq!(c.proxy.writes, 0);
    }
}

#[test]
fn missing_targets_or_invalid_rules_fail_before_connect() {
    let (temp, mut c, id) = client(Mode::TunApps);
    std::fs::create_dir(temp.0.join("rulesets")).unwrap();
    std::fs::write(temp.0.join("rulesets/empty.srs"), []).unwrap();
    c.store
        .update_settings(|s| s.tun_app_process_paths.clear())
        .unwrap();
    assert!(c.connect(&id).is_err());
    for name in [
        r"..\bad.srs",
        "empty.srs",
        "absent.srs",
        "data.srs:other.srs",
    ] {
        c.store
            .update_settings(|s| {
                s.mode = SavedMode::Tun;
                s.user_rule_sets = vec![RuleSet {
                    tag: "test".into(),
                    file_name: name.into(),
                    ..Default::default()
                }];
            })
            .unwrap();
        assert!(c.connect(&id).is_err());
    }
    assert_eq!(c.engine.starts, 0);
}

#[test]
fn refused_connect_and_disconnect_do_not_change_proxy() {
    let (_temp, mut c, id) = client(Mode::Proxy);
    c.engine.refused = true;
    assert!(c.connect(&id).is_err());
    assert_eq!(c.proxy.writes, 0);
    c.engine.refused = false;
    c.connect(&id).unwrap();
    c.engine.refused = true;
    assert!(c.disconnect().is_err());
    assert!(
        c.running()
            && c.store
                .load_settings()
                .unwrap()
                .value
                .proxy_was_enabled_by_us
    );
    assert_eq!(c.proxy.writes, 1);
}
