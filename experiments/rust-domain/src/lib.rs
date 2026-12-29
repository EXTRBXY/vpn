//! Общие политики клиента и службы без доступа к хранилищу пользователя.
pub mod routing;
mod vless;
use std::collections::HashSet;
use std::path::Path;
pub use vless::*;
pub const DEFAULT_INTERFACE: &str = "NothingVpn";
pub const DEFAULT_DOH_PATH: &str = "/dns-query";
pub const DEFAULT_MTU: i32 = 1500;
pub const DEFAULT_CONCURRENCY: &str = "16-32";
pub const DEFAULT_CONNECTIONS: &str = "0";
pub const DEFAULT_REUSE: &str = "0";
pub const DEFAULT_REQUESTS: &str = "600-900";
pub const DEFAULT_SECONDS: &str = "1800-3000";
pub const MAX_DOMAINS: usize = 500;
pub const SINGLE_LIMIT: usize = 8 * 1024 * 1024;
pub const TOTAL_LIMIT: usize = 16 * 1024 * 1024;

pub fn valid_rule_name(name: &str) -> bool {
    name.trim() == name
        && !name.contains("..")
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '\0'])
        && name.to_ascii_lowercase().ends_with(".srs")
}

pub fn normalize_dns(server: &mut String, path: &mut String, sni: &mut String) {
    *server = server.trim().into();
    *sni = sni.trim().into();
    *path = match path.trim() {
        "" => DEFAULT_DOH_PATH,
        path => path,
    }
    .into();
}
pub fn normalize_tun(interface: &mut String, address: &mut String, mtu: &mut i32) {
    let name = interface.trim();
    *interface = if name.is_empty() || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
    {
        DEFAULT_INTERFACE.into()
    } else {
        truncate_utf16(name, 64)
    };
    let cidr = address.trim();
    *address = if cidr.is_empty() || cidr.eq_ignore_ascii_case("auto") || cidr == "172.19.0.1/30" {
        "auto".into()
    } else {
        cidr.into()
    };
    *mtu = match *mtu {
        ..=0 | 9000 => DEFAULT_MTU,
        mtu => mtu.clamp(576, 9000),
    };
}
pub fn normalize_paths(paths: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    paths
        .iter()
        .filter_map(|s| normalize_path(s))
        .filter(|s| seen.insert(s.to_uppercase()))
        .collect()
}
pub fn normalize_xmux(
    max_concurrency: &mut String,
    max_connections: &mut String,
    c_max_reuse_times: &mut String,
    h_max_request_times: &mut String,
    h_max_reusable_secs: &mut String,
) {
    for (range, fallback) in [
        (&mut *max_concurrency, DEFAULT_CONCURRENCY),
        (&mut *max_connections, DEFAULT_CONNECTIONS),
        (c_max_reuse_times, DEFAULT_REUSE),
        (h_max_request_times, DEFAULT_REQUESTS),
        (h_max_reusable_secs, DEFAULT_SECONDS),
    ] {
        let value = range.trim();
        *range = if valid_range(value) { value } else { fallback }.into();
    }
    let nonzero = |v: &str| !matches!(v, "0" | "0-0");
    if nonzero(max_concurrency) && nonzero(max_connections) {
        *max_connections = DEFAULT_CONNECTIONS.into();
    }
}

pub fn truncate_utf16(input: &str, mut remaining: usize) -> String {
    input
        .chars()
        .take_while(|c| {
            if c.len_utf16() > remaining {
                return false;
            }
            remaining -= c.len_utf16();
            true
        })
        .collect()
}

pub fn normalize_path(input: &str) -> Option<String> {
    let path = Path::new(input.trim().trim_matches('"'));
    if !path.is_absolute() || !path.extension()?.eq_ignore_ascii_case("exe") {
        return None;
    }
    std::path::absolute(path)
        .ok()?
        .into_os_string()
        .into_string()
        .ok()
}

pub fn valid_range(range: &str) -> bool {
    let number = |s: &str| {
        if s.len() > 9 || !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse::<u32>().ok()
    };
    match range.split_once('-') {
        Some((a, b)) => matches!((number(a),number(b)), (Some(low),Some(high)) if low <= high),
        None => number(range).is_some(),
    }
}

pub fn normalize_domain(input: &str) -> Option<String> {
    let raw = input.trim();
    let raw = raw.strip_suffix('.').unwrap_or(raw);
    if raw.encode_utf16().count() > 253 {
        return None;
    }
    let domain = idna::domain_to_ascii(raw).ok()?.to_ascii_lowercase();
    if domain.len() > 253
        || !domain.contains('.')
        || is_ipv4(&domain)
        || domain.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || label
                    .bytes()
                    .any(|c| !c.is_ascii_alphanumeric() && c != b'-')
        })
    {
        return None;
    }
    Some(domain)
}

// IPAddress.TryParse также допускает короткие и недесятичные формы IPv4.
fn is_ipv4(domain: &str) -> bool {
    let parts: Vec<_> = domain.split('.').collect();
    if parts.len() > 4 {
        return false;
    }
    parts.iter().enumerate().all(|(i, part)| {
        let (digits, radix) = match part.strip_prefix("0x") {
            Some(hex) => (hex, 16),
            None if part.starts_with('0') => (*part, 8),
            None => (*part, 10),
        };
        let bits = if i + 1 == parts.len() { 32 - i * 8 } else { 8 };
        u64::from_str_radix(digits, radix).is_ok_and(|val| val < 1u64 << bits)
    })
}
