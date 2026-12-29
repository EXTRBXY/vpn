use nothing_vpn_storage::*;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "NothingVpn.Rust.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn store(&self) -> Store {
        Store::new(&self.0)
    }
    fn read(&self) -> Snapshot {
        Snapshot::read(&self.0).unwrap()
    }
    fn bytes(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap()
    }
    fn write(&self, name: &str, data: impl AsRef<[u8]>) {
        fs::write(self.0.join(name), data).unwrap();
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn profile(id: &str, source: Option<&str>, name: &str) -> Profile {
    Profile {
        id: id.into(),
        subscription_id: source.map(str::to_owned),
        name: name.into(),
        ..Default::default()
    }
}

#[test]
fn first_run_is_read_only_and_adds_builtins_in_memory() {
    let dir = Temp::new();
    let data = dir.read();
    assert_eq!(data.settings.source, Source::Missing);
    assert_eq!(data.profiles.source, Source::Missing);
    assert_eq!(data.selected_index(), None);
    let s = data.settings.value;
    assert_eq!(s.mode, Mode::Proxy);
    assert_eq!(s.sing_box_log_level, LogLevel::Warn);
    assert_eq!(s.tun_stack.value(), "");
    assert_eq!(s.user_rule_sets.len(), 3);
    assert!(s.user_rule_sets.iter().all(|r| !r.enabled));
    assert_eq!(s.user_rule_sets[1].action, RuleAction::Block);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn explicit_builtin_migration_runs_only_once() {
    let dir = Temp::new();
    let store = dir.store();
    assert!(store.save_missing_builtins().unwrap());
    let original = dir.bytes("state.json");
    assert!(!store.save_missing_builtins().unwrap());
    assert_eq!(dir.bytes("state.json"), original);
    assert!(!dir.0.join("state.json.bak").exists());
}

#[test]
fn preview_never_repairs_files_or_migrates_plaintext() {
    let dir = Temp::new();
    let legacy = "\u{feff}[{\"id\":\"aa\",\"name\":\"Озеро\"}]";
    dir.write("profiles.json", legacy);
    dir.write(
        "state.json.bak",
        r#"{"mode":" TUN ","activeProfileId":"AA"}"#,
    );
    let data = dir.read();
    assert!(data.profiles.legacy && data.settings.legacy);
    assert_eq!(data.settings.source, Source::Backup);
    assert_eq!(data.settings.value.mode, Mode::Tun);
    assert_eq!(data.selected_index(), Some(0));
    assert!(!dir.0.join("state.json").exists());
    assert_eq!(dir.bytes("profiles.json"), legacy.as_bytes());
    let store = dir.store();
    assert!(store.load_profiles().unwrap().legacy);
    assert_eq!(store.load_settings().unwrap().source, Source::Backup);
    assert!(!dir.0.join("profiles.json.bak").exists());
    for name in ["profiles.json", "state.json", "state.json.bak"] {
        assert!(dir.bytes(name).starts_with(b"NV1"));
    }
    assert!(dir.read().profiles.value.visible[0].name == "Озеро");
}

#[test]
fn backup_survives_corrupt_primary_and_is_used_without_mutation_in_preview() {
    let dir = Temp::new();
    let store = dir.store();
    store.update_settings(|s| s.mode = Mode::Tun).unwrap();
    let original = dir.bytes("state.json");
    store.update_settings(|s| s.mode = Mode::TunApps).unwrap();
    assert_eq!(dir.bytes("state.json.bak"), original);
    let mut broken = dir.bytes("state.json");
    let end = broken.len() - 1;
    broken[end] ^= 1;
    dir.write("state.json", &broken);
    assert_eq!(dir.read().settings.source, Source::Backup);
    assert_eq!(dir.bytes("state.json"), broken);
    let restored = store.load_settings().unwrap();
    assert_eq!(restored.value.mode, Mode::Tun);
    assert_eq!(dir.read().settings.source, Source::Primary);
    assert_eq!(dir.bytes("state.json.bak"), original);
}

#[test]
fn unreadable_data_is_not_overwritten_even_when_only_backup_exists() {
    let dir = Temp::new();
    for file in ["profiles.json.bak", "state.json.bak"] {
        dir.write(file, b"NV1bad");
    }
    let store = dir.store();
    assert!(store.upsert(profile("a", None, "a"), true).is_err());
    assert!(
        store
            .update_settings(|_| panic!("Не должно вызываться"))
            .is_err()
    );
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    dir.write("profiles.json", b"[[]]");
    dir.write("state.json", b"null");
    assert!(store.delete("a", None).is_err());
    assert!(store.update_settings(|s| s.debug_logs = true).is_err());
    for (name, expected) in [
        ("profiles.json", "[[]]"),
        ("state.json", "null"),
        ("profiles.json.bak", "NV1bad"),
        ("state.json.bak", "NV1bad"),
    ] {
        assert_eq!(dir.bytes(name), expected.as_bytes());
    }
}

#[test]
fn tolerant_enums_ranges_and_runtime_flags_match_dotnet() {
    let dir = Temp::new();
    dir.write("state.json",r#"{"mode":" TUN_APPS ","dnsMode":[],"dnsDetour":"Proxy","tunStack":{},"closeBehavior":false,
       "singBoxLogLevel":null,"tunMtu":9000,"tunAddressCidr":"172.19.0.1/30","proxyWasEnabledByUs":true,
       "previousProxySettings":{"proxyEnable":true,"proxyServer":"local"},"xhttpXmuxMaxConcurrency":"40-10",
       "xhttpXmuxMaxConnections":"3","builtinRuleSetsUpdateIntervalHours":999,"userRuleSets":[{"tag":"custom","action":"?"}],
       "tunAppProcessPaths":["C:\\Apps\\bin\\..\\one.exe","c:\\apps\\ONE.EXE","test.exe","C:\\apps\\two.txt"]}"#);
    dir.write("profiles.json",r#"[{"id":"a","engine":false,"xhttpMode":"?","xhttpExtra":{"xPaddingBytes":123,"xmux":{"maxConcurrency":2}}}]"#);
    let first = dir.read();
    assert_eq!(first.settings.value.sing_box_log_level, LogLevel::Info);
    let p = &first.profiles.value.visible[0];
    assert_eq!(p.engine, Engine::Auto);
    assert_eq!(p.xhttp_mode, XhttpMode::Auto);
    assert_eq!(
        p.xhttp_extra.as_ref().unwrap().x_padding_bytes.as_deref(),
        Some("123")
    );
    let s = dir
        .store()
        .update_settings(|s| {
            s.previous_proxy_settings = None;
            s.proxy_was_enabled_by_us = false;
        })
        .unwrap();
    assert!(s.proxy_was_enabled_by_us && s.previous_proxy_settings.unwrap().proxy_enable);
    assert_eq!(s.user_rule_sets[3].tag, "custom");
    assert_eq!(s.user_rule_sets[3].action, RuleAction::Direct);
    assert_eq!(s.tun_app_process_paths, [r"C:\Apps\one.exe"]);
    assert_eq!(s.dns_mode, DnsMode::Doh);
    assert_eq!(s.dns_detour, Detour::Direct);
    assert_eq!(s.tun_stack, TunStack::Default);
    assert_eq!(s.tun_address_cidr, "auto");
    assert_eq!(s.tun_mtu, 1500);
    assert_eq!(s.builtin_rule_sets_update_interval_hours, 24);
    assert_eq!(s.xhttp_xmux_max_concurrency, "16-32");
    assert_eq!(s.xhttp_xmux_max_connections, "0");
    assert_eq!(s.close_behavior, CloseBehavior::Tray);
    assert_eq!(
        serde_json::from_str::<LogLevel>(r#""Warning""#).unwrap(),
        LogLevel::Warn
    );
}

#[test]
fn rejects_duplicate_invalid_and_numeric_domains_without_committing() {
    let dir = Temp::new();
    let store = dir.store();
    let domain = |name: &str| DomainException {
        domain: name.into(),
        ..Default::default()
    };
    let state = store
        .update_settings(|s| s.domain_exceptions.push(domain("Пример.РФ.")))
        .unwrap();
    assert_eq!(state.domain_exceptions[0].domain, "xn--e1afmkfd.xn--p1ai");
    let original = dir.bytes("state.json");
    for invalid in [
        "ПРИМЕР.рф",
        "127.0.0.1",
        "127.1",
        "0x7f.1",
        "*.example.org",
        "https://example.org",
        "example.org:443",
    ] {
        assert!(
            store
                .update_settings(|s| s.domain_exceptions.push(domain(invalid)))
                .is_err()
        );
        assert_eq!(dir.bytes("state.json"), original);
    }
}

#[test]
fn settings_updates_are_serialized_across_store_instances() {
    let dir = Temp::new();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                dir.store()
                    .update_settings(|s| s.local_mixed_port += 1)
                    .unwrap();
            });
        }
    });
    assert_eq!(dir.read().settings.value.local_mixed_port, 1088);
}

