//! Счётчики обработанных входящих потоков ядра, а не физического интерфейса.
//! Не запрашиваем список соединений, не храним назначения, не посылаем внешние пробы.
use nothing_vpn_protocol::TrafficSample;
use serde::Deserialize;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const HISTORY: usize = 20;
const DEADLINE: Duration = Duration::from_secs(3);
const MAX_LINE: usize = 128;

pub(super) struct Endpoint {
    secret: String,
}

impl Endpoint {
    pub(super) fn new() -> Self {
        Self {
            secret: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
        }
    }
    /// ОС сама назначает свободный порт. Его узнаём только по PID sing-box.
    /// Никакого web UI, загрузок и CORS для реальных браузерных origins.
    pub(super) fn configure(&self, sing_box: &mut serde_json::Value) {
        sing_box["experimental"]["clash_api"] = serde_json::json!({
            "external_controller": "127.0.0.1:0",
            "secret": self.secret,
            "access_control_allow_origin": ["http://127.0.0.1:0"],
            "access_control_allow_private_network": false
        });
    }
}
#[derive(Default)]
struct History {
    samples: VecDeque<TrafficSample>,
    last: Option<Instant>,
}
impl History {
    fn push(&mut self, mut value: TrafficSample, now: Instant) {
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) >= DEADLINE)
        {
            self.samples.clear();
        }
        self.last = Some(now);
        if self.samples.len() == HISTORY {
            self.samples.pop_front();
        }
        // Даже соседние строки из одного HTTP chunk имеют разные идентификаторы.
        value.observed_at_ms = value.observed_at_ms.max(
            self.samples
                .back()
                .map_or(0, |p| p.observed_at_ms.saturating_add(1)),
        );
        self.samples.push_back(value);
    }
    fn current(&self, now: Instant) -> Option<Vec<TrafficSample>> {
        self.last
            .filter(|last| now.saturating_duration_since(*last) < DEADLINE)?;
        Some(self.samples.iter().copied().collect())
    }
}
#[derive(Deserialize)]
struct WireSample {
    up: u64,
    down: u64,
}
fn decode(line: &[u8]) -> Option<TrafficSample> {
    if line.len() > MAX_LINE {
        return None;
    }
    let v: WireSample = serde_json::from_slice(line).ok()?;
    Some(TrafficSample {
        sent_bytes: v.up,
        received_bytes: v.down,
        observed_at_ms: 0,
    })
}

pub(super) struct Capture {
    history: Arc<Mutex<History>>,
    stop: Arc<AtomicBool>,
    worker: thread::JoinHandle<()>,
}
impl Capture {
    /// Вызывать только после проверки, что порт принадлежит собственному дочернему sing-box.
    pub(super) fn start(endpoint: &Endpoint, port: u16) -> Option<Self> {
        let history = Arc::new(Mutex::new(History::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let shared = history.clone();
        let cancel = stop.clone();
        let address = format!("http://127.0.0.1:{port}/traffic");
        let token = endpoint.secret.clone();
        let worker = thread::Builder::new()
            .name("nothing-vpn-traffic".into())
            .spawn(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    rt.block_on(read(address, token, &shared, &cancel));
                }
                let mut state = shared.lock().unwrap();
                state.samples.clear();
                state.last = None;
            })
            .ok()?;
        Some(Self {
            history,
            stop,
            worker,
        })
    }
    pub(super) fn current(&self) -> Option<Vec<TrafficSample>> {
        self.history.lock().unwrap().current(Instant::now())
    }
    pub(super) fn finished(&self) -> bool {
        self.worker.is_finished()
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        // Отмена не блокирует рабочий поток управления VPN, сетевой read ограничен.
        self.stop.store(true, Ordering::Release);
    }
}

