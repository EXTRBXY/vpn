//! Реальный транспорт Slint без окна, хранилища и службы. Только временное имя.
#[path = "../src/instance.rs"]
mod instance;

fn main() {
    let mut args = std::env::args().skip(1);
    let id = uuid::Uuid::parse_str(&args.next().unwrap()).unwrap();
    let app = format!("NothingVpn.WindowInterop.{id}");
    let expected = vec!["--start", "--mode=tun_apps", "--profile", "Тест 🌊", ""]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    let (tx, rx) = std::sync::mpsc::channel();
    let guard = instance::acquire(&app, &expected, move |v| tx.send(v).unwrap()).unwrap();
    match args.next().as_deref() {
        Some("primary") => {
            assert!(guard.is_some());
            println!("ready");
            assert_eq!(
                rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(),
                expected
            );
        }
        Some("secondary") => assert!(guard.is_none()),
        _ => panic!(),
    }
}
