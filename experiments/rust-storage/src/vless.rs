use crate::{Engine, Error, Profile, Result, XhttpExtra, XhttpMode, Xmux};
use indexmap::IndexMap;
use nothing_vpn_domain::{usable_ech, valid_security, valid_xhttp};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde_json::Value;
use url::Url;

const BAD: Error = Error::Invalid("Проверьте ссылку VLESS, UUID, адрес и порт.");
const EXTRA: Error = Error::Invalid("Недопустимый или неподдерживаемый параметр XHTTP.");
const SECURITY: Error = Error::Invalid("Проверьте параметры защиты VLESS.");
const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub(crate) fn label(raw: &str) -> String {
    let mut remaining = 64;
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take_while(|c| {
            if c.len_utf16() > remaining {
                return false;
            }
            remaining -= c.len_utf16();
            true
        })
        .collect()
}

fn decode(s: &str) -> Result<String> {
    let text = percent_decode_str(s).decode_utf8().map_err(|_| BAD)?;
    if text.contains('\0') {
        return Err(BAD);
    }
    Ok(text.into_owned())
}

fn clean(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

impl Profile {
    pub fn from_vless(link: &str) -> Result<Self> {
        let link = link.trim();
        if link.chars().any(char::is_control) {
            return Err(BAD);
        }
        let uri = Url::parse(link).map_err(|_| BAD)?;
        if uri.scheme() != "vless" || uri.password().is_some() {
            return Err(BAD);
        }
        let uuid = uuid::Uuid::parse_str(uri.username())
            .map_err(|_| BAD)?
            .to_string();
        let host = decode(uri.host_str().ok_or(BAD)?)?.to_lowercase();
        if host.is_empty()
            || host
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || "/?#@\\%".contains(c))
            || (host.contains(':')
                && host.parse::<std::net::Ipv6Addr>().is_err()
                && !host
                    .strip_prefix('[')
                    .and_then(|v| v.strip_suffix(']'))
                    .is_some_and(|s| s.parse::<std::net::Ipv6Addr>().is_ok()))
        {
            return Err(BAD);
        }
        let port = uri.port().filter(|&p| p != 0).ok_or(BAD)? as i32;
        let name = match uri.fragment().filter(|s| !s.is_empty()) {
            Some(fragment) => decode(fragment.trim_start_matches('#'))?,
            None => format!("{host}:{port}"),
        };
        // Не используем form_urlencoded: символ + в ключе Base64 должен остаться плюсом.
        let mut query = IndexMap::new();
        for pair in uri
            .query()
            .unwrap_or("")
            .trim_start_matches('?')
            .split('&')
            .filter(|s| !s.is_empty())
        {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let key = decode(key)?;
            query.insert(key.to_ascii_lowercase(), (key, decode(value)?));
        }
        let mut take = |key: &str| query.shift_remove(key).map(|(_, value)| value);
        let mut transport = take("type")
            .unwrap_or("tcp".into())
            .trim()
            .to_ascii_lowercase();
        if transport == "splithttp" {
            transport = "xhttp".into();
        }
        if !matches!(transport.as_str(), "tcp" | "ws" | "grpc" | "xhttp") {
            return Err(Error::Invalid("Поддерживаются TCP, WS, gRPC и XHTTP."));
        }
        let security = take("security")
            .unwrap_or("tls".into())
            .trim()
            .to_ascii_lowercase();
        let mut encryption = take("encryption")
            .unwrap_or("none".into())
            .trim()
            .to_string();
        if encryption.eq_ignore_ascii_case("none") {
            encryption = "none".into();
        }
        let mut profile = Profile {
            uuid,
            host,
            port,
            name: label(&name),
            transport,
            security,
            encryption,
            sni: clean(take("sni").or(take("servername"))),
            flow: clean(take("flow")),
            fingerprint: clean(take("fp")),
            reality_public_key: take("pbk"),
            reality_short_id: take("sid"),
            alpn: take("alpn")
                .unwrap_or_default()
                .split([',', ';'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect(),
            grpc_service_name: take("servicename"),
            ..Default::default()
        };
        if profile.name.is_empty() {
            profile.name = "Unnamed".into();
        }
        if profile.transport == "xhttp" {
            profile.flow = None;
            profile.xhttp_path = take("path");
            profile.xhttp_host = take("host");
            let (mut extra, inner_mode) = parse_extra(take("extra"))?;
            let mode = take("mode").map(|v| parse_mode(&v)).transpose()?;
            if mode.is_some() && inner_mode.is_some() && mode != inner_mode {
                return Err(EXTRA);
            }
            profile.xhttp_mode = mode.or(inner_mode).unwrap_or_default();
            if let Some(padding) = take("x_padding_bytes") {
                let field = &mut extra.get_or_insert_default().x_padding_bytes;
                if field.as_ref().is_some_and(|s| s != &padding) {
                    return Err(EXTRA);
                }
                *field = Some(padding);
            }
            profile.xhttp_extra = extra;
            if !valid_xhttp(
                profile.xhttp_host.as_deref(),
                profile.xhttp_path.as_deref(),
                profile.xhttp_extra.as_ref(),
            ) {
                return Err(EXTRA);
            }
        } else {
            profile.ws_path = take("path");
            profile.ws_host = take("host");
        }
        profile.extra_query = query.into_values().collect();
        profile.validate_security()?;
        profile.id = profile.stable_id()?;
        Ok(profile)
    }

    fn validate_security(&self) -> Result<()> {
        if !matches!(self.security.as_str(), "none" | "tls" | "reality") {
            return Err(SECURITY);
        }
        if self.security == "reality"
            && [&self.reality_public_key, &self.reality_short_id, &self.sni]
                .iter()
                .any(|s| s.as_deref().is_none_or(|v| v.trim().is_empty()))
        {
            return Err(Error::Invalid("Для REALITY укажите pbk, sid и sni."));
        }
        if !valid_security(&self.encryption, self.query("ech"), &self.security) {
            return Err(SECURITY);
        }
        Ok(())
    }

    pub fn set_engine(&mut self, engine: Engine) -> Result<()> {
        if engine == Engine::SingBox
            && (self.transport == "xhttp"
                || self.encryption != "none"
                || self.query("ech").is_some_and(usable_ech))
        {
            return Err(Error::Invalid(
                "Этот профиль требует Xray. Выберите «Авто» или Xray.",
            ));
        }
        self.engine = engine;
        Ok(())
    }

    pub fn to_vless(&self) -> Result<String> {
        let mut query = IndexMap::<String, String>::new();
        let mut add = |name: &str, value: Option<&str>| {
            if let Some(text) = value.filter(|s| !s.is_empty()) {
                query.insert(name.into(), text.into());
            }
        };
        add("type", Some(&self.transport));
        add("security", Some(&self.security));
        add("encryption", Some(&self.encryption));
        add("sni", self.sni.as_deref());
        add("alpn", Some(&self.alpn.join(",")));
        add("fp", self.fingerprint.as_deref());
        add("flow", self.flow.as_deref());
        add("pbk", self.reality_public_key.as_deref());
        add("sid", self.reality_short_id.as_deref());
        add("serviceName", self.grpc_service_name.as_deref());
        if self.transport == "xhttp" {
            add("path", self.xhttp_path.as_deref());
            add("host", self.xhttp_host.as_deref());
            add("mode", Some(self.xhttp_mode.value()));
            if let Some(extra) = &self.xhttp_extra {
                let mut value = serde_json::to_value(extra).map_err(|_| EXTRA)?;
                if let Some(xmux) = value.get_mut("xmux").and_then(Value::as_object_mut) {
                    xmux.retain(|_, v| !v.is_null());
                }
                if let Some(fields) = value.as_object_mut() {
                    fields.retain(|_, v| !v.is_null());
                }
                add("extra", Some(&value.to_string()));
            }
        } else {
            add("path", self.ws_path.as_deref());
            add("host", self.ws_host.as_deref());
        }
        for (k, v) in &self.extra_query {
            if !k.trim().is_empty() && !query.keys().any(|s| s.eq_ignore_ascii_case(k)) {
                query.insert(k.clone(), v.clone());
            }
        }
        query.sort_by_cached_key(|k, _| k.to_ascii_lowercase());
        let esc = |v: &str| utf8_percent_encode(v, ESCAPE).to_string();
        let q = query
            .iter()
            .map(|(k, v)| format!("{}={}", esc(k), esc(v)))
            .collect::<Vec<_>>()
            .join("&");
        let host = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        Ok(format!(
            "vless://{}@{}:{}?{}#{}",
            self.uuid,
            host,
            self.port,
            q,
            esc(&self.name)
        ))
    }
}

fn parse_mode(mode: &str) -> Result<XhttpMode> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "" | "auto" => Ok(XhttpMode::Auto),
        "packet-up" => Ok(XhttpMode::PacketUp),
        "stream-up" => Ok(XhttpMode::StreamUp),
        "stream-one" => Ok(XhttpMode::StreamOne),
        _ => Err(EXTRA),
    }
}

