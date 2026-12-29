//! Запускается только тестом StorageInteropTests.cs под тем же пользователем Windows.
use nothing_vpn_storage::{Engine, Mode, Snapshot, Source, Store};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = std::env::args()
        .nth(1)
        .ok_or("Не указан тестовый каталог")?;
    assert!(name.len() == 32 && name.bytes().all(|c| c.is_ascii_hexdigit()));
    let expected = std::env::temp_dir().join("NothingVpn.Tests").join(name);
    let root = std::path::PathBuf::from(
        std::env::var_os("LOCALAPPDATA").ok_or("Нет тестового LOCALAPPDATA")?,
    );
    // .NET и Rust могут получить короткое/длинное имя одной папки от Windows.
    // Проверяем существующий физический каталог до чтения или записи DPAPI.
    assert_eq!(
        std::fs::canonicalize(&root)?,
        std::fs::canonicalize(&expected)?,
        "LOCALAPPDATA должен указывать на созданный тестом каталог"
    );
    let data = Snapshot::current_user()?;
    assert_eq!(data.settings.source, Source::Primary);
    assert_eq!(data.profiles.source, Source::Primary);
    assert!(!data.settings.legacy && !data.profiles.legacy);
    assert_eq!(data.settings.value.mode, Mode::TunApps);
    assert!(data.settings.value.proxy_was_enabled_by_us);
    use nothing_vpn_protocol::Command;
    use std::io::Write;
    let store = Store::new(root.join("NothingVpn.Tray"));
    let mut frames = std::fs::File::create_new(root.join("frames.bin"))?;
    for (i, p) in data.profiles.value.visible.iter().enumerate() {
        let mut state = data.settings.value.clone();
        let req = store.connect_request(p, &mut state)?;
        frames.write_all(&Command::Connect { request: &req }.encode(i as i64 + 1)?)?;
    }
    frames.write_all(&Command::<()>::Disconnect.encode(8)?)?;
    drop(frames);
    let mut profiles = data.profiles.value.visible.into_iter();
    let mut first = profiles.next().unwrap();
    assert!(first.id == "profile-id-0001" && first.query("ECH") == Some("profile-ech"));
    assert_eq!(first.engine, Engine::Xray);
    assert_eq!(profiles.len(), 6);
    for profile in profiles {
        let parsed = nothing_vpn_storage::Profile::from_vless(&profile.to_vless()?)?;
        assert!(
            profile == parsed,
            "Нарушена совместимость ссылки {}",
            profile.transport
        );
        assert!(
            profile.stable_id()? == profile.id,
            "Несовпадение StableId для {}",
            profile.transport
        );
    }
    let rows = store.subscriptions()?;
    assert_eq!(rows.source, Source::Primary);
    let sub = &rows.value[0];
    assert_eq!(sub.total, Some(3_333_333_333));
    store.save_subscription(
        Some(sub),
        "Подписка из Rust",
        &sub.url,
        sub.enabled,
        sub.use_system_proxy,
    )?;
    first.name = "Из Rust".into();
    first.engine = Engine::Auto;
    store.upsert(first, true)?;
    store.update_settings(|s| {
        s.debug_logs = false;
        s.proxy_was_enabled_by_us = false;
        s.previous_proxy_settings = None;
    })?;
    Ok(())
}