#[test]
fn temporary_read_lock_does_not_replace_primary_with_stale_backup() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = Temp::new();
    let store = dir.store();
    store.update_settings(|s| s.mode = Mode::Tun).unwrap();
    store.update_settings(|s| s.mode = Mode::TunApps).unwrap();
    let before = dir.bytes("state.json");
    let backup = dir.bytes("state.json.bak");
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(dir.0.join("state.json"))
        .unwrap();
    assert!(matches!(
        store.update_settings(|_| panic!("Файл заблокирован")),
        Err(Error::Unavailable)
    ));
    drop(held);
    assert_eq!(dir.bytes("state.json"), before);
    assert_eq!(dir.bytes("state.json.bak"), backup);
}

#[test]
fn replacing_a_locked_file_leaves_original_and_no_temp_files() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = Temp::new();
    let store = dir.store();
    store.update_settings(|s| s.mode = Mode::Tun).unwrap();
    let before = dir.bytes("state.json");
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(dir.0.join("state.json"))
        .unwrap();
    assert!(matches!(
        store.update_settings(|s| s.mode = Mode::Proxy),
        Err(Error::Write)
    ));
    drop(held);
    assert_eq!(dir.bytes("state.json"), before);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn manual_wins_then_first_subscription_and_engine_belongs_to_source() {
    let dir = Temp::new();
    let store = dir.store();
    store.upsert(profile("X", Some("b"), "B"), false).unwrap();
    let mut a = profile("x", Some("A"), "A");
    a.engine = Engine::Xray;
    store.upsert(a, false).unwrap();
    let list = store.upsert(profile("x", None, "manual"), true).unwrap();
    assert_eq!(list.visible[0].engine, Engine::Auto);
    assert_eq!(list.sources("X"), [None, Some("A"), Some("b")]);
    let list = store.delete("X", None).unwrap();
    assert_eq!(list.visible[0].name, "A");
    let list = store.upsert(profile("X", Some("a"), "A2"), true).unwrap();
    assert_eq!(list.visible[0].engine, Engine::Xray);
    let list = store.delete_subscription("A", |_| Ok(())).unwrap();
    assert_eq!(list.visible[0].name, "B");
}

