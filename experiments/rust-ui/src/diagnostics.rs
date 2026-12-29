//! Проверка подключения рядом с журналом: служба, затем реальный выход в сеть.
//! TCP-пинг адресов профилей остаётся отдельной командой на главной и в списке.
use crate::service;
use nothing_vpn_protocol::Mode;
use nothing_vpn_storage::Snapshot;
use std::time::{Duration, Instant};

const PROXY_LIMIT: Duration = Duration::from_secs(8);
const TUN_LIMIT: Duration = Duration::from_secs(4);
const TARGET: &str = "https://api.ipify.org";

pub fn check() -> String {
    let status = match service::status() {
        Ok(status) => status,
        Err(message) => return message.into(),
    };
    if !status.is_running {
        return "Служба доступна. VPN отключён. Сначала подключите VPN.".into();
    }
    let started = Instant::now();
    match status.mode {
        Mode::Proxy => match mixed_port() {
            Ok(port) => finish("Прокси", probe_proxy(port), started, None),
            Err(message) => message,
        },
        Mode::Tun => finish("TUN", probe_tun(), started, None),
        Mode::TunApps => finish(
            "TUN",
            probe_tun(),
            started,
            Some(
                "Важно: в режиме выбранных приложений проверка идёт из клиента и обычно напрямую. OK не значит, что выбранные программы ходят через туннель.",
            ),
        ),
    }
}

fn mixed_port() -> Result<u16, String> {
    let snapshot = Snapshot::current_user().map_err(|e| e.to_string())?;
    u16::try_from(snapshot.settings.value.local_mixed_port)
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| "Некорректный порт локального прокси.".into())
}

fn probe_proxy(port: u16) -> Result<(), String> {
    request(PROXY_LIMIT, Some(port))
}

fn probe_tun() -> Result<(), String> {
    request(TUN_LIMIT, None)
}

fn request(limit: Duration, proxy_port: Option<u16>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Не удалось начать проверку.".to_string())?;
    runtime.block_on(async move {
        let mut builder = reqwest::Client::builder()
            .timeout(limit)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
        if let Some(port) = proxy_port {
            let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{port}"))
                .map_err(|_| "Некорректный порт локального прокси.".to_string())?;
            builder = builder.proxy(proxy);
        }
        let client = builder
            .build()
            .map_err(|_| "Не удалось начать проверку.".to_string())?;
        let response = client
            .get(TARGET)
            .send()
            .await
            .map_err(|e| readable_http_error(&e))?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status().as_u16()));
        }
        let body = response
            .text()
            .await
            .map_err(|_| "Не удалось прочитать ответ проверки.".to_string())?;
        let body = body.trim();
        if body.len() < 7 || body.contains('\n') {
            return Err("Неожиданный ответ проверки связности.".into());
        }
        Ok(())
    })
}

fn finish(label: &str, result: Result<(), String>, started: Instant, note: Option<&str>) -> String {
    let elapsed = started.elapsed().as_millis();
    match result {
        Ok(()) => match note {
            Some(note) => format!("{label}: OK\nВремя: {elapsed} мс\n\n{note}"),
            None => format!("{label}: OK\nВремя: {elapsed} мс"),
        },
        Err(error) => format!("{label}: FAIL\n{error}\nВремя: {elapsed} мс"),
    }
}

fn readable_http_error(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "Тайм-аут.".into()
    } else if error.is_connect() {
        "Нет связи.".into()
    } else {
        "Проверка связности не удалась.".into()
    }
}
