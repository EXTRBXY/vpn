use crate::valid_range;
use base64::{Engine as _, prelude::*};
use indexmap::IndexMap;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
fn range<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(s) => Ok(Some(s)),
        serde_json::Value::Number(n) if n.is_i64() => Ok(Some(n.to_string())),
        _ => Err(D::Error::custom("Ожидалось число или диапазон")),
    }
}

// Порядок свойств и заголовков входит в StableId.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct XhttpExtra {
    pub headers: Option<IndexMap<String, String>>,
    #[serde(deserialize_with = "range")]
    pub x_padding_bytes: Option<String>,
    pub x_padding_obfs_mode: Option<bool>,
    pub x_padding_key: Option<String>,
    pub x_padding_header: Option<String>,
    pub x_padding_placement: Option<String>,
    pub x_padding_method: Option<String>,
    #[serde(rename = "uplinkHTTPMethod")]
    pub uplink_http_method: Option<String>,
    #[serde(rename = "sessionIDPlacement")]
    pub session_id_placement: Option<String>,
    #[serde(rename = "sessionIDKey")]
    pub session_id_key: Option<String>,
    #[serde(rename = "sessionIDTable")]
    pub session_id_table: Option<String>,
    #[serde(rename = "sessionIDLength", deserialize_with = "range")]
    pub session_id_length: Option<String>,
    pub seq_placement: Option<String>,
    pub seq_key: Option<String>,
    pub uplink_data_placement: Option<String>,
    pub uplink_data_key: Option<String>,
    #[serde(deserialize_with = "range")]
    pub uplink_chunk_size: Option<String>,
    #[serde(rename = "noGRPCHeader")]
    pub no_grpc_header: Option<bool>,
    #[serde(deserialize_with = "range")]
    pub sc_max_each_post_bytes: Option<String>,
    #[serde(deserialize_with = "range")]
    pub sc_min_posts_interval_ms: Option<String>,
    pub xmux: Option<Xmux>,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Xmux {
    #[serde(deserialize_with = "range")]
    pub max_concurrency: Option<String>,
    #[serde(deserialize_with = "range")]
    pub max_connections: Option<String>,
    #[serde(deserialize_with = "range")]
    pub c_max_reuse_times: Option<String>,
    #[serde(deserialize_with = "range")]
    pub h_max_request_times: Option<String>,
    #[serde(deserialize_with = "range")]
    pub h_max_reusable_secs: Option<String>,
    pub h_keep_alive_period: Option<i64>,
}

pub fn valid_security(encryption: &str, ech: Option<&str>, security: &str) -> bool {
    if encryption != "none" {
        let mut parts = encryption.split('.');
        if encryption.len() > 65536
            || parts.next() != Some("mlkem768x25519plus")
            || !matches!(parts.next(), Some("native" | "xorpub" | "random"))
            || !matches!(parts.next(), Some("0rtt" | "1rtt"))
        {
            return false;
        }
        let mut key = false;
        for part in parts {
            if !key
                && part.len() < 20
                && part
                    .split('-')
                    .all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
            {
                continue;
            }
            if !matches!(
                BASE64_URL_SAFE_NO_PAD.decode(part).ok().map(|b| b.len()),
                Some(32 | 1184)
            ) {
                return false;
            }
            key = true;
        }
        if !key {
            return false;
        }
    }
    ech.filter(|s| !s.is_empty()).is_none_or(|value| {
        security == "tls" && value.len() <= 90000 && BASE64_STANDARD.decode(value).is_ok()
    })
}

pub fn valid_xhttp(host: Option<&str>, path: Option<&str>, extra: Option<&XhttpExtra>) -> bool {
    let check_text = |s: &str| s.encode_utf16().count() <= 1024 && !s.chars().any(char::is_control);
    if [host, path].into_iter().flatten().any(|s| !check_text(s)) {
        return false;
    }
    let Some(x) = extra else {
        return true;
    };
    if let Some(headers) = &x.headers
        && (headers.len() > 32
            || headers.iter().any(|(k, v)| {
                k.is_empty()
                    || k.eq_ignore_ascii_case("host")
                    || !k
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+.^_\x60|~-".contains(&c))
                    || !check_text(v)
            }))
    {
        return false;
    }
    if [
        &x.x_padding_key,
        &x.x_padding_header,
        &x.x_padding_placement,
        &x.x_padding_method,
        &x.uplink_http_method,
        &x.session_id_placement,
        &x.session_id_key,
        &x.session_id_table,
        &x.seq_placement,
        &x.seq_key,
        &x.uplink_data_placement,
        &x.uplink_data_key,
    ]
    .into_iter()
    .flatten()
    .any(|v| !check_text(v))
    {
        return false;
    }
    let empty = Xmux::default();
    let m = x.xmux.as_ref().unwrap_or(&empty);
    if [
        &x.x_padding_bytes,
        &x.session_id_length,
        &x.uplink_chunk_size,
        &x.sc_max_each_post_bytes,
        &x.sc_min_posts_interval_ms,
        &m.max_concurrency,
        &m.max_connections,
        &m.c_max_reuse_times,
        &m.h_max_request_times,
        &m.h_max_reusable_secs,
    ]
    .into_iter()
    .flatten()
    .any(|s| !valid_range(s))
    {
        return false;
    }
    if [&m.max_concurrency, &m.max_connections]
        .iter()
        .all(|s| s.as_deref().is_some_and(|v| !matches!(v, "0" | "0-0")))
    {
        return false;
    }
    true
}

// Совпадает с VlessSecurityPolicy.HasPublicName для конфигураций ECH, принимаемых Xray.
pub fn usable_ech(text: &str) -> bool {
    fn number(b: &mut &[u8]) -> Option<usize> {
        Some(u16::from_be_bytes(b.split_off(..2)?.try_into().ok()?) as usize)
    }
    fn block<'a>(b: &mut &'a [u8]) -> Option<&'a [u8]> {
        let n = number(b)?;
        b.split_off(..n)
    }
    fn public_name(mut b: &[u8]) -> Option<bool> {
        b.split_off(..3)?;
        if block(&mut b)?.is_empty() {
            return Some(false);
        }
        let suites = block(&mut b)?;
        if suites.len() < 4 || suites.len() % 4 != 0 {
            return Some(false);
        }
        b.split_off_first()?;
        let n = *b.split_off_first()? as usize;
        b.split_off(..n)?;
        block(&mut b)?;
        Some(n > 0 && b.is_empty())
    }
    let Ok(bytes) = BASE64_STANDARD.decode(text) else {
        return false;
    };
    let mut b = bytes.as_slice();
    if number(&mut b) != Some(b.len()) {
        return false;
    }
    let mut found = false;
    while !b.is_empty() {
        let Some(version) = number(&mut b) else {
            return false;
        };
        let Some(body) = block(&mut b) else {
            return false;
        };
        found |= version == 0xfe0d && public_name(body) == Some(true);
    }
    found
}
