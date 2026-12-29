use crate::{
    Journal, Preview,
    archive::Archive,
    native::{FileKind, choose},
};
use chrono::{DateTime, Utc};
use nothing_vpn_protocol::{CONTRACT_VERSION, Message, ServiceLogLine};
use regex::Regex;
use slint::{ComponentHandle, SharedString};
use std::{
    collections::VecDeque,
    sync::{LazyLock, Mutex, RwLock},
    time::{Duration, SystemTime},
};
use tokio::io::{AsyncRead, AsyncWrite};

const MAX: usize = 1_000_000;
static ARCHIVE: RwLock<Option<Archive>> = RwLock::new(None);
pub const LEVELS: [&str; 7] = ["trace", "debug", "info", "warn", "error", "fatal", "panic"];

struct Line {
    level: usize,
    remote: bool,
    text: String,
}
#[derive(Default)]
struct Buffer {
    rows: VecDeque<Line>,
    size: usize,
    revision: u64,
    latest: Option<DateTime<chrono::FixedOffset>>,
}
static LOG: Mutex<Buffer> = Mutex::new(Buffer {
    rows: VecDeque::new(),
    size: 0,
    revision: 0,
    latest: None,
});

fn redact(message: &str) -> String {
    static SECRETS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?ix)(?:[a-z][a-z0-9+.-]*://\S+|\b[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\b|mlkem768x25519plus\.\S+|(?:authorization|cookie|proxy-authorization)\s*:[^\r\n]*|(?:\b(?:pbk|sid|token|access_token|refresh_token|password|passwd|secret|apikey|api_key|uuid|ech|echconfiglist|publickey|privatekey|shortid|encryption)\b["']?\s*[=:]\s*["']?)[^\s,;]+|[a-z0-9_+-]{32,}={0,2}|(?:\b[a-z0-9_-]+\.)+[a-z]{2,}\b(?::\d+)?|(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?|(?:[0-9a-f]{0,4}:){2,}[0-9a-f:]+)"#
    ).unwrap()
    });
    let safe = SECRETS.replace_all(message, "***");
    let mut line = String::new();
    let mut len = 0;
    for ch in safe.chars() {
        len += ch.len_utf16();
        if len > 100_000 {
            line.push_str(" [обрезано]");
            break;
        }
        line.push(if ch.is_control() { ' ' } else { ch });
    }
    line
}

impl Buffer {
    fn push(&mut self, line: Line) {
        self.size += line.text.len();
        self.rows.push_back(line);
        while self.size > MAX || self.rows.len() > 4000 {
            if let Some(front) = self.rows.pop_front() {
                self.size -= front.text.len();
            }
        }
        self.revision += 1;
    }
    fn clear(&mut self, remote_only: bool) {
        self.rows.retain(|l| remote_only && !l.remote);
        self.size = self.rows.iter().map(|l| l.text.len()).sum();
        self.revision += 1;
    }
    fn lines(&self, min: usize, query: &str) -> Vec<String> {
        let q = query.trim().to_lowercase();
        self.rows
            .iter()
            .filter(|l| l.level >= min && (q.is_empty() || l.text.to_lowercase().contains(&q)))
            .map(|l| l.text.clone())
            .collect()
    }
}

pub fn event(source: &'static str, level: usize, text: &str) {
    record(None, source, level, text);
}

// Вызов из обработчика паники: блокировки только через try, без повторной паники.
pub fn best_effort(source: &'static str, level: usize, text: &str) {
    let time = DateTime::<Utc>::from(SystemTime::now());
    let safe = redact(text);
    let level = level.min(LEVELS.len() - 1);
    let line = format!(
        "{}  {}  {source}  {:.2048}",
        time.format("%H:%M:%S"),
        LEVELS[level],
        safe
    );
    if let Ok(mut log) = LOG.try_lock() {
        log.push(Line {
            level,
            text: line,
            remote: false,
        });
    }
    if let Ok(archive) = ARCHIVE.try_read()
        && let Some(archive) = archive.as_ref()
    {
        archive.append(time, LEVELS[level], source, &safe);
    }
}

