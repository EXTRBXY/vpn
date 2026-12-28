//! CI smoke: использует тот же проверяющий клиент, что Slint; не отправляет connect.
#[cfg(windows)]
fn main() {
    use nothing_vpn_protocol::{
        Command, exchange, query_status,
        windows_pipe::{PIPE, trusted_pipe},
    };
    use std::time::Duration;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut pipe = trusted_pipe(PIPE).expect("Не прошла проверка LocalSystem");
            let status = tokio::time::timeout(Duration::from_secs(5), query_status(&mut pipe, 1))
                .await
                .unwrap()
                .unwrap();
            assert!(!status.is_running, "Smoke не должен запускать VPN");
            let status = tokio::time::timeout(
                Duration::from_secs(5),
                exchange::<()>(&mut pipe, 2, Command::Disconnect),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(!status.is_running);
            drop(pipe);
            let mut second = trusted_pipe(PIPE).unwrap();
            assert!(
                !tokio::time::timeout(Duration::from_secs(5), query_status(&mut second, 3))
                    .await
                    .unwrap()
                    .unwrap()
                    .is_running
            );
            println!(
                "Rust Slint protocol: authenticated SCM pipe, status, disconnect and reconnect OK"
            );
        });
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows only");
    std::process::exit(1);
}
