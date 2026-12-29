#[cfg(windows)]
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args
        .first()
        .and_then(|a| a.to_str())
        .is_some_and(|a| a.eq_ignore_ascii_case("--migrate-user-install"))
    {
        if args.len() > 2
            || args.get(1).is_some_and(|a| {
                !a.to_str()
                    .is_some_and(|a| a.eq_ignore_ascii_case("--autorun"))
            })
        {
            std::process::exit(1);
        }
        let result = nothing_vpn_service::host::windows::run_user_migration(args.len() == 2);
        std::process::exit(result.unwrap_or(1));
    }
    if !args.is_empty() {
        std::process::exit(1);
    }
    if let Err(error) = nothing_vpn_service::host::windows::run_service() {
        // Не запускаем привилегированное ядро из консоли как обход SCM.
        eprintln!(
            "Не удалось запустить службу Connecting Bridge: {}",
            error.raw_os_error().unwrap_or(1)
        );
        std::process::exit(1);
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Служба Connecting Bridge предназначена для Windows.");
    std::process::exit(1);
}
