//! Чистый план конфигурации. Не пишет файлы и не запускает процессы.
//! Каталог и локальный SOCKS задаются только хостом, а не клиентом v5.
mod singbox;
mod srs;
mod xray;

use crate::connect::{ConnectRequest, Engine, LogLevel};
use nothing_vpn_protocol::CONTRACT_VERSION;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConfigError {
    InvalidRequest,
    InvalidRuntime,
    InvalidRuleSet,
}

pub struct LocalSocksUpstream<'a> {
    pub port: u16,
    pub username: &'a str,
    pub password: &'a str,
    pub process_path: &'a str,
}

// Без Debug: JSON содержит секреты профиля и локальные учётные данные.
pub struct ConfigPlan {
    pub sing_box: Value,
    pub xray: Option<Value>,
    pub rule_sets: Vec<RuleFile>,
}

pub struct RuleFile {
    pub path: PathBuf,
    pub content: Vec<u8>,
}

/// Хост обязан передать собственный защищённый каталог, подготовить файлы из плана,
/// затем проверить конфиги бинарниками. План не принимает путей записи из запроса.
pub fn generate(
    mut request: ConnectRequest,
    rules_dir: &Path,
    upstream: Option<&LocalSocksUpstream<'_>>,
) -> Result<ConfigPlan, ConfigError> {
    if request.contract_version != CONTRACT_VERSION {
        return Err(ConfigError::InvalidRequest);
    }
    let engine = request.validate().ok_or(ConfigError::InvalidRequest)?;
    if !rules_dir.is_absolute() {
        return Err(ConfigError::InvalidRuntime);
    }
    let upstream = match (engine, upstream) {
        (Engine::Xray, Some(s))
            if s.port != 0
                && !s.username.is_empty()
                && !s.password.is_empty()
                && Path::new(s.process_path).is_absolute() =>
        {
            Some(s)
        }
        (Engine::SingBox, None) => None,
        _ => return Err(ConfigError::InvalidRuntime),
    };
    let paths: Vec<_> = request
        .rule_sets
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let digest = Sha256::digest(&r.content);
            let suffix: String = digest[..8].iter().map(|v| format!("{v:02x}")).collect();
            rules_dir.join(format!("{i:02}-{suffix}.srs"))
        })
        .collect();
    let ip_tags = collect_ip_tags(&request)?;
    let sing_box = singbox::render(&request, &paths, &ip_tags, upstream)?;
    let xray = upstream.map(|s| xray::render(&request, s)).transpose()?;
    let rule_sets = paths
        .into_iter()
        .zip(request.rule_sets)
        .map(|(path, r)| RuleFile {
            path,
            content: r.content,
        })
        .collect();
    Ok(ConfigPlan {
        sing_box,
        xray,
        rule_sets,
    })
}

fn collect_ip_tags(request: &ConnectRequest) -> Result<HashSet<String>, ConfigError> {
    use crate::connect::{DnsMode, RuleAction};
    let mut tags = HashSet::new();
    if matches!(request.dns.mode, DnsMode::Doh) {
        for rule in &request.rule_sets {
            if matches!(rule.action, RuleAction::Direct) && srs::has_ip_conditions(&rule.content)? {
                tags.insert(rule.tag.trim().to_uppercase());
            }
        }
    }
    Ok(tags)
}

fn log_level(level: &LogLevel) -> &'static str {
    match level {
        LogLevel::Trace => "trace",
        LogLevel::Debug => "debug",
        LogLevel::Info => "info",
        LogLevel::Warn => "warn",
        LogLevel::Error => "error",
        LogLevel::Fatal => "fatal",
        LogLevel::Panic => "panic",
    }
}

fn without_nulls(value: &mut Value) {
    match value {
        Value::Object(obj) => {
            obj.retain(|_, v| !v.is_null());
            obj.values_mut().for_each(without_nulls);
        }
        Value::Array(values) => values.iter_mut().for_each(without_nulls),
        _ => {}
    }
}

#[cfg(test)]
mod tests;
