use crate::{Error, Profile, Result, Subscription};
use base64::prelude::*;
use reqwest::{Client, header::HeaderMap};
use std::collections::HashSet;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use url::Url;

const LIMIT: usize = 4 * 1024 * 1024;
const TRANSPORT: Error =
    Error::Invalid("Не удалось загрузить подписку. Проверьте соединение и настройки загрузки.");
const INCOMPLETE: Error = Error::Invalid("Сервер вернул неполный ответ подписки.");
const TOO_LARGE: Error = Error::Invalid("Размер подписки превышает допустимые 4 МиБ.");
const ENCODING: Error = Error::Invalid("Не удалось прочитать кодировку ответа подписки.");
const INVALID: Error = Error::Invalid("Пустой ответ подписки или неверный формат данных.");
const MALFORMED: Error =
    Error::Invalid("В ответе есть повреждённые или неподдерживаемые ссылки VLESS.");

pub(crate) fn address(raw: &str) -> Result<Url> {
    let message = Error::Invalid("Укажите адрес подписки HTTPS.");
    let mut url = Url::parse(raw.trim()).map_err(|_| message)?;
    if url.scheme() != "https" || url.host().is_none() || raw.trim().chars().any(char::is_control) {
        return Err(message);
    }
    url.set_fragment(None);
    Ok(url)
}

pub trait SubscriptionClient {
    fn fetch(&self, subscription: &Subscription) -> Result<Feed>;
}

pub struct HttpClient;

impl SubscriptionClient for HttpClient {
    fn fetch(&self, subscription: &Subscription) -> Result<Feed> {
        Self::download(subscription, &AtomicBool::new(false))
    }
}

impl HttpClient {
    pub fn download(subscription: &Subscription, stop: &AtomicBool) -> Result<Feed> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| TRANSPORT)?;
        runtime.block_on(async {
            let mut request = std::pin::pin!(Self::fetch_async(subscription));
            loop {
                if stop.load(Ordering::Acquire) {
                    return Err(Error::Superseded);
                }
                if let Ok(result) =
                    tokio::time::timeout(Duration::from_millis(150), request.as_mut()).await
                {
                    return result;
                }
            }
        })
    }

    async fn fetch_async(subscription: &Subscription) -> Result<Feed> {
        let url = address(&subscription.url)?;
        let version = include_str!("../../../Directory.Build.props")
            .split_once("<Version>")
            .and_then(|(_, v)| v.split_once("</Version>"))
            .map(|(v, _)| v)
            .ok_or(TRANSPORT)?;
        let mut builder = Client::builder()
            .https_only(true)
            .timeout(Duration::from_secs(90))
            .referer(false)
            .user_agent(format!("NothingVpn/{version}"));
        if !subscription.use_system_proxy {
            builder = builder.no_proxy();
        }
        let mut response = builder
            .build()
            .map_err(|_| TRANSPORT)?
            .get(url)
            .header("Cache-Control", "no-cache")
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    Error::Invalid("Сервер подписки не ответил вовремя.")
                } else {
                    TRANSPORT
                }
            })?;
        let headers = response.headers().clone();
        let status = response.status().as_u16();
        let expected = Feed::check_headers(status, &headers)?;
        let mut body = Vec::with_capacity(expected.unwrap_or(0) as usize);
        while let Some(chunk) = response.chunk().await.map_err(|_| INCOMPLETE)? {
            if body.len() + chunk.len() > LIMIT {
                return Err(TOO_LARGE);
            }
            body.extend_from_slice(&chunk);
        }
        Feed::parse(&headers, expected, &body)
    }
}

pub struct Feed {
    pub profiles: Vec<Profile>,
    pub duplicates: usize,
    pub skipped: usize,
    pub(crate) title: Option<String>,
    pub(crate) interval: Option<i32>,
    pub(crate) info: Option<String>,
}

fn base64_utf8(encoded: &str) -> Result<String> {
    let raw: Vec<_> = encoded
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    String::from_utf8(BASE64_STANDARD.decode(raw).map_err(|_| INVALID)?).map_err(|_| INVALID)
}
fn trim(s: &str) -> &str {
    s.trim().trim_start_matches('\u{feff}').trim()
}
fn comment(s: &str) -> bool {
    s.starts_with(['#', ';']) || s.starts_with("//")
}