#[test]
fn subscription_confirmation_and_rollback_protect_other_versions() {
    let dir = Temp::new();
    let store = dir.store();
    let mut incoming: Vec<_> = ["1", "2", "3", "1"]
        .iter()
        .map(|id| profile(id, None, "old"))
        .collect();
    incoming[0].engine = Engine::SingBox;
    let first = store
        .sync_subscription("sub", incoming, false, |_| Ok(()))
        .unwrap()
        .unwrap();
    assert_eq!(first.added, 3);
    let before = dir.bytes("profiles.json");
    let next = || vec![profile("1", None, "new")];
    assert!(
        store
            .sync_subscription("sub", next(), false, |_| panic!())
            .unwrap()
            .is_none()
    );
    assert_eq!(dir.bytes("profiles.json"), before);
    assert!(matches!(
        store.sync_subscription("SUB", next(), true, |_| Err(Error::Write)),
        Err(Error::Write)
    ));
    assert_eq!(dir.bytes("profiles.json.bak"), before);
    let after = dir.read();
    assert_eq!(after.profiles.source, Source::Primary);
    assert_eq!(after.profiles.value.visible.len(), 3);
    let result = store
        .sync_subscription("sub", next(), true, |_| Ok(()))
        .unwrap()
        .unwrap();
    assert_eq!((result.updated, result.removed), (1, 2));
    assert_eq!(result.profiles.visible[0].engine, Engine::SingBox);
}

#[test]
fn missing_disconnected_profile_needs_explicit_selection() {
    let dir = Temp::new();
    dir.store()
        .upsert(profile("x", None, "test"), false)
        .unwrap();
    assert_eq!(dir.read().selected_index(), Some(0));
    dir.store()
        .update_settings(|s| s.disconnected_profile_id = Some("gone".into()))
        .unwrap();
    assert_eq!(dir.read().selected_index(), None);
    dir.store()
        .update_settings(|s| {
            s.profile_selection_required = true;
            s.active_profile_id = Some("x".into());
        })
        .unwrap();
    assert_eq!(dir.read().selected_index(), None);
}
