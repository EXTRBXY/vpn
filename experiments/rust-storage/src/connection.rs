use crate::{Error, Result, STATE, Store, file, model::*};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use nothing_vpn_protocol::CONTRACT_VERSION;
use serde::Serialize;
use std::{collections::HashSet, fs::File, io::Read, path::Path};

const SINGLE_LIMIT: usize = 8 * 1024 * 1024;
const TOTAL_LIMIT: usize = 16 * 1024 * 1024;

// Явный список полей EngineRequestMapper. Не отправляем службе названия, подписки и extraQuery.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectRequest<'a> {
    contract_version: i32,
    profile: EngineProfile<'a>,
    mode: Mode,
    log_level: LogLevel,
    local_mixed_port: i32,
    dns: Dns<'a>,
    tun: Tun<'a>,
    xmux: Multiplex<'a>,
    tun_app_process_paths: &'a [String],
    domain_exceptions: Vec<&'a DomainException>,
    rule_sets: Vec<WireRule<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EngineProfile<'a> {
    id: &'a str,
    uuid: &'a str,
    host: &'a str,
    port: i32,
    #[serde(rename = "type")]
    transport: &'a str,
    security: &'a str,
    encryption: &'a str,
    ech_config_list: Option<&'a str>,
    sni: Option<&'a str>,
    alpn: &'a [String],
    fingerprint: Option<&'a str>,
    flow: Option<&'a str>,
    reality_public_key: Option<&'a str>,
    reality_short_id: Option<&'a str>,
    ws_path: Option<&'a str>,
    ws_host: Option<&'a str>,
    grpc_service_name: Option<&'a str>,
    engine: Engine,
    xhttp_path: Option<&'a str>,
    xhttp_host: Option<&'a str>,
    xhttp_mode: XhttpMode,
    xhttp_extra: Option<&'a XhttpExtra>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Dns<'a> {
    mode: DnsMode,
    doh_server: &'a str,
    doh_path: &'a str,
    doh_sni: &'a str,
    detour: Detour,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Tun<'a> {
    interface_name: &'a str,
    address_cidr: &'a str,
    mtu: i32,
    stack: TunStack,
    auto_route: bool,
    strict_route: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Multiplex<'a> {
    max_concurrency: &'a str,
    max_connections: &'a str,
    c_max_reuse_times: &'a str,
    h_max_request_times: &'a str,
    h_max_reusable_secs: &'a str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireRule<'a> {
    tag: &'a str,
    file_name: &'a str,
    action: RuleAction,
    content: String,
}

pub(super) fn check_rules(root: &Path, entries: &[RuleSet]) -> Result<()> {
    rules(root, entries).map(drop)
}

fn rules<'a>(root: &Path, entries: &'a [RuleSet]) -> Result<Vec<WireRule<'a>>> {
    let mut remaining = TOTAL_LIMIT;
    let mut tags = HashSet::new();
    let mut result = Vec::new();
    let dir = root.join("rulesets");
    for r in entries.iter().filter(|r| r.enabled) {
        let name = r.file_name.as_str();
        let tag = r.tag.trim();
        if tag.is_empty()
            || !tags.insert(tag.to_uppercase())
            || name.trim() != name
            || name.contains("..")
            || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '\0'])
            || !name.to_ascii_lowercase().ends_with(".srs")
        {
            return Err(Error::Invalid("Проверьте имена и теги включённых правил."));
        }
        let missing = Error::Invalid("Не удалось прочитать файл правил .srs.");
        let path = dir.join(name);
        let meta = path.symlink_metadata().map_err(|_| missing)?;
        if !meta.is_file() || dir.symlink_metadata().map_err(|_| missing)?.is_symlink() {
            return Err(missing);
        }
        let limit = remaining.min(SINGLE_LIMIT);
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(|_| missing)?
            .take((limit + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| missing)?;
        if bytes.is_empty() || bytes.len() > limit {
            return Err(Error::Invalid(
                "Пустой файл или превышен лимит правил .srs.",
            ));
        }
        remaining -= bytes.len();
        result.push(WireRule {
            tag: &r.tag,
            file_name: name,
            action: r.action,
            content: BASE64_STANDARD.encode(bytes),
        });
    }
    Ok(result)
}

