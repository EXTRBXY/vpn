//! Входной контракт v5. На стороне службы значения enum разбираются строго.
//! Запрос содержит секреты, поэтому у него нет Debug и он не попадает в текст ошибок.
use base64::{Engine as _, prelude::BASE64_STANDARD};
use nothing_vpn_domain::{self as policy, XhttpExtra};
use nothing_vpn_protocol::Mode;
use serde::{Deserialize, Deserializer, de::Error as _};
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectRequest {
    pub contract_version: i32,
    pub profile: EngineProfile,
    pub mode: Mode,
    pub log_level: LogLevel,
    pub local_mixed_port: i32,
    pub dns: Dns,
    pub tun: Tun,
    pub xmux: Multiplex,
    pub tun_app_process_paths: Vec<String>,
    pub domain_exceptions: Vec<DomainException>,
    pub rule_sets: Vec<RuleSet>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineProfile {
    pub id: String,
    pub uuid: String,
    pub host: String,
    pub port: i32,
    #[serde(rename = "type")]
    pub transport: String,
    pub security: String,
    pub encryption: String,
    pub ech_config_list: Option<String>,
    pub sni: Option<String>,
    pub alpn: Vec<String>,
    pub fingerprint: Option<String>,
    pub flow: Option<String>,
    pub reality_public_key: Option<String>,
    pub reality_short_id: Option<String>,
    pub ws_path: Option<String>,
    pub ws_host: Option<String>,
    pub grpc_service_name: Option<String>,
    pub engine: Engine,
    pub xhttp_path: Option<String>,
    pub xhttp_host: Option<String>,
    pub xhttp_mode: XhttpMode,
    pub xhttp_extra: Option<XhttpExtra>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Dns {
    pub mode: DnsMode,
    pub doh_server: String,
    pub doh_path: String,
    pub doh_sni: String,
    pub detour: Detour,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Tun {
    pub interface_name: String,
    pub address_cidr: String,
    pub mtu: i32,
    pub stack: TunStack,
    pub auto_route: bool,
    pub strict_route: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Multiplex {
    pub max_concurrency: String,
    pub max_connections: String,
    pub c_max_reuse_times: String,
    pub h_max_request_times: String,
    pub h_max_reusable_secs: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuleSet {
    pub tag: String,
    pub file_name: String,
    pub action: RuleAction,
    #[serde(deserialize_with = "rule_bytes")]
    pub content: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DomainException {
    pub domain: String,
    pub include_subdomains: bool,
    pub enabled: bool,
}

#[derive(Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub enum Engine {
    Auto,
    SingBox,
    Xray,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum XhttpMode {
    Auto,
    PacketUp,
    StreamUp,
    StreamOne,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
    Panic,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DnsMode {
    Doh,
    System,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Detour {
    Direct,
    Proxy,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunStack {
    #[serde(rename = "")]
    Default,
    System,
    Mixed,
    Gvisor,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleAction {
    Direct,
    Block,
}

fn rule_bytes<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let encoded = String::deserialize(d)?;
    // Проверяем границу и до выделения буфера, и после декодирования с учётом padding.
    if encoded.is_empty() || encoded.len() > policy::SINGLE_LIMIT.div_ceil(3) * 4 {
        return Err(D::Error::custom("Недопустимый размер .srs"));
    }
    let bytes = BASE64_STANDARD
        .decode(encoded)
        .map_err(|_| D::Error::custom("Неверное содержимое .srs"))?;
    if bytes.is_empty() || bytes.len() > policy::SINGLE_LIMIT {
        return Err(D::Error::custom("Недопустимый размер .srs"));
    }
    Ok(bytes)
}

impl EngineProfile {
    fn resolve(&self) -> Option<Engine> {
        let ech = self.ech_config_list.as_deref();
        if self.id.trim().is_empty()
            || self.host.trim().is_empty()
            || uuid::Uuid::parse_str(&self.uuid).is_err()
            || !(1..=65535).contains(&self.port)
            || !matches!(self.transport.as_str(), "tcp" | "ws" | "grpc" | "xhttp")
            || !matches!(self.security.as_str(), "tls" | "none" | "reality")
            || !policy::valid_security(&self.encryption, ech, &self.security)
            || !policy::valid_xhttp(
                self.xhttp_host.as_deref(),
                self.xhttp_path.as_deref(),
                self.xhttp_extra.as_ref(),
            )
        {
            return None;
        }
        if self.security == "reality"
            && [&self.reality_public_key, &self.reality_short_id, &self.sni]
                .iter()
                .any(|s| s.as_deref().is_none_or(|v| v.trim().is_empty()))
        {
            return None;
        }
        let xray_only = self.transport == "xhttp"
            || self.encryption != "none"
            || ech.is_some_and(policy::usable_ech);
        match self.engine {
            Engine::SingBox if xray_only => None,
            Engine::Auto if xray_only || self.security == "reality" => Some(Engine::Xray),
            Engine::Auto => Some(Engine::SingBox),
            engine => Some(engine),
        }
    }
}

impl ConnectRequest {
    pub(crate) fn validate(&mut self) -> Option<Engine> {
        let engine = self.profile.resolve()?;
        if self.mode == Mode::Proxy && !(1..=65535).contains(&self.local_mixed_port) {
            return None;
        }
        self.tun_app_process_paths = policy::normalize_paths(&self.tun_app_process_paths);
        if self.mode == Mode::TunApps {
            if self.tun_app_process_paths.is_empty() {
                return None;
            }
            self.dns.detour = Detour::Direct;
        }
        policy::normalize_dns(
            &mut self.dns.doh_server,
            &mut self.dns.doh_path,
            &mut self.dns.doh_sni,
        );
        policy::normalize_tun(
            &mut self.tun.interface_name,
            &mut self.tun.address_cidr,
            &mut self.tun.mtu,
        );
        let x = &mut self.xmux;
        policy::normalize_xmux(
            &mut x.max_concurrency,
            &mut x.max_connections,
            &mut x.c_max_reuse_times,
            &mut x.h_max_request_times,
            &mut x.h_max_reusable_secs,
        );
        if self.domain_exceptions.len() > policy::MAX_DOMAINS {
            return None;
        }
        let mut domains = HashSet::new();
        for entry in &mut self.domain_exceptions {
            entry.domain = policy::normalize_domain(&entry.domain)?;
            if !domains.insert(&entry.domain) {
                return None;
            }
        }
        let mut remaining = policy::TOTAL_LIMIT;
        let mut tags = HashSet::new();
        for rule in &self.rule_sets {
            remaining = remaining.checked_sub(rule.content.len())?;
            let tag = rule.tag.trim();
            if tag.is_empty()
                || !tags.insert(tag.to_uppercase())
                || !policy::valid_rule_name(&rule.file_name)
            {
                return None;
            }
        }
        Some(engine)
    }
}
