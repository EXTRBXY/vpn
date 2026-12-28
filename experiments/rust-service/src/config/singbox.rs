use super::{ConfigError, LocalSocksUpstream, log_level, without_nulls};
use crate::connect::{ConnectRequest, Detour, DnsMode, RuleAction, TunStack};
use nothing_vpn_domain::routing as policy;
use nothing_vpn_protocol::Mode;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;

pub(super) fn render(
    r: &ConnectRequest,
    paths: &[PathBuf],
    ip_tags: &HashSet<String>,
    upstream: Option<&LocalSocksUpstream<'_>>,
) -> Result<Value, ConfigError> {
    let p = &r.profile;
    let use_tun = r.mode != Mode::Proxy;
    let full_tun = r.mode == Mode::Tun;
    let strict = r.tun.strict_route && r.mode != Mode::TunApps;
    let doh = matches!(r.dns.mode, DnsMode::Doh);
    let proxy_dns =
        r.mode != Mode::TunApps && (r.dns.detour == Detour::Proxy || full_tun && strict);
    let endpoint = policy::endpoint_domain(&p.host);
    let mut outbound = if let Some(s) = upstream {
        json!({"type":"socks","tag":"proxy","server":"127.0.0.1","server_port":s.port,"version":"5","username":s.username,"password":s.password})
    } else {
        let mut v = json!({"type":"vless","tag":"proxy","server":p.host,"server_port":p.port,"uuid":p.uuid,"flow":p.flow});
        match p.security.as_str() {
            "none" => {}
            "tls" | "reality" => {
                let name = p
                    .sni
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&p.host);
                let mut tls = json!({"enabled":true,"server_name":name,"alpn":(!p.alpn.is_empty()).then_some(&p.alpn)});
                if let Some(f) = p.fingerprint.as_ref().filter(|f| !f.trim().is_empty()) {
                    tls["utls"] = json!({"enabled":true,"fingerprint":f});
                }
                if p.security == "reality" {
                    tls["reality"] = json!({"enabled":true,"public_key":p.reality_public_key,"short_id":p.reality_short_id});
                }
                v["tls"] = tls;
            }
            _ => return Err(ConfigError::InvalidRequest),
        }
        match p.transport.as_str() {
            "tcp" => {}
            "ws" => {
                v["transport"] = json!({"type":"ws","path":p.ws_path.as_deref().unwrap_or("/")});
                if let Some(host) = p.ws_host.as_ref().filter(|s| !s.trim().is_empty()) {
                    v["transport"]["headers"] = json!({"Host":host});
                }
            }
            "grpc" => {
                v["transport"] = json!({"type":"grpc","service_name":p.grpc_service_name.as_deref().unwrap_or("default")})
            }
            _ => return Err(ConfigError::InvalidRequest),
        }
        if proxy_dns {
            v["domain_resolver"] = json!(policy::BOOTSTRAP_LOCAL);
        }
        v
    };
    without_nulls(&mut outbound);
    let mut rules = vec![json!({"action":"sniff"})];
    let inbound = if use_tun {
        if !policy::valid_tun_cidr(&r.tun.address_cidr) {
            return Err(ConfigError::InvalidRequest);
        }
        let (name, addresses) =
            policy::tun_identity(&r.tun.interface_name, &p.id, &r.tun.address_cidr)
                .ok_or(ConfigError::InvalidRequest)?;
        rules.push(json!({"protocol":"dns","action":"hijack-dns"}));
        rules.push(json!({"ip_cidr":addresses,"action":"reject","method":"drop"}));
        rules.push(json!({"ip_is_private":true,"action":"route","outbound":"direct"}));
        if let Some(host) = endpoint {
            rules.push(json!({"domain":[host],"action":"route","outbound":"direct"}));
        }
        if let Some(s) = upstream {
            rules.push(
                json!({"process_path":[s.process_path],"action":"route","outbound":"direct"}),
            );
            if let Some(cidr) = policy::endpoint_cidr(&p.host) {
                rules.push(json!({"ip_cidr":[cidr],"action":"route","outbound":"direct"}));
            }
        }
        // Целевой хост — Windows, независимо от ОС, на которой работает тест.
        let stack = match r.tun.stack {
            TunStack::Default | TunStack::System => "system",
            TunStack::Mixed => "mixed",
            TunStack::Gvisor => "gvisor",
        };
        json!({"type":"tun","tag":"tun-in","interface_name":name,"address":addresses,"mtu":r.tun.mtu,"auto_route":r.tun.auto_route,"strict_route":strict,"stack":stack})
    } else {
        json!({"type":"mixed","tag":"mixed-in","listen":"127.0.0.1","listen_port":r.local_mixed_port})
    };
    rules.push(json!({"protocol":"stun","action":"reject"}));
    let exceptions: Vec<_> = r.domain_exceptions.iter().filter(|x| x.enabled).collect();
    for x in &exceptions {
        rules.push(domain_rule(
            &x.domain,
            x.include_subdomains,
            json!({"action":"route","outbound":"direct"}),
        ));
    }
    if full_tun {
        rules.push(json!({"domain":policy::KNOWN_SECURE_DNS,"action":"route","outbound":"proxy"}));
    }
    let mut sets = Vec::new();
    let mut dns_tags = Vec::new();
    if paths.len() != r.rule_sets.len() {
        return Err(ConfigError::InvalidRuntime);
    }
    for (set, path) in r.rule_sets.iter().zip(paths) {
        let tag = set.tag.trim();
        let path = path.to_str().ok_or(ConfigError::InvalidRuntime)?;
        sets.push(json!({"type":"local","tag":tag,"path":path,"format":"binary"}));
        let target = match set.action {
            RuleAction::Direct => "direct",
            RuleAction::Block => "block",
        };
        rules.push(json!({"rule_set":[tag],"action":"route","outbound":target}));
        if target == "direct" && !ip_tags.contains(&tag.to_uppercase()) {
            dns_tags.push(tag);
        }
    }
    if full_tun {
        rules.push(json!({"protocol":"quic","action":"route","outbound":"proxy"}));
        rules.push(json!({"ip_version":6,"action":"route","outbound":"proxy"}));
    }
    if r.mode == Mode::TunApps {
        if r.tun_app_process_paths.is_empty() {
            return Err(ConfigError::InvalidRequest);
        }
        let names = policy::process_names(&r.tun_app_process_paths);
        rules.push(
            json!({"process_path":r.tun_app_process_paths,"action":"route","outbound":"proxy"}),
        );
        if !names.is_empty() {
            rules.push(json!({"process_name":names,"action":"route","outbound":"proxy"}));
        }
    }
    let mut route = json!({"final":if r.mode==Mode::TunApps {"direct"} else {"proxy"},"auto_detect_interface":use_tun,"rules":rules});
    if use_tun {
        route["default_domain_resolver"] = json!(policy::BOOTSTRAP_LOCAL);
    } else if doh {
        route["default_domain_resolver"] = json!("doh");
    }
    if !sets.is_empty() {
        route["rule_set"] = json!(sets);
    }
    let mut result = json!({"log":{"level":log_level(&r.log_level)},"inbounds":[inbound],"outbounds":[outbound,{"type":"direct","tag":"direct"},{"type":"block","tag":"block"}],"route":route});
    if use_tun || doh || !r.rule_sets.is_empty() || !exceptions.is_empty() {
        let tag = policy::BOOTSTRAP_LOCAL;
        let local = json!({"type":"local","tag":tag,"prefer_go":false});
        let mut servers = Vec::new();
        let mut dns_rules = Vec::new();
        if doh {
            if r.dns.doh_sni.is_empty() {
                return Err(ConfigError::InvalidRequest);
            }
            if use_tun || !dns_tags.is_empty() || !exceptions.is_empty() || proxy_dns {
                servers.push(local);
            }
            let server = if r.dns.doh_server.is_empty() {
                policy::DEFAULT_DOH_SERVER
            } else {
                &r.dns.doh_server
            };
            let mut https = json!({"type":"https","tag":"doh","server":server,"server_port":443,"path":r.dns.doh_path,"tls":{"enabled":true,"server_name":r.dns.doh_sni}});
            if proxy_dns {
                https["detour"] = json!("proxy");
            }
            servers.push(https);
            if use_tun && let Some(host) = endpoint {
                dns_rules.push(json!({"domain":[host],"server":tag}));
            }
            for x in exceptions {
                dns_rules.push(domain_rule(
                    &x.domain,
                    x.include_subdomains,
                    json!({"server":tag}),
                ));
            }
            for t in dns_tags {
                dns_rules.push(json!({"rule_set":[t],"server":tag}));
            }
        } else {
            servers.push(local);
            if let Some(host) = endpoint {
                dns_rules.push(json!({"domain":[host],"server":tag}));
            }
        }
        let mut dns = json!({"servers":servers,"final":if doh {"doh"} else {tag}});
        if doh || use_tun {
            dns["reverse_mapping"] = json!(use_tun);
        }
        if !doh || use_tun {
            dns["strategy"] = json!("ipv4_only");
        }
        if !dns_rules.is_empty() {
            dns["rules"] = json!(dns_rules);
        }
        result["dns"] = dns;
    }
    Ok(result)
}

fn domain_rule(domain: &str, suffix: bool, mut rule: Value) -> Value {
    rule[if suffix { "domain_suffix" } else { "domain" }] = json!([domain]);
    rule
}
