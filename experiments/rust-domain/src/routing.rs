//! Политики конфигурации, не зависящие от хоста службы.
use std::net::IpAddr;

pub const BOOTSTRAP_LOCAL: &str = "bootstrap-local";
pub const DEFAULT_DOH_SERVER: &str = "8.8.8.8";
pub const KNOWN_SECURE_DNS: &[&str] = &[
    "dns.google",
    "dns.google.com",
    "cloudflare-dns.com",
    "security.cloudflare-dns.com",
    "chrome.cloudflare-dns.com",
    "mozilla.cloudflare-dns.com",
    "dns.quad9.net",
    "dns11.quad9.net",
    "he.dns.opendns.com",
    "doh.opendns.com",
    "dns.nextdns.io",
    "dns.adguard.com",
    "unfiltered.adguard-dns.com",
    "family.adguard-dns.com",
];

/// Совместимость с System.Net.IPAddress, включая короткие формы IPv4.
fn endpoint_ip(host: &str) -> Option<IpAddr> {
    if let Ok(ip) = host.parse() {
        return Some(ip);
    }
    let parts: Vec<_> = host.split('.').collect();
    if parts.len() > 4 {
        return None;
    }
    let mut address = 0u32;
    for (i, part) in parts.iter().enumerate() {
        let (digits, radix) = match part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            Some(hex) => (hex, 16),
            None if part.starts_with('0') => (*part, 8),
            None => (*part, 10),
        };
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
            return None;
        }
        let number = u64::from_str_radix(digits, radix).ok()?;
        let bits = if i + 1 == parts.len() { 32 - 8 * i } else { 8 };
        if number >= 1u64 << bits {
            return None;
        }
        address = address.checked_shl(bits as u32).unwrap_or(0) | number as u32;
    }
    Some(IpAddr::V4(address.into()))
}

pub fn endpoint_domain(host: &str) -> Option<&str> {
    let host = host.trim();
    (!host.is_empty() && endpoint_ip(host.trim_start_matches('[').trim_end_matches(']')).is_none())
        .then_some(host)
}

pub fn endpoint_cidr(host: &str) -> Option<String> {
    let ip = endpoint_ip(host.trim().trim_start_matches('[').trim_end_matches(']'))?;
    Some(format!("{ip}/{}", if ip.is_ipv4() { 32 } else { 128 }))
}

pub fn valid_tun_cidr(cidr: &str) -> bool {
    if cidr == "auto" {
        return true;
    }
    let Some((address, prefix)) = cidr.split_once('/') else {
        return false;
    };
    endpoint_ip(address).is_some_and(|ip| ip.is_ipv4())
        && prefix
            .trim()
            .parse::<i32>()
            .is_ok_and(|n| (1..=32).contains(&n))
}

/// Формула StableId -> имя/адреса TUN является внешним контрактом .NET.
pub fn tun_identity(base: &str, profile_id: &str, cidr: &str) -> Option<(String, [String; 2])> {
    let prefix = String::from_utf16(&profile_id.encode_utf16().take(6).collect::<Vec<_>>()).ok()?;
    let hash = profile_id
        .encode_utf16()
        .fold(0i32, |n, c| n.wrapping_mul(31).wrapping_add(i32::from(c)));
    // Math.Abs(Int32.MinValue) в эталоне не даёт конфиг.
    let hash = hash.checked_abs()? as u32;
    let block = hash % 32768;
    let v4 = if cidr == "auto" {
        format!(
            "198.18.{}.{}/30",
            (block >> 6) & 0xFF,
            (block & 0x3F) * 4 + 1
        )
    } else {
        cidr.to_owned()
    };
    let v6 = format!("fdfe:dcba:9876:{:04x}::1/126", hash % 0xFFFF);
    Some((format!("{base}-{prefix}"), [v4, v6]))
}

/// Имена процессов Windows, порядок первого появления сохранён.
pub fn process_names(paths: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    paths
        .iter()
        .filter_map(|p| p.rsplit(['\\', '/']).next())
        .filter(|s| !s.trim().is_empty() && seen.insert(s.to_uppercase()))
        .map(str::to_owned)
        .collect()
}
