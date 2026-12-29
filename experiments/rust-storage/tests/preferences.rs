use nothing_vpn_storage::{
    AppState, Detour, DnsMode, DomainException, Mode, ProxySnapshot, RuleAction, Store, Timestamp,
};
use std::fs;

fn with_store(test: impl FnOnce(&Store, &std::path::Path)) {
    let path = std::env::temp_dir().join(format!("NothingVpn.Prefs.{}", uuid::Uuid::new_v4()));
    fs::create_dir(&path).unwrap();
    test(&Store::new(&path), &path);
    fs::remove_dir_all(path).unwrap();
}

#[test]
fn draft_preserves_runtime_selection_and_update_metadata() {
    with_store(|store, _| {
        let mut draft = store.load_settings().unwrap().value;
        let old = ProxySnapshot {
            proxy_enable: true,
            proxy_server: Some("proxy.example:1234".into()),
            ..Default::default()
        };
        store.begin_session("live", Some(old.clone())).unwrap();
        let now = Timestamp::now();
        store
            .update_settings(|s| {
                s.update_last_check_utc = Some(now.clone());
                s.update_dismissed_modal_for_tag = Some("v4.1.0".into());
                s.user_rule_sets[0].remote_etag = Some("fresh".into());
                s.user_rule_sets[0].last_downloaded_utc = Some(now.clone());
            })
            .unwrap();
        draft.dns_mode = DnsMode::System;
        draft.tun_mtu = 1300;
        draft.user_rule_sets[0].action = RuleAction::Block;
        let saved = store.save_preferences(draft, &[]).unwrap();
        assert_eq!(saved.active_profile_id.as_deref(), Some("live"));
        assert!(saved.proxy_was_enabled_by_us && saved.previous_proxy_settings == Some(old));
        assert!(saved.update_last_check_utc == Some(now));
        assert_eq!(
            saved.update_dismissed_modal_for_tag.as_deref(),
            Some("v4.1.0")
        );
        assert_eq!(
            saved.user_rule_sets[0].remote_etag.as_deref(),
            Some("fresh")
        );
        assert_eq!(saved.user_rule_sets[0].action, RuleAction::Block);
        assert_eq!(saved.tun_mtu, 1300);
        let mut bad = saved.clone();
        bad.local_mixed_port = 13000;
        assert!(store.save_preferences(bad, &[]).is_err());
        assert!(store.load_settings().unwrap().value == saved);
    })
}

#[test]
fn invalid_drafts_are_never_saved() {
    with_store(|store, path| {
        let base = AppState::default();
        for bad in [
            AppState {
                doh_sni: "".into(),
                ..base.clone()
            },
            AppState {
                tun_address_cidr: "10.1.1.2/0".into(),
                ..base.clone()
            },
            AppState {
                tun_mtu: 0,
                ..base.clone()
            },
            AppState {
                proxy_override: "bad\nvalue".into(),
                ..base.clone()
            },
            AppState {
                builtin_rule_sets_update_interval_hours: 721,
                ..base.clone()
            },
            AppState {
                xhttp_xmux_max_connections: "4".into(),
                ..base.clone()
            },
            AppState {
                xhttp_xmux_h_max_request_times: "15-4".into(),
                ..base.clone()
            },
            AppState {
                tun_app_process_paths: vec!["relative.exe".into()],
                ..base.clone()
            },
            AppState {
                domain_exceptions: vec![DomainException {
                    domain: "127.0.0.1".into(),
                    ..Default::default()
                }],
                ..base.clone()
            },
        ] {
            assert!(store.save_preferences(bad, &[]).is_err());
        }
        assert!(!path.join("state.json").exists());
    })
}

#[test]
fn rules_are_copied_and_only_unlinked_after_commit() {
    with_store(|store, dir| {
        let source = dir.join("sample.srs");
        fs::write(&source, b"SRS\x01test").unwrap();
        let rule = store.import_rule(&source).unwrap();
        let dest = dir.join("rulesets").join(&rule.file_name);
        let mut draft = store.load_settings().unwrap().value;
        draft.user_rule_sets.push(rule.clone());
        store.save_preferences(draft.clone(), &[]).unwrap();
        draft.user_rule_sets.pop();
        draft.tun_mtu = 1;
        let removed = [rule];
        assert!(store.save_preferences(draft.clone(), &removed).is_err());
        assert!(dest.is_file());
        draft.tun_mtu = 1500;
        store.save_preferences(draft, &removed).unwrap();
        assert!(!dest.exists() && source.is_file());
    })
}

#[test]
fn rules_schedule_and_effective_detour() {
    with_store(|store, _| {
        store.update_settings(|s| s.mode = Mode::TunApps).unwrap();
        let mut draft = store.load_settings().unwrap().value;
        draft.dns_detour = Detour::Proxy;
        let saved = store.save_preferences(draft, &[]).unwrap();
        assert_eq!(saved.dns_detour, Detour::Direct);
        assert_eq!(store.refresh_rules(false).unwrap(), 0);
        let recent = store
            .load_settings()
            .unwrap()
            .value
            .builtin_rule_sets_last_auto_update_utc;
        assert!(recent.is_some() && !Timestamp::due(recent.as_ref(), 84600));
        assert!(Timestamp::due(None, 84600));
        assert!(Timestamp::due(
            Some(&"2000-01-01T00:00:00Z".to_string().try_into().unwrap()),
            84600
        ));
    })
}
