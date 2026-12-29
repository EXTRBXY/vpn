use base64::{Engine as _, prelude::*};
use nothing_vpn_storage::{
    Engine, Error, Feed, Profile, Result, Store, Subscription, SubscriptionClient,
};
use reqwest::header::HeaderMap;
use std::{fs, path::PathBuf, time::SystemTime};

const LINK: &str = "vless://11111111-1111-1111-1111-111111111111@node.example:443";
fn link(i: i32) -> String {
    format!("{LINK}?type=ws&path=%2F{i}#Node%20{i}")
}
fn batch(ids: &[i32]) -> String {
    ids.iter().map(|&i| link(i)).collect::<Vec<_>>().join("\n")
}
fn feed(s: &str) -> Result<Feed> {
    Feed::read(200, &HeaderMap::new(), s.as_bytes())
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("NothingVpn.Tests.{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn store(&self) -> Store {
        Store::new(&self.0)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn sub(store: &Store) -> Subscription {
    store
        .save_subscription(None, "Подписка", "https://example.test/Abc", true, false)
        .unwrap()
}
struct Reply<F>(F);
impl<F: Fn() -> Result<Feed>> SubscriptionClient for Reply<F> {
    fn fetch(&self, _: &Subscription) -> Result<Feed> {
        (self.0)()
    }
}
#[test]
fn links_roundtrip_unknown_query_and_literal_plus() {
    let text = format!(
        "{LINK}?TYPE=WS&fp=Chrome&serverName=Site.Example&alpn=h2%3Bhttp%2F1.1&x=a+b&ech=+/8=#%D0%A2%D0%B5%D1%81%D1%82"
    );
    let p = Profile::from_vless(&text).unwrap();
    assert_eq!(p.name, "Тест");
    assert_eq!(p.query("X"), Some("a+b"));
    assert_eq!(p.alpn, ["h2", "http/1.1"]);
    assert!(p == Profile::from_vless(&p.to_vless().unwrap()).unwrap());
}
#[test]
fn xhttp_preserves_order_and_rejects_conflicting_options() {
    let query = |extra: &str| {
        format!(
            "{LINK}?type=splithttp&flow=vision&mode=packet-up&extra={}",
            percent_encoding::utf8_percent_encode(extra, percent_encoding::NON_ALPHANUMERIC)
        )
    };
    let mut p=Profile::from_vless(&query(r#"{"mode":"packet-up","headers":{"Z":"last","A":"first"},"noSSEHeader":true,"xPaddingBytes":2}"#)).unwrap();
    assert!(p.flow.is_none());
    assert!(p.set_engine(Engine::SingBox).is_err());
    assert!(p == Profile::from_vless(&p.to_vless().unwrap()).unwrap());
    for bad in [
        r#"{"mode":"auto"}"#,
        r#"{"extra":{}}"#,
        r#"{"xmux":{"maxConcurrency":2,"maxConnections":1}}"#,
        r#"{"headers":{"HOST":"test"}}"#,
        r#"{"xPaddingBytes":"4-2"}"#,
        r#"{"xmux":{"unexpected":1}}"#,
    ] {
        assert!(Profile::from_vless(&query(bad)).is_err());
    }
}
#[test]
fn rejects_broken_links_without_leaking_details() {
    for bad in [
        "?type=unsupported",
        "?security=reality",
        "?security=none&ech=YWJj",
        "?encryption=secret",
        "?type=xhttp&mode=bad",
    ] {
        let err = Profile::from_vless(&format!("{LINK}{bad}"))
            .err()
            .unwrap()
            .to_string();
        assert!(!err.contains("secret") && !err.contains("node.example"));
    }
    for link in [
        "https://example.test",
        "vless://bad@host:443",
        "vless://example.test:0",
        "vless://",
    ] {
        assert!(Profile::from_vless(link).is_err());
    }
}
#[test]
fn import_is_atomic_edit_moves_selection_and_delete_reveals_other_source() {
    let tmp = Temp::new();
    let store = tmp.store();
    assert!(
        store
            .import_links(&format!("{}\nvless://bad", link(1)), "", None)
            .is_err()
    );
    assert!(store.snapshot().unwrap().profiles.value.visible.is_empty());
    assert_eq!(
        store
            .import_links(&batch(&[1, 1, 2]), "", Some(Engine::Xray))
            .unwrap(),
        2
    );
    store.import_links(&link(1), "Обновлён", None).unwrap();
    let p = store.snapshot().unwrap().profiles.value.visible.remove(0);
    assert_eq!(p.engine, Engine::Xray);
    assert!(store.edit_profile(&p, &link(2), "", Engine::Auto).is_err());
    store
        .edit_profile(&p, &link(3), "Третий", Engine::Auto)
        .unwrap();
    let data = store.snapshot().unwrap();
    assert_eq!(data.selected_index(), Some(1));
    assert_eq!(data.profiles.value.visible.len(), 2);
    assert!(store.remove_profile(&p).is_err());
    let row = sub(&store);
    store.refresh(&row.id, &Reply(|| feed(&link(3)))).unwrap();
    store
        .remove_profile(&data.profiles.value.visible[1])
        .unwrap();
    let after = store.snapshot().unwrap();
    assert_eq!(after.profiles.value.visible[1].name, "Node 3");
}
#[test]
fn https_duplicates_and_preserved_case() {
    let tmp = Temp::new();
    let store = tmp.store();
    let s = sub(&store);
    for url in [
        "http://example.test",
        "https://EXAMPLE.test:443/Abc#x",
        "file:///tmp",
    ] {
        assert!(
            store
                .save_subscription(None, "two", url, true, false)
                .is_err()
        );
    }
    store
        .save_subscription(None, "two", "https://example.test/abc", true, false)
        .unwrap();
    let changed = store
        .save_subscription(Some(&s), "disabled", &s.url, false, true)
        .unwrap();
    assert!(!changed.due(SystemTime::now()));
    assert!(changed.use_system_proxy);
    assert!(matches!(
        store.refresh_due(&changed.id, &Reply(|| panic!())),
        Err(Error::Superseded)
    ));
}
#[test]
fn payload_and_counters_are_strict() {
    let tmp = Temp::new();
    let store = tmp.store();
    let s = sub(&store);
    let client = Reply(|| {
        let mut headers = HeaderMap::new();
        headers.insert("Profile-Title", "base64:VGVzdA==".parse().unwrap());
        headers.insert(
            "Subscription-Userinfo",
            "upload=3; download=4; total=0; expire=0".parse().unwrap(),
        );
        headers.insert("Profile-Update-Interval", "721".parse().unwrap());
        let text = BASE64_STANDARD.encode(format!(";test\nss://sample\n{}", batch(&[1, 2, 2])));
        Feed::read(200, &headers, text.as_bytes())
    });
    let delta = store.refresh(&s.id, &client).unwrap();
    assert_eq!((delta.added, delta.duplicates, delta.skipped), (2, 1, 1));
    let row = store.subscriptions().unwrap().value.remove(0);
    assert_eq!(row.name, "Test");
    assert_eq!(row.total, Some(0));
    assert_eq!(row.expiration_known, Some(true));
    assert_eq!(row.update_interval_hours, 720);
    assert!(!row.due(SystemTime::now()));
    let reset = store
        .save_subscription(Some(&row), "new", "https://example.test/new", true, false)
        .unwrap();
    assert!(reset.last_sync_utc.is_none() && reset.total.is_none() && reset.due(SystemTime::now()));
}
#[test]
fn legacy_zero_counters_are_unknown() {
    let temp = Temp::new();
    fs::write(
        temp.0.join("subscriptions.json"),
        r#"[{"id":"a","total":0,"download":0,"upload":2}]"#,
    )
    .unwrap();
    let s = temp.store().subscriptions().unwrap().value.remove(0);
    assert_eq!((s.total, s.download, s.upload), (None, None, Some(2)));
}
#[test]
fn response_requires_complete_200_and_four_mib_limit() {
    let raw = link(1);
    let mut h = HeaderMap::new();
    for status in [206, 204, 302, 404] {
        assert!(Feed::read(status, &h, raw.as_bytes()).is_err());
    }
    for bad in [
        "vless://bad",
        "vles://broken",
        "junk",
        "vless",
        "vlessXY://bad",
    ] {
        assert!(feed(&format!("{raw}\n{bad}")).is_err());
    }
    assert!(Feed::read(200, &h, std::io::repeat(0)).is_err());
    assert!(Feed::read(200, &h, &b"\xff\x01"[..]).is_err());
    h.insert("content-length", "8388608".parse().unwrap());
    assert!(Feed::read(200, &h, raw.as_bytes()).is_err());
    h.insert("content-length", "1".parse().unwrap());
    assert!(Feed::read(200, &h, raw.as_bytes()).is_err());
    h.remove("content-length");
    h.insert("content-range", "bytes 0-3/8".parse().unwrap());
    assert!(Feed::read(200, &h, raw.as_bytes()).is_err());
}
#[test]
fn shrinking_feed_needs_independent_matching_download_and_clears_selection() {
    let tmp = Temp::new();
    let store = tmp.store();
    let row = sub(&store);
    store
        .refresh(&row.id, &Reply(|| feed(&batch(&[1, 2, 3]))))
        .unwrap();
    store
        .select_profile(&Profile::from_vless(&link(1)).unwrap().id)
        .unwrap();
    let counter = std::cell::Cell::new(0);
    assert!(
        store
            .refresh(
                &row.id,
                &Reply(|| {
                    counter.set(counter.get() + 1);
                    feed(&link(counter.get()))
                })
            )
            .is_err()
    );
    assert_eq!(counter.get(), 2);
    assert_eq!(store.snapshot().unwrap().profiles.value.visible.len(), 3);
    assert!(
        store
            .refresh(&row.id, &Reply(|| feed("vless://bad")))
            .is_err()
    );
    let delta = store.refresh(&row.id, &Reply(|| feed(&link(2)))).unwrap();
    assert_eq!(delta.removed, 2);
    let snap = store.snapshot().unwrap();
    assert!(snap.settings.value.profile_selection_required && snap.selected_index().is_none());
}
#[test]
fn edit_or_later_refresh_supersedes_a_pending_download() {
    let tmp = Temp::new();
    let store = tmp.store();
    let s = sub(&store);
    let result = store.refresh(
        &s.id,
        &Reply(|| {
            store.refresh(&s.id, &Reply(|| feed(&link(2))))?;
            feed(&link(1))
        }),
    );
    assert!(matches!(result, Err(Error::Superseded)));
    let current = store.subscriptions().unwrap().value.remove(0);
    let result = store.refresh(
        &s.id,
        &Reply(|| {
            store.save_subscription(Some(&current), "other", &s.url, false, false)?;
            feed(&link(3))
        }),
    );
    assert!(matches!(result, Err(Error::Superseded)));
    assert_eq!(
        store.snapshot().unwrap().profiles.value.visible[0].name,
        "Node 2"
    );
}
#[test]
fn only_usable_ech_requires_xray() {
    let ech = "AEH+DQA9AAAgACABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4fIAAEAAEAASAOcHVibGljLmV4YW1wbGUAAA==";
    let mut profile = Profile::from_vless(&format!("{LINK}?ech={ech}")).unwrap();
    assert!(profile.set_engine(Engine::SingBox).is_err());
    let mut ignored = Profile::from_vless(&format!("{LINK}?ech=AAH+DQ==")).unwrap();
    ignored.set_engine(Engine::SingBox).unwrap();
}

#[test]
fn cancelled_or_deleted_subscription_cannot_reappear() {
    let tmp = Temp::new();
    let store = tmp.store();
    let row = sub(&store);
    for remove in [false, true] {
        let result = store.refresh(
            &row.id,
            &Reply(|| {
                if remove {
                    store.remove_subscription(&row)?;
                } else {
                    store.cancel_refreshes();
                }
                feed(&link(1))
            }),
        );
        assert!(matches!(result, Err(Error::Superseded)));
        assert!(store.snapshot().unwrap().profiles.value.visible.is_empty());
        assert_eq!(store.subscriptions().unwrap().value.is_empty(), remove);
    }
}

#[test]
fn error_in_state_rolls_back_both_files() {
    let tmp = Temp::new();
    let store = tmp.store();
    let s = sub(&store);
    store.refresh(&s.id, &Reply(|| feed(&link(1)))).unwrap();
    let previous = store.subscriptions().unwrap().value.remove(0);
    fs::write(tmp.0.join("state.json"), "broken").unwrap();
    assert!(store.remove_subscription(&previous).is_err());
    assert_eq!(store.load_profiles().unwrap().value.visible.len(), 1);
    assert!(store.subscriptions().unwrap().value == [previous.clone()]);
    assert!(store.refresh(&s.id, &Reply(|| feed(&link(2)))).is_err());
    assert_eq!(
        store.load_profiles().unwrap().value.visible[0].name,
        "Node 1"
    );
    assert!(store.subscriptions().unwrap().value == [previous]);
}

#[test]
fn appearance_roundtrip_is_encrypted_and_does_not_change_shared_state() {
    let temp = Temp::new();
    let store = temp.store();
    assert_eq!(store.load_dark_theme().unwrap(), None);
    assert!(!temp.0.join("appearance.json").exists());
    store.save_dark_theme(true).unwrap();
    assert_eq!(temp.store().load_dark_theme().unwrap(), Some(true));
    assert!(
        fs::read(temp.0.join("appearance.json"))
            .unwrap()
            .starts_with(b"NV1")
    );
    store.save_dark_theme(false).unwrap();
    assert_eq!(temp.store().load_dark_theme().unwrap(), Some(false));
    assert!(temp.0.join("appearance.json.bak").exists());
    assert!(!temp.0.join("state.json").exists());
    assert!(!temp.0.join("profiles.json").exists());
}
