use crate::instance::acquire;
use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

fn name() -> String {
    format!("NothingVpn.WindowTest.{}", uuid::Uuid::new_v4())
}

#[test]
fn forwards_utf8_and_empty_invocation_and_releases_guard() {
    let app = name();
    let (tx, rx) = mpsc::channel();
    let first = acquire(&app, &[], move |args| tx.send(args).unwrap())
        .unwrap()
        .unwrap();
    for args in [
        vec![],
        vec!["--profile".into(), "".into()],
        vec!["Тест 🌊".into(), "--start".into()],
        vec!["я🌊".repeat(12_000), "".into()],
    ] {
        assert!(acquire(&app, &args, |_| panic!()).unwrap().is_none());
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), args);
    }
    assert!(
        acquire(&app, &["bad\n--start".into()], |_| panic!())
            .unwrap()
            .is_none()
    );
    assert!(rx.try_recv().is_err());
    drop(first);
    assert!(acquire(&app, &[], |_| {}).unwrap().is_some());
}

#[test]
fn simultaneous_launches_have_one_writer_and_no_duplicate_commands() {
    let app = name();
    let (tx, rx) = mpsc::channel();
    let barrier = Arc::new(Barrier::new(4));
    let threads: Vec<_> = (0..4)
        .map(|id| {
            let (app, tx, barrier) = (app.clone(), tx.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                let guard =
                    acquire(&app, &[id.to_string()], move |args| tx.send(args).unwrap()).unwrap();
                (id, guard)
            })
        })
        .collect();
    let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|(_, g)| g.is_some()).count(), 1);
    let mut commands: Vec<_> = (0..3)
        .map(|_| rx.recv_timeout(Duration::from_secs(3)).unwrap())
        .collect();
    commands.sort();
    let expected: Vec<_> = results
        .iter()
        .filter(|(_, g)| g.is_none())
        .map(|(id, _)| vec![id.to_string()])
        .collect();
    assert_eq!(commands, expected);
    assert!(rx.try_recv().is_err());
}

#[test]
fn occupied_pipe_does_not_allow_a_second_writer() {
    let app = name();
    let _guard = acquire(&app, &[], |_| {}).unwrap().unwrap();
    let _client = std::fs::OpenOptions::new()
        .write(true)
        .open(format!(r"\\.\pipe\{app}.pipe"))
        .unwrap();
    assert!(acquire(&app, &[], |_| {}).unwrap().is_none());
}
