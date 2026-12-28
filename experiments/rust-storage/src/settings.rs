use crate::{Error, Result, model::*};
use std::collections::HashSet;
use std::path::Path;

pub(crate) const BUILTINS: [(&str, &str, &str, &str, RuleAction); 3] = [
    (
        "sing-geosite:category-ru",
        "Geosite: категория RU",
        "geosite-category-ru.srs",
        "geosite-category-ru",
        RuleAction::Direct,
    ),
    (
        "sing-geosite:category-ru-ads",
        "Geosite: категория RU — реклама",
        "geosite-category-ru@ads.srs",
        "geosite-category-ru-ads",
        RuleAction::Block,
    ),
    (
        "sing-geoip:ru",
        "GeoIP: RU",
        "geoip-ru.srs",
        "geoip-ru",
        RuleAction::Direct,
    ),
];

impl AppState {
    pub(crate) fn ensure_builtins(&mut self) {
        let rules = &mut self.user_rule_sets;
        for (id, name, file, tag, action) in BUILTINS {
            if rules.iter().any(|r| r.builtin_id.as_deref() == Some(id)) {
                continue;
            }
            let at = rules
                .iter()
                .position(|r| r.builtin_id.as_deref().unwrap_or("").trim().is_empty())
                .unwrap_or(rules.len());
            rules.insert(
                at,
                RuleSet {
                    builtin_id: Some(id.into()),
                    name: name.into(),
                    file_name: file.into(),
                    tag: tag.into(),
                    action,
                    enabled: false,
                    ..Default::default()
                },
            );
        }
    }

    pub(crate) fn normalize(&mut self) -> Result<()> {
        if self.domain_exceptions.len() > 500 {
            return Err(Error::InvalidDomain);
        }
        let mut domains = HashSet::new();
        for entry in &mut self.domain_exceptions {
            entry.domain = normalize_domain(&entry.domain)?;
            if !domains.insert(&entry.domain) {
                return Err(Error::InvalidDomain);
            }
        }

        if self.mode == Mode::TunApps {
            self.dns_detour = Detour::Direct;
        }
        self.doh_server = self.doh_server.trim().into();
        self.doh_sni = self.doh_sni.trim().into();
        self.doh_path = match self.doh_path.trim() {
            "" => DEFAULT_DOH_PATH,
            path => path,
        }
        .into();
        if !(1..=720).contains(&self.builtin_rule_sets_update_interval_hours) {
            self.builtin_rule_sets_update_interval_hours = DEFAULT_INTERVAL;
        }

        let name = self.tun_interface_name.trim();
        self.tun_interface_name =
            if name.is_empty() || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
                DEFAULT_INTERFACE.into()
            } else {
                truncate_utf16(name, 64)
            };
        let cidr = self.tun_address_cidr.trim();
        self.tun_address_cidr =
            if cidr.is_empty() || cidr.eq_ignore_ascii_case("auto") || cidr == "172.19.0.1/30" {
                "auto".into()
            } else {
                cidr.into()
            };
        self.tun_mtu = match self.tun_mtu {
            ..=0 | 9000 => DEFAULT_MTU,
            mtu => mtu.clamp(576, 9000),
        };
        let mut seen = HashSet::new();
        self.tun_app_process_paths = self
            .tun_app_process_paths
            .iter()
            .filter_map(|s| normalize_path(s))
            .filter(|s| seen.insert(s.to_uppercase()))
            .collect();

        let value = self.proxy_override.trim();
        self.proxy_override = if value.is_empty() || value.chars().any(|c| c < ' ' && c != '\t') {
            DEFAULT_OVERRIDE.into()
        } else {
            truncate_utf16(value, 2048)
        };

        for (range, fallback) in [
            (&mut self.xhttp_xmux_max_concurrency, DEFAULT_CONCURRENCY),
            (&mut self.xhttp_xmux_max_connections, DEFAULT_CONNECTIONS),
            (&mut self.xhttp_xmux_c_max_reuse_times, DEFAULT_REUSE),
            (&mut self.xhttp_xmux_h_max_request_times, DEFAULT_REQUESTS),
            (&mut self.xhttp_xmux_h_max_reusable_secs, DEFAULT_SECONDS),
        ] {
            let value = range.trim();
            *range = if valid_range(value) { value } else { fallback }.into();
        }
        let nonzero = |v: &str| !matches!(v, "0" | "0-0");
        if nonzero(&self.xhttp_xmux_max_concurrency) && nonzero(&self.xhttp_xmux_max_connections) {
            self.xhttp_xmux_max_connections = DEFAULT_CONNECTIONS.into();
        }
        Ok(())
    }
}

fn truncate_utf16(input: &str, mut remaining: usize) -> String {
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

pub(crate) fn normalize_path(input: &str) -> Option<String> {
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

pub(crate) fn valid_range(range: &str) -> bool {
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

fn normalize_domain(input: &str) -> Result<String> {
    let raw = input.trim();
    let raw = raw.strip_suffix('.').unwrap_or(raw);
    if raw.encode_utf16().count() > 253 {
        return Err(Error::InvalidDomain);
    }
    let domain = idna::domain_to_ascii(raw)
        .map_err(|_| Error::InvalidDomain)?
        .to_ascii_lowercase();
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
        return Err(Error::InvalidDomain);
    }
    Ok(domain)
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
