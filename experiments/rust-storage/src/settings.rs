use crate::{Error, Result, model::*};
use nothing_vpn_domain::{
    MAX_DOMAINS, normalize_dns, normalize_domain, normalize_paths, normalize_tun, normalize_xmux,
    truncate_utf16,
};
pub use nothing_vpn_domain::{normalize_path, valid_range};
use std::collections::HashSet;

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
        if self.domain_exceptions.len() > MAX_DOMAINS {
            return Err(Error::InvalidDomain);
        }
        let mut domains = HashSet::new();
        for entry in &mut self.domain_exceptions {
            entry.domain = normalize_domain(&entry.domain).ok_or(Error::InvalidDomain)?;
            if !domains.insert(&entry.domain) {
                return Err(Error::InvalidDomain);
            }
        }

        if self.mode == Mode::TunApps {
            self.dns_detour = Detour::Direct;
        }
        normalize_dns(&mut self.doh_server, &mut self.doh_path, &mut self.doh_sni);
        if !(1..=720).contains(&self.builtin_rule_sets_update_interval_hours) {
            self.builtin_rule_sets_update_interval_hours = DEFAULT_INTERVAL;
        }

        normalize_tun(
            &mut self.tun_interface_name,
            &mut self.tun_address_cidr,
            &mut self.tun_mtu,
        );
        self.tun_app_process_paths = normalize_paths(&self.tun_app_process_paths);

        let value = self.proxy_override.trim();
        self.proxy_override = if value.is_empty() || value.chars().any(|c| c < ' ' && c != '\t') {
            DEFAULT_OVERRIDE.into()
        } else {
            truncate_utf16(value, 2048)
        };

        normalize_xmux(
            &mut self.xhttp_xmux_max_concurrency,
            &mut self.xhttp_xmux_max_connections,
            &mut self.xhttp_xmux_c_max_reuse_times,
            &mut self.xhttp_xmux_h_max_request_times,
            &mut self.xhttp_xmux_h_max_reusable_secs,
        );
        Ok(())
    }
}