async fn read(address: String, token: String, history: &Mutex<History>, stop: &AtomicBool) {
    // Без WinINET, прокси окружения, редиректов и сторонних адресов.
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_millis(300))
        .read_timeout(DEADLINE)
        .build()
    else {
        return;
    };
    let Ok(mut response) = client.get(address).bearer_auth(token).send().await else {
        return;
    };
    if response.status() != reqwest::StatusCode::OK {
        return;
    }
    let mut pending = Vec::with_capacity(MAX_LINE);
    while !stop.load(Ordering::Acquire) {
        let Ok(Some(chunk)) = response.chunk().await else {
            return;
        };
        // Не буферизуем поток целиком; malformed/oversize сразу закрывает выборку.
        for b in chunk {
            if b == b'\n' {
                let Some(mut sample) = decode(&pending) else {
                    return;
                };
                sample.observed_at_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .min(u128::from(u64::MAX)) as u64;
                history.lock().unwrap().push(sample, Instant::now());
                pending.clear();
            } else {
                if pending.len() == MAX_LINE {
                    return;
                }
                pending.push(b);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_complete_nonnegative_samples() {
        assert_eq!(
            decode(br#"{"up":0,"down":12}"#),
            Some(TrafficSample {
                sent_bytes: 0,
                received_bytes: 12,
                observed_at_ms: 0
            })
        );
        assert!(decode(br#"{"up":0}"#).is_none());
        assert!(decode(br#"{"up":-1,"down":10}"#).is_none());
        assert!(decode(&[b' '; MAX_LINE + 1]).is_none());
    }
    #[test]
    fn history_has_real_zero_but_no_fabricated_missing_samples() {
        let mut h = History::default();
        let t = Instant::now();
        assert!(h.current(t).is_none());
        for i in 0..32 {
            h.push(
                TrafficSample {
                    sent_bytes: i,
                    received_bytes: 0,
                    observed_at_ms: 0,
                },
                t + Duration::from_secs(i),
            );
        }
        let rows = h.current(t + Duration::from_secs(31)).unwrap();
        assert_eq!(rows.len(), HISTORY);
        assert_eq!(rows[0].sent_bytes, 12);
        assert!(h.current(t + Duration::from_secs(34)).is_none());
        h.push(
            TrafficSample {
                sent_bytes: 0,
                received_bytes: 0,
                observed_at_ms: 0,
            },
            t + Duration::from_secs(35),
        );
        assert_eq!(h.current(t + Duration::from_secs(35)).unwrap().len(), 1);
    }
    #[test]
    fn reads_chunked_http_and_keeps_real_zero() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let endpoint = Endpoint::new();
        let secret = endpoint.secret.clone();
        let (ready, wait) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                client.read_exact(&mut b).unwrap();
                request.push(b[0]);
                assert!(request.len() < 8192);
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with("GET /traffic HTTP/1.1"));
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains(&format!("authorization: bearer {secret}"))
            );
            client.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n\r\n").unwrap();
            // Arbitrary chunk boundaries are not sample boundaries.
            for part in [
                b"{\"up\":0,".as_slice(),
                b"\"down\":0}\n{\"up\":12,\"down\":45}\n".as_slice(),
            ] {
                write!(client, "{:x}\r\n", part.len()).unwrap();
                client.write_all(part).unwrap();
                client.write_all(b"\r\n").unwrap();
            }
            client.flush().unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(4));
        });
        let capture = Capture::start(&endpoint, port).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(rows) = capture.current() {
                if rows.len() == 2 {
                    assert_eq!((rows[0].sent_bytes, rows[0].received_bytes), (0, 0));
                    assert_eq!((rows[1].sent_bytes, rows[1].received_bytes), (12, 45));
                    assert!(rows[1].observed_at_ms > rows[0].observed_at_ms);
                    break;
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(20));
        }
        let _ = ready.send(());
        server.join().unwrap();
    }
    #[test]
    fn configuration_is_loopback_authenticated_and_no_external_ui() {
        let p = Endpoint::new();
        let mut config = serde_json::json!({"route":{"final":"proxy"}});
        p.configure(&mut config);
        let api = &config["experimental"]["clash_api"];
        assert_eq!(api["external_controller"], "127.0.0.1:0");
        assert_eq!(api["secret"].as_str().unwrap().len(), 64);
        assert_eq!(api["access_control_allow_private_network"], false);
        assert_eq!(api["access_control_allow_origin"][0], "http://127.0.0.1:0");
        assert!(api["external_ui"].is_null());
        assert_eq!(config["route"]["final"], "proxy");
    }
}
