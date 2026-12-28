use indexmap::IndexMap;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

// Пропущенное поле получает Default модели. Неверное значение получает fallback политики.
macro_rules! setting {
    ($name:ident, $default:ident, $fallback:ident, $($variant:ident => $text:literal $(| $alias:literal)*),+) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum $name { $($variant),+ }

        impl Default for $name {
            fn default() -> Self { Self::$default }
        }

        impl $name {
            pub fn value(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.value())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self,D::Error> {
                let input = serde_json::Value::deserialize(d)?;
                Ok(match input.as_str().unwrap_or_default().trim().to_ascii_lowercase().as_str() {
                    $($text $(| $alias)* => Self::$variant,)+
                    _ => Self::$fallback
                })
            }
        }
    }
}

setting!(Mode, Proxy, Proxy, Proxy => "proxy", Tun => "tun", TunApps => "tun_apps");
setting!(DnsMode, Doh, Doh, Doh => "doh", System => "system");
setting!(Detour, Direct, Direct, Direct => "direct", Proxy => "proxy");
setting!(TunStack, Default, Default, Default => "", System => "system", Mixed => "mixed", Gvisor => "gvisor");
setting!(CloseBehavior, Tray, Tray, Tray => "tray", Exit => "exit");
setting!(LogLevel, Warn, Info, Trace => "trace", Debug => "debug", Info => "info", Warn => "warn" | "warning", Error => "error", Fatal => "fatal", Panic => "panic");
setting!(RuleAction, Direct, Direct, Direct => "direct", Block => "block");
setting!(Engine, Auto, Auto, Auto => "auto", SingBox => "sing-box", Xray => "xray");
setting!(XhttpMode, Auto, Auto, Auto => "auto", PacketUp => "packet-up", StreamUp => "stream-up", StreamOne => "stream-one");

// Сохраняем исходную точность до 100 нс и смещение DateTimeOffset.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Timestamp(String);

impl TryFrom<String> for Timestamp {
    type Error = &'static str;
    fn try_from(raw: String) -> Result<Self, Self::Error> {
        use chrono::{DateTime, Datelike};
        let invalid = "Некорректная дата";
        let time = DateTime::parse_from_rfc3339(&raw).map_err(|_| invalid)?;
        if !(1..=9999).contains(&time.year())
            || !(1..=9999).contains(&time.naive_utc().year())
            || time.offset().local_minus_utc().abs() > 14 * 3600
            || time.timestamp_subsec_nanos() >= 1_000_000_000
        {
            return Err(invalid);
        }
        Ok(Self(raw))
    }
}