fn record(
    timestamp: Option<DateTime<chrono::FixedOffset>>,
    source: &str,
    level: usize,
    message: &str,
) {
    let time = timestamp
        .map(|t| t.to_utc())
        .unwrap_or_else(|| DateTime::<Utc>::from(SystemTime::now()));
    let safe = redact(message);
    let text = format!(
        "{}  {}  {source}  {:.2048}",
        time.format("%H:%M:%S"),
        LEVELS[level],
        safe
    );
    if let Ok(mut log) = LOG.lock() {
        if let Some(t) = timestamp {
            log.latest = Some(log.latest.map_or(t, |last| last.max(t)));
        }
        log.push(Line {
            level,
            text,
            remote: timestamp.is_some(),
        });
    }
    // Медленная запись не должна удерживать блокировку экранного журнала.
    if let Some(archive) = ARCHIVE.read().unwrap().as_ref() {
        archive.append(time, LEVELS[level], source, &safe);
    }
}

fn remote(row: ServiceLogLine, cutoff: Option<DateTime<chrono::FixedOffset>>) {
    let Ok(timestamp) = DateTime::parse_from_rfc3339(&row.timestamp_utc) else {
        return;
    };
    if cutoff.is_some_and(|last| last >= timestamp) {
        return;
    }
    let level = LEVELS
        .iter()
        .position(|v| v.eq_ignore_ascii_case(&row.level))
        .unwrap_or(2);
    let source = match row.source.as_str() {
        "sing-box" | "xray" | "service" | "sing-box/stderr" | "sing-box/stdout" => {
            row.source.as_str()
        }
        _ => "service",
    };
    record(Some(timestamp), source, level, &row.message);
}

async fn stream(pipe: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> std::io::Result<()> {
    let cutoff = LOG.lock().ok().and_then(|b| b.latest);
    Message::new("subscribeLog", Some(1)).write(pipe).await?;
    let mut subscribed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let frame = if subscribed {
            Message::read(pipe).await?
        } else {
            tokio::time::timeout_at(deadline, Message::read(pipe)).await??
        };
        let Some(m) = frame else {
            break;
        };
        if m.contract_version != CONTRACT_VERSION {
            break;
        }
        match (m.kind.as_str(), m.id, m.log) {
            ("result", Some(1), None)
                if m.status
                    .is_some_and(|s| s.contract_version == CONTRACT_VERSION)
                    && m.error.is_none() =>
            {
                subscribed = true
            }
            ("log", None, Some(row)) => remote(row, cutoff),
            ("logCleared", None, None) => {
                if let Ok(mut log) = LOG.lock() {
                    log.clear(true);
                }
            }
            ("status", None, None) => {}
            _ => break,
        }
    }
    Ok(())
}

pub fn open_archive(ui: &Preview, store: &nothing_vpn_storage::Store) {
    let j = ui.global::<Journal>();
    match Archive::open(store.logs_directory()) {
        Ok(archive) => {
            j.set_directory(archive.directory.to_string_lossy().as_ref().into());
            *ARCHIVE.write().unwrap() = Some(archive);
            archive_status(&j);
        }
        Err(_) => j.set_archive_error("Не удалось запустить запись архива.".into()),
    }
}

pub fn stop_archive() {
    let archive = ARCHIVE.write().unwrap().take();
    if let Some(archive) = archive {
        archive.finish();
    }
}

fn archive_status(j: &Journal) {
    if let Some(archive) = ARCHIVE.read().unwrap().as_ref() {
        j.set_archiving(archive.enabled());
        j.set_archive_error(archive.error().unwrap_or_default().into());
    }
}

