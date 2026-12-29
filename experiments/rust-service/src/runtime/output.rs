//! Ограниченный разбор stdout/stderr. Сырые строки не сохраняются и не выходят в канал.
use super::{LogLine, Program};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::VecDeque,
    io::Read,
    sync::{Arc, LazyLock, Mutex},
};

const MAX_LINE: usize = 8192;
pub(super) type Queue = Arc<Mutex<VecDeque<LogLine>>>;

pub(super) struct Redactor {
    known: Vec<String>,
}
impl Redactor {
    pub fn from_config(config: &Value) -> Self {
        let mut known = vec![];
        // Из сгенерированного конфига, в том числе произвольные XHTTP headers.
        fn walk(v: &Value, secret: bool, known: &mut Vec<String>) {
            match v {
                Value::String(s) if secret && !s.is_empty() => known.push(s.clone()),
                Value::Object(o) => {
                    for (k, v) in o {
                        let key = k.to_ascii_lowercase().replace('_', "");
                        let sensitive = matches!(
                            key.as_str(),
                            "uuid"
                                | "id"
                                | "username"
                                | "password"
                                | "secret"
                                | "user"
                                | "pass"
                                | "publickey"
                                | "shortid"
                                | "privatekey"
                                | "echconfiglist"
                                | "encryption"
                                | "server"
                                | "address"
                                | "servername"
                                | "host"
                                | "headers"
                                | "sessionidkey"
                                | "sessionidtable"
                                | "xpaddingkey"
                                | "uplinkdatakey"
                                | "seqkey"
                        );
                        // "none" — это протокольный литерал, не секрет.
                        walk(v, secret || sensitive, known);
                    }
                }
                Value::Array(a) => {
                    for v in a {
                        walk(v, secret, known);
                    }
                }
                _ => {}
            }
        }
        walk(config, false, &mut known);
        known.retain(|s| s != "none");
        // Некоторые движки выводят значение как JSON-строку, сохраняя escaping.
        let escaped: Vec<_> = known
            .iter()
            .filter_map(|s| serde_json::to_string(s).ok())
            .filter_map(|s| s.strip_prefix('"')?.strip_suffix('"').map(str::to_owned))
            .collect();
        known.extend(escaped);
        known.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        known.dedup();
        Self { known }
    }
    fn line(&self, program: Program, raw: &str) -> LogLine {
        static ANSI: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").unwrap());
        static SECRETS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r#"(?ix)(?:[a-z][a-z0-9+.-]*://\S+|\b[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\b|mlkem768x25519plus\.\S+|(?:authorization|cookie|proxy-authorization)\s*:[^\r\n]*|(?:\b(?:pbk|sid|token|access_token|refresh_token|password|passwd|secret|apikey|api_key|uuid|ech|echconfiglist|publickey|privatekey|shortid|encryption)\b["']?\s*[=:]\s*["']?)[^\s,;]+|[a-z0-9_+-]{32,}={0,2}|(?:\b[a-z0-9_-]+\.)+[a-z]{2,}\b(?::\d+)?|(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?|(?:[0-9a-f]{0,4}:){2,}[0-9a-f:]+)"#
        ).unwrap()
        });
        static LEVEL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^(?:\d{4}/\d{2}/\d{2} \d{2}:\d{2}:\d{2}(?:\.\d+)?\s+)?(?:\[?(TRAC[E]?|DEBU[G]?|INFO|WARN(?:ING)?|ERRO[R]?|FATA[L]?|PANI[C]?)(?:\[\d+\]|\]|\b)\s*[:\-]?\s*)").unwrap()
        });
        let stripped = ANSI.replace_all(raw, "");
        let (level, body) = if let Some(c) = LEVEL.captures(stripped.trim_start()) {
            let lvl = match c[1].to_ascii_lowercase().as_str() {
                "trac" | "trace" => "trace",
                "debu" | "debug" => "debug",
                "warn" | "warning" => "warn",
                "erro" | "error" => "error",
                "fata" | "fatal" => "fatal",
                "pani" | "panic" => "panic",
                _ => "info",
            };
            (lvl, &stripped.trim_start()[c.get(0).unwrap().end()..])
        } else {
            ("info", stripped.as_ref())
        };
        let mut safe = body.to_owned();
        for secret in &self.known {
            safe = safe.replace(secret, "***");
        }
        let safe = SECRETS.replace_all(&safe, "***");
        let text = safe
            .chars()
            .take(2048)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>();
        LogLine {
            program,
            level,
            text,
        }
    }
}

pub(super) fn pump(mut input: impl Read, program: Program, redactor: Redactor, queue: Queue) {
    let mut buffer = [0; 4096];
    let mut line = Vec::with_capacity(MAX_LINE);
    let mut overflow = false;
    let push = |line: &[u8], overflow| {
        let text = if overflow {
            "[слишком длинная строка скрыта]".into()
        } else {
            std::str::from_utf8(line)
                .map(str::to_owned)
                .unwrap_or_else(|_| "[невалидная строка скрыта]".into())
        };
        let safe = redactor.line(program, &text);
        if let Ok(mut rows) = queue.lock() {
            if rows.len() >= 256 {
                rows.pop_front();
            }
            rows.push_back(safe);
        }
    };
    loop {
        match input.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                for &b in &buffer[..n] {
                    if b == b'\n' {
                        push(&line, overflow);
                        line.clear();
                        overflow = false;
                    } else if line.len() < MAX_LINE {
                        line.push(b);
                    } else {
                        overflow = true;
                    }
                }
            }
        }
    }
    if !line.is_empty() || overflow {
        push(&line, overflow);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn known_secrets_and_unknown_tokens_are_removed() {
        let r = Redactor::from_config(
            &json!({"outbounds":[{"server":"hidden.example","uuid":"11111111-2222-3333-4444-555555555555","tls":{"reality":{"short_id":"abcd"}},"headers":{"X-Key":"private value"},"password":"shortsecret"}]}),
        );
        let row=r.line(Program::SingBox,"ERROR[0010] hidden.example abcd private value shortsecret uuid=11111111-2222-3333-4444-555555555555 https://another.example/sub/abc");
        assert_eq!(row.level, "error");
        for secret in [
            "hidden.example",
            "abcd",
            "private value",
            "shortsecret",
            "11111111",
            "another.example",
        ] {
            assert!(!row.text.contains(secret));
        }
        assert_eq!(
            r.line(
                Program::Xray,
                "2026/12/28 12:00:00.001 [Warning] connection closed"
            )
            .level,
            "warn"
        );
    }
    #[test]
    fn oversized_line_is_not_partially_released_and_queue_is_bounded() {
        let q: Queue = Default::default();
        let data = format!("{}\n{}", "secret".repeat(2000), "INFO hello\n".repeat(300));
        pump(
            data.as_bytes(),
            Program::Xray,
            Redactor::from_config(&json!({})),
            q.clone(),
        );
        assert_eq!(q.lock().unwrap().len(), 256);
        let q: Queue = Default::default();
        pump(
            "secret".repeat(2000).as_bytes(),
            Program::Xray,
            Redactor::from_config(&json!({})),
            q.clone(),
        );
        assert!(q.lock().unwrap()[0].text.contains("скрыта"));
    }
}