impl Timestamp {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ProxySnapshot {
    pub proxy_enable: bool,
    pub proxy_server: Option<String>,
    pub proxy_override: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct DomainException {
    pub domain: String,
    pub include_subdomains: bool,
    pub enabled: bool,
}

impl Default for DomainException {
    fn default() -> Self {
        Self {
            domain: String::new(),
            include_subdomains: true,
            enabled: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct RuleSet {
    pub tag: String,
    pub name: String,
    pub file_name: String,
    pub enabled: bool,
    pub action: RuleAction,
    pub builtin_id: Option<String>,
    pub remote_etag: Option<String>,
    pub last_downloaded_utc: Option<Timestamp>,
}

impl Default for RuleSet {
    fn default() -> Self {
        Self {
            tag: String::new(),
            name: String::new(),
            file_name: String::new(),
            enabled: true,
            action: RuleAction::Direct,
            builtin_id: None,
            remote_etag: None,
            last_downloaded_utc: None,
        }
    }
}

pub(crate) const DEFAULT_OVERRIDE: &str = "localhost;127.*;10.*;192.168.*;172.16.*";
pub(crate) const DEFAULT_INTERFACE: &str = "NothingVpn";
pub(crate) const DEFAULT_DOH_PATH: &str = "/dns-query";
pub(crate) const DEFAULT_MTU: i32 = 1500;
pub(crate) const DEFAULT_INTERVAL: i32 = 24;
pub(crate) const DEFAULT_CONCURRENCY: &str = "16-32";
pub(crate) const DEFAULT_CONNECTIONS: &str = "0";
pub(crate) const DEFAULT_REUSE: &str = "0";
pub(crate) const DEFAULT_REQUESTS: &str = "600-900";
pub(crate) const DEFAULT_SECONDS: &str = "1800-3000";

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct AppState {
    pub active_profile_id: Option<String>,
    pub disconnected_profile_id: Option<String>,
    pub profile_selection_required: bool,
    pub mode: Mode,
    pub tun_app_process_paths: Vec<String>,
    pub domain_exceptions: Vec<DomainException>,
    pub user_rule_sets: Vec<RuleSet>,
    pub builtin_rule_sets_auto_update: bool,
    pub builtin_rule_sets_update_interval_hours: i32,
    pub builtin_rule_sets_last_auto_update_utc: Option<Timestamp>,
    pub local_mixed_port: i32,
    pub proxy_was_enabled_by_us: bool,
    pub previous_proxy_settings: Option<ProxySnapshot>,
    pub proxy_override: String,
    pub tun_interface_name: String,
    pub tun_address_cidr: String,
    pub tun_mtu: i32,
    pub tun_stack: TunStack,
    pub tun_auto_route: bool,
    pub tun_strict_route: bool,
    pub dns_mode: DnsMode,
    pub doh_server: String,
    pub doh_path: String,
    pub doh_sni: String,
    pub dns_detour: Detour,
    pub xhttp_xmux_max_concurrency: String,
    pub xhttp_xmux_max_connections: String,
    pub xhttp_xmux_c_max_reuse_times: String,
    pub xhttp_xmux_h_max_request_times: String,
    pub xhttp_xmux_h_max_reusable_secs: String,
    pub debug_logs: bool,
    pub sing_box_log_level: LogLevel,
    pub close_behavior: CloseBehavior,
    pub update_dismissed_modal_for_tag: Option<String>,
    pub last_recorded_app_semver: Option<String>,
    pub update_last_check_utc: Option<Timestamp>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            active_profile_id: None,
            disconnected_profile_id: None,
            profile_selection_required: false,
            mode: Mode::default(),
            tun_app_process_paths: vec![],
            domain_exceptions: vec![],
            user_rule_sets: vec![],
            builtin_rule_sets_auto_update: true,
            builtin_rule_sets_update_interval_hours: DEFAULT_INTERVAL,
            builtin_rule_sets_last_auto_update_utc: None,
            local_mixed_port: 1080,
            proxy_was_enabled_by_us: false,
            previous_proxy_settings: None,
            proxy_override: DEFAULT_OVERRIDE.into(),
            tun_interface_name: DEFAULT_INTERFACE.into(),
            tun_address_cidr: "auto".into(),
            tun_mtu: DEFAULT_MTU,
            tun_stack: TunStack::default(),
            tun_auto_route: true,
            tun_strict_route: true,
            dns_mode: DnsMode::default(),
            doh_server: "8.8.8.8".into(),
            doh_path: DEFAULT_DOH_PATH.into(),
            doh_sni: "dns.google".into(),
            dns_detour: Detour::default(),
            xhttp_xmux_max_concurrency: DEFAULT_CONCURRENCY.into(),
            xhttp_xmux_max_connections: DEFAULT_CONNECTIONS.into(),
            xhttp_xmux_c_max_reuse_times: DEFAULT_REUSE.into(),
            xhttp_xmux_h_max_request_times: DEFAULT_REQUESTS.into(),
            xhttp_xmux_h_max_reusable_secs: DEFAULT_SECONDS.into(),
            debug_logs: false,
            sing_box_log_level: LogLevel::default(),
            close_behavior: CloseBehavior::default(),
            update_dismissed_modal_for_tag: None,
            last_recorded_app_semver: None,
            update_last_check_utc: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub subscription_id: Option<String>,
    pub name: String,
    pub uuid: String,
    pub host: String,
    pub port: i32,
    pub engine: Engine,
    #[serde(rename = "type")]
    pub transport: String,
    pub security: String,
    pub encryption: String,
    pub sni: Option<String>,
    pub alpn: Vec<String>,
    pub fingerprint: Option<String>,
    pub flow: Option<String>,
    pub reality_public_key: Option<String>,
    pub reality_short_id: Option<String>,
    pub ws_path: Option<String>,
    pub ws_host: Option<String>,
    pub grpc_service_name: Option<String>,
    pub xhttp_path: Option<String>,
    pub xhttp_host: Option<String>,
    pub xhttp_mode: XhttpMode,
    pub xhttp_extra: Option<XhttpExtra>,
    pub extra_query: IndexMap<String, String>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: String::new(),
            subscription_id: None,
            name: String::new(),
            uuid: String::new(),
            host: String::new(),
            port: 443,
            engine: Engine::default(),
            transport: "tcp".into(),
            security: "tls".into(),
            encryption: "none".into(),
            sni: None,
            alpn: vec![],
            fingerprint: None,
            flow: None,
            reality_public_key: None,
            reality_short_id: None,
            ws_path: None,
            ws_host: None,
            grpc_service_name: None,
            xhttp_path: None,
            xhttp_host: None,
            xhttp_mode: XhttpMode::default(),
            xhttp_extra: None,
            extra_query: IndexMap::new(),
        }
    }
}

impl Profile {
    pub fn query(&self, name: &str) -> Option<&str> {
        self.extra_query
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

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