fn known_fields(raw: Value, template: Value) -> Result<Value> {
    let mut result = serde_json::Map::new();
    let fields = template.as_object().ok_or(EXTRA)?;
    for (name, v) in raw.as_object().ok_or(EXTRA)? {
        let key = fields
            .keys()
            .find(|k| k.eq_ignore_ascii_case(name))
            .ok_or(EXTRA)?;
        let value = if key == "xmux" && !v.is_null() {
            known_fields(
                v.clone(),
                serde_json::to_value(Xmux::default()).map_err(|_| EXTRA)?,
            )?
        } else {
            v.clone()
        };
        if result.insert(key.clone(), value).is_some() {
            return Err(EXTRA);
        }
    }
    Ok(Value::Object(result))
}

fn parse_extra(raw: Option<String>) -> Result<(Option<XhttpExtra>, Option<XhttpMode>)> {
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok((None, None));
    };
    let mut json: Value = serde_json::from_str(&raw).map_err(|_| EXTRA)?;
    let fields = json.as_object_mut().ok_or(EXTRA)?;
    let mut mode = None;
    for key in fields.keys().cloned().collect::<Vec<_>>() {
        match key.to_ascii_lowercase().as_str() {
            "mode" => {
                mode = Some(parse_mode(
                    fields
                        .shift_remove(&key)
                        .and_then(|s| s.as_str().map(String::from))
                        .ok_or(EXTRA)?
                        .as_str(),
                )?);
            }
            "nosseheader"
            | "scmaxbufferedposts"
            | "scstreamupserversecs"
            | "servermaxheaderbytes" => {
                fields.shift_remove(&key);
            }
            _ => (),
        }
    }
    let json = known_fields(
        json,
        serde_json::to_value(XhttpExtra::default()).map_err(|_| EXTRA)?,
    )?;
    Ok((Some(serde_json::from_value(json).map_err(|_| EXTRA)?), mode))
}
