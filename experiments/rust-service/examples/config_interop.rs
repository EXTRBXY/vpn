//! Только синтетическая межъязыковая проверка: один план в строке, без записи файлов.
use nothing_vpn_service::config::{LocalSocksUpstream, generate};
use nothing_vpn_service::connect::ConnectRequest;
use serde::Deserialize;
use serde_json::json;
use std::io::{self, BufRead};
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    request: ConnectRequest,
    rules_dir: PathBuf,
    xray_path: Option<String>,
}

fn main() -> io::Result<()> {
    for line in io::stdin().lock().lines() {
        let line = line?;
        let case: Case = serde_json::from_str(&line)
            .map_err(|_| io::Error::other("Некорректный тестовый запрос"))?;
        let upstream = case
            .xray_path
            .as_deref()
            .map(|process_path| LocalSocksUpstream {
                port: 41000,
                username: "test-user",
                password: "test-password",
                process_path,
            });
        let plan = generate(case.request, &case.rules_dir, upstream.as_ref())
            .map_err(|e| io::Error::other(format!("Ошибка тестового плана: {e:?}")))?;
        println!("{}", json!({"singBox":plan.sing_box,"xray":plan.xray}));
    }
    Ok(())
}