impl Store {
    pub fn connect_request<'a>(
        &self,
        p: &'a Profile,
        s: &'a mut AppState,
    ) -> Result<ConnectRequest<'a>> {
        s.normalize()?;
        if s.mode == Mode::TunApps && s.tun_app_process_paths.is_empty() {
            return Err(Error::Invalid("Для TUN приложений нужен список программ."));
        }
        if s.mode == Mode::Proxy && !(1..=65535).contains(&s.local_mixed_port) {
            return Err(Error::Invalid("Недопустимый порт прокси."));
        }
        Ok(ConnectRequest {
            contract_version: CONTRACT_VERSION,
            profile: EngineProfile {
                id: &p.id,
                uuid: &p.uuid,
                host: &p.host,
                port: p.port,
                transport: &p.transport,
                security: &p.security,
                encryption: &p.encryption,
                ech_config_list: p.query("ech"),
                sni: p.sni.as_deref(),
                alpn: &p.alpn,
                fingerprint: p.fingerprint.as_deref(),
                flow: p.flow.as_deref(),
                reality_public_key: p.reality_public_key.as_deref(),
                reality_short_id: p.reality_short_id.as_deref(),
                ws_path: p.ws_path.as_deref(),
                ws_host: p.ws_host.as_deref(),
                grpc_service_name: p.grpc_service_name.as_deref(),
                engine: p.engine,
                xhttp_path: p.xhttp_path.as_deref(),
                xhttp_host: p.xhttp_host.as_deref(),
                xhttp_mode: p.xhttp_mode,
                xhttp_extra: p.xhttp_extra.as_ref(),
            },
            mode: s.mode,
            log_level: s.sing_box_log_level,
            local_mixed_port: s.local_mixed_port,
            dns: Dns {
                mode: s.dns_mode,
                doh_server: &s.doh_server,
                doh_path: &s.doh_path,
                doh_sni: &s.doh_sni,
                detour: s.dns_detour,
            },
            tun: Tun {
                interface_name: &s.tun_interface_name,
                address_cidr: &s.tun_address_cidr,
                mtu: s.tun_mtu,
                stack: s.tun_stack,
                auto_route: s.tun_auto_route,
                strict_route: s.tun_strict_route,
            },
            xmux: Multiplex {
                max_concurrency: &s.xhttp_xmux_max_concurrency,
                max_connections: &s.xhttp_xmux_max_connections,
                c_max_reuse_times: &s.xhttp_xmux_c_max_reuse_times,
                h_max_request_times: &s.xhttp_xmux_h_max_request_times,
                h_max_reusable_secs: &s.xhttp_xmux_h_max_reusable_secs,
            },
            tun_app_process_paths: &s.tun_app_process_paths,
            domain_exceptions: s.domain_exceptions.iter().filter(|x| x.enabled).collect(),
            rule_sets: rules(&self.root, &s.user_rule_sets)?,
        })
    }

    // Эти операции не нормализуют посторонние настройки. Даже повреждённое исключение
    // домена не должно мешать восстановлению прокси.
    pub fn begin_session(&self, id: &str, previous: Option<ProxySnapshot>) -> Result<()> {
        let _lock = STATE.lock().map_err(|_| Error::Lock)?;
        let mut s: AppState = file::load_for_update(&self.root)?.value;
        if s.proxy_was_enabled_by_us {
            return Err(Error::Invalid("Сначала восстановите системный прокси."));
        }
        let selected = s
            .active_profile_id
            .as_ref()
            .or(s.disconnected_profile_id.as_ref());
        if s.profile_selection_required || selected.is_some_and(|x| !x.eq_ignore_ascii_case(id)) {
            return Err(Error::Superseded);
        }
        s.active_profile_id = Some(id.into());
        s.disconnected_profile_id = None;
        s.proxy_was_enabled_by_us = previous.is_some();
        s.previous_proxy_settings = previous;
        file::save(&self.root, &s)
    }

    pub fn finish_session(&self) -> Result<()> {
        let _lock = STATE.lock().map_err(|_| Error::Lock)?;
        let mut s: AppState = file::load_for_update(&self.root)?.value;
        if !s.proxy_was_enabled_by_us && s.active_profile_id.is_none() {
            return Ok(());
        }
        if let Some(id) = s
            .active_profile_id
            .take()
            .filter(|id| !id.is_empty() && !s.profile_selection_required)
        {
            s.disconnected_profile_id = Some(id);
        }
        s.proxy_was_enabled_by_us = false;
        s.previous_proxy_settings = None;
        file::save(&self.root, &s)
    }
}
