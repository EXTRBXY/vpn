use super::{ConfigError, LocalSocksUpstream, without_nulls};
use crate::connect::{ConnectRequest, LogLevel, XhttpMode};
use nothing_vpn_domain::{Xmux, usable_ech};
use serde_json::{Value, json};

pub(super) fn render(r: &ConnectRequest, s: &LocalSocksUpstream<'_>) -> Result<Value, ConfigError> {
    let p = &r.profile;
    let network = match p.transport.as_str() {
        "tcp" => "raw",
        "ws" => "ws",
        "grpc" => "grpc",
        "xhttp" => "xhttp",
        _ => return Err(ConfigError::InvalidRequest),
    };
    let level = match r.log_level {
        LogLevel::Trace | LogLevel::Debug => "debug",
        LogLevel::Info => "info",
        LogLevel::Warn => "warning",
        _ => "error",
    };
    let mut stream = json!({"network":network,"security":p.security});
    match p.security.as_str() {
        "tls" => {
            stream["tlsSettings"] = json!({
                "serverName":p.sni,"fingerprint":p.fingerprint,"alpn":(!p.alpn.is_empty()).then_some(&p.alpn),
                "echConfigList":p.ech_config_list.as_ref().filter(|v| usable_ech(v)),
            })
        }
        "reality" => {
            stream["realitySettings"] = json!({
                "serverName":p.sni,"fingerprint":p.fingerprint,"publicKey":p.reality_public_key,"shortId":p.reality_short_id,
            })
        }
        "none" => {}
        _ => return Err(ConfigError::InvalidRequest),
    }
    match network {
        "ws" => stream["wsSettings"] = json!({"path":p.ws_path,"host":p.ws_host}),
        "grpc" => stream["grpcSettings"] = json!({"serviceName":p.grpc_service_name}),
        "xhttp" => {
            let mut extra = p.xhttp_extra.clone().unwrap_or_default();
            if extra.xmux.is_none() {
                let x = &r.xmux;
                extra.xmux = Some(Xmux {
                    max_concurrency: Some(x.max_concurrency.clone()),
                    max_connections: Some(x.max_connections.clone()),
                    c_max_reuse_times: Some(x.c_max_reuse_times.clone()),
                    h_max_request_times: Some(x.h_max_request_times.clone()),
                    h_max_reusable_secs: Some(x.h_max_reusable_secs.clone()),
                    h_keep_alive_period: None,
                });
            }
            let mode = match p.xhttp_mode {
                XhttpMode::Auto => "auto",
                XhttpMode::PacketUp => "packet-up",
                XhttpMode::StreamUp => "stream-up",
                XhttpMode::StreamOne => "stream-one",
            };
            stream["xhttpSettings"] =
                json!({"path":p.xhttp_path,"host":p.xhttp_host,"mode":mode,"extra":extra});
        }
        _ => {}
    }
    let mut result = json!({
        "log":{"loglevel":level,"access":"none"},
        "inbounds":[{"tag":"socks-in","listen":"127.0.0.1","port":s.port,"protocol":"socks","settings":{
            "auth":"password","accounts":[{"user":s.username,"pass":s.password}],"udp":true,"ip":"127.0.0.1"
        }}],
        "outbounds":[{"tag":"proxy","protocol":"vless","settings":{
            "address":p.host,"port":p.port,"id":p.uuid,"encryption":p.encryption,
            "flow":(network=="raw" && matches!(p.security.as_str(),"tls"|"reality")).then_some(p.flow.as_ref()).flatten()
        },"streamSettings":stream}]
    });
    without_nulls(&mut result);
    Ok(result)
}