pub fn start() {
    event("app", 2, "Клиент запущен.");
    if std::thread::Builder::new()
        .name("service-log".into())
        .spawn(|| {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async {
                loop {
                    if let Ok(mut pipe) = crate::service::log_pipe() {
                        let _ = stream(&mut pipe).await;
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            });
        })
        .is_err()
    {
        event("app", 3, "Не удалось открыть журнал службы.");
    }
}

pub fn bind(ui: &Preview) {
    let weak = ui.as_weak();
    let last = std::cell::RefCell::new(None);
    ui.global::<Journal>().on_command(move |cmd| {
        let Some(ui) = weak.upgrade() else { return };
        let j = ui.global::<Journal>();
        if cmd == "archive" {
            if let Some(archive) = ARCHIVE.write().unwrap().as_mut() {
                archive.toggle();
            }
            archive_status(&j);
            return;
        }
        if cmd == "refresh" {
            archive_status(&j);
        }
        let Ok(mut log) = LOG.lock() else { return };
        if cmd == "clear" {
            log.clear(false);
            j.set_note("Журнал очищен.".into());
        }
        let min = j.get_minimum() as usize;
        let query = j.get_query();
        let key = (log.revision, min, query.clone());
        if cmd == "refresh" && last.borrow().as_ref() == Some(&key) {
            return;
        }
        let export = cmd == "save";
        let rows = if export {
            log.lines(0, "")
        } else {
            log.lines(min, &query)
        };
        drop(log);
        match cmd.as_str() {
            "copy" => {
                let ok = arboard::Clipboard::new()
                    .and_then(|mut c| c.set_text(rows.join("\r\n")))
                    .is_ok();
                j.set_note(
                    if ok {
                        "Скопировано."
                    } else {
                        "Буфер недоступен."
                    }
                    .into(),
                );
            }
            "save" => {
                let Some(path) = choose(FileKind::Log) else {
                    return;
                };
                if !path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("txt"))
                {
                    j.set_note("Выберите файл .txt.".into());
                    return;
                }
                let ok = std::fs::write(path, rows.join("\r\n")).is_ok();
                j.set_note(
                    if ok {
                        "Журнал сохранён."
                    } else {
                        "Ошибка сохранения."
                    }
                    .into(),
                );
            }
            _ => {
                *last.borrow_mut() = Some(key);
                let items = rows
                    .into_iter()
                    .rev()
                    .map(SharedString::from)
                    .collect::<Vec<_>>();
                j.set_lines(items.as_slice().into());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hides_credentials_and_endpoints() {
        let text = redact(
            "test vless://login@host https://user.example/private uuid=secret token=sample pbk=key sid=0123 01234567-89ab-cdef-0123-456789abcdef 10.1.2.3:443 demo.example ech=base64 mlkem768x25519plus.secret Authorization: Bearer abc",
        );
        assert!(text.starts_with("test "));
        for item in [
            "login", "host", "user", "secret", "sample", "key", "0123", "443", "example", "base64",
            "abc",
        ] {
            assert!(!text.contains(item));
        }
    }
    #[test]
    fn bounded_buffer_and_filter() {
        let mut b = Buffer::default();
        for n in 0..4100 {
            b.push(Line {
                level: n % 7,
                remote: n % 2 == 0,
                text: format!("test {n}"),
            });
        }
        assert_eq!(b.rows.len(), 4000);
        assert!(b.lines(6, "TEST").len() < 600);
        b.clear(true);
        assert_eq!(b.rows.len(), 2000);
        b.clear(false);
        assert_eq!(b.size, 0);
    }
    #[test]
    fn backlog_can_arrive_before_ack() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let (mut client, mut server) = tokio::io::duplex(2048);
                let task = tokio::spawn(async move {
                    let m = Message::read(&mut server).await.unwrap().unwrap();
                    assert_eq!(m.kind, "subscribeLog");
                    let mut row = Message::new("log", None);
                    row.log = Some(ServiceLogLine {
                        timestamp_utc: "2026-01-01T10:00:00Z".into(),
                        level: "warn".into(),
                        source: "xray".into(),
                        message: "checklog token=private".into(),
                    });
                    row.write(&mut server).await.unwrap();
                    let mut ack = Message::new("result", Some(1));
                    ack.status = Some(nothing_vpn_protocol::EngineStatus::stopped());
                    ack.write(&mut server).await.unwrap();
                });
                stream(&mut client).await.unwrap();
                task.await.unwrap();
                let lines = LOG.lock().unwrap().lines(3, "checklog");
                assert_eq!(lines.len(), 1);
                assert!(!lines[0].contains("private"));
            });
    }
}