fn decode(bytes: &[u8], charset: Option<&str>) -> Result<String> {
    let encoding = charset
        .map(|s| s.trim().trim_matches('"').to_ascii_lowercase())
        .unwrap_or_else(|| {
            for (bom, kind) in [
                (&b"\xff\xfe\0\0"[..], "utf-32le"),
                (&b"\0\0\xfe\xff"[..], "utf-32be"),
                (&b"\xff\xfe"[..], "utf-16le"),
                (&b"\xfe\xff"[..], "utf-16be"),
            ] {
                if bytes.starts_with(bom) {
                    return kind.into();
                }
            }
            "utf-8".into()
        });
    let be = encoding.ends_with("be");
    match encoding.as_str() {
        "utf-8" | "utf8" => String::from_utf8(bytes.to_vec()).map_err(|_| ENCODING),
        "ascii" | "us-ascii" if bytes.is_ascii() => {
            String::from_utf8(bytes.to_vec()).map_err(|_| ENCODING)
        }
        "iso-8859-1" | "latin1" => Ok(bytes.iter().map(|&b| char::from(b)).collect()),
        "utf-16" | "utf-16le" | "utf-16be" if bytes.len() % 2 == 0 => {
            let units = bytes
                .chunks_exact(2)
                .map(|p| {
                    if be {
                        u16::from_be_bytes([p[0], p[1]])
                    } else {
                        u16::from_le_bytes([p[0], p[1]])
                    }
                })
                .collect::<Vec<_>>();
            String::from_utf16(&units).map_err(|_| ENCODING)
        }
        "utf-32" | "utf-32le" | "utf-32be" if bytes.len() % 4 == 0 => bytes
            .chunks_exact(4)
            .map(|p| {
                let unit = [p[0], p[1], p[2], p[3]];
                char::from_u32(if be {
                    u32::from_be_bytes(unit)
                } else {
                    u32::from_le_bytes(unit)
                })
                .ok_or(ENCODING)
            })
            .collect(),
        _ => Err(ENCODING),
    }
}

impl Feed {
    fn check_headers(status: u16, headers: &HeaderMap) -> Result<Option<u64>> {
        if status == 206 || headers.contains_key("content-range") {
            return Err(INCOMPLETE);
        }
        if status != 200 {
            return Err(Error::Http(status));
        }
        let field = |key: &str| {
            headers
                .get(key)
                .and_then(|v| std::str::from_utf8(v.as_bytes()).ok())
                .map(str::trim)
        };
        let length = if headers.contains_key("content-length") {
            Some(
                field("content-length")
                    .and_then(|s| s.parse::<u64>().ok())
                    .ok_or(INCOMPLETE)?,
            )
        } else {
            None
        };
        if length.is_some_and(|n| n > LIMIT as u64) {
            return Err(TOO_LARGE);
        }
        Ok(length)
    }

    pub fn read(status: u16, headers: &HeaderMap, input: impl Read) -> Result<Self> {
        let length = Self::check_headers(status, headers)?;
        let mut bytes = Vec::new();
        input
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INCOMPLETE)?;
        if bytes.len() > LIMIT {
            return Err(TOO_LARGE);
        }
        Self::parse(headers, length, &bytes)
    }

    fn parse(headers: &HeaderMap, length: Option<u64>, bytes: &[u8]) -> Result<Self> {
        if length.is_some_and(|n| n != bytes.len() as u64) {
            return Err(INCOMPLETE);
        }
        let field = |key: &str| {
            headers
                .get(key)
                .and_then(|v| std::str::from_utf8(v.as_bytes()).ok())
                .map(str::trim)
        };
        let charset = field("content-type").and_then(|ct| {
            ct.split(';').find_map(|pair| {
                let (k, v) = pair.split_once('=')?;
                k.trim().eq_ignore_ascii_case("charset").then_some(v)
            })
        });
        let body = decode(bytes, charset)?;
        let text = trim(&body);
        let decoded;
        let text = if text.contains("://") || text.lines().any(|s| comment(s.trim())) {
            text
        } else {
            decoded = base64_utf8(text)?;
            trim(&decoded)
        };
        let mut profiles = Vec::new();
        let mut seen = HashSet::new();
        let (mut duplicates, mut skipped) = (0, 0);
        for line in text
            .split(['\n', '\r'])
            .map(str::trim)
            .filter(|s| !s.is_empty() && !comment(s))
        {
            let scheme = line
                .split_once("://")
                .ok_or(MALFORMED)?
                .0
                .to_ascii_lowercase();
            if scheme != "vless" {
                if "vless".starts_with(&scheme)
                    || scheme.starts_with("vless")
                    || !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                    || !scheme
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
                {
                    return Err(MALFORMED);
                }
                skipped += 1;
                continue;
            }
            let p = Profile::from_vless(line).map_err(|_| MALFORMED)?;
            if seen.insert(p.id.clone()) {
                profiles.push(p);
            } else {
                duplicates += 1;
            }
        }
        if profiles.is_empty() {
            return Err(Error::Invalid(
                "В подписке нет поддерживаемых VLESS-ссылок.",
            ));
        }
        let title = field("profile-title").and_then(|s| {
            if s.get(..7)
                .is_some_and(|v| v.eq_ignore_ascii_case("base64:"))
            {
                base64_utf8(&s[7..]).ok()
            } else {
                Some(s.to_string())
            }
        });
        let interval = field("profile-update-interval")
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|&n| n > 0)
            .map(|n| n.min(720));
        Ok(Self {
            profiles,
            duplicates,
            skipped,
            title,
            interval,
            info: field("subscription-userinfo").map(String::from),
        })
    }
}
