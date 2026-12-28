use crate::{
    settings::{BUILTINS, normalize_path, valid_range},
    *,
};
use chrono::{DateTime, Utc};
use reqwest::header::{ETAG, IF_NONE_MATCH};
use std::{
    io::Read,
    time::{Duration, SystemTime},
};
use uuid::Uuid;

const LIMIT: usize = 8 * 1024 * 1024;
const INVALID_RULE: Error = Error::Invalid("Выберите непустой файл .srs до 8 МиБ.");
const DOWNLOAD: Error = Error::Invalid("Не удалось обновить встроенный список.");

impl Timestamp {
    pub fn now() -> Self {
        DateTime::<Utc>::from(SystemTime::now())
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, false)
            .try_into()
            .expect("Windows time")
    }
    pub fn due(last: Option<&Self>, seconds: i64) -> bool {
        last.and_then(|s| DateTime::parse_from_rfc3339(s.as_str()).ok())
            .is_none_or(|t| {
                DateTime::<Utc>::from(SystemTime::now()).timestamp() - t.timestamp() >= seconds
            })
    }
}

impl AppState {
    pub fn validate_preferences(&mut self) -> Result<()> {
        if !(576..=9000).contains(&self.tun_mtu) {
            return Err(Error::Invalid("MTU должен быть от 576 до 9000."));
        }
        if !(1..=720).contains(&self.builtin_rule_sets_update_interval_hours) {
            return Err(Error::Invalid(
                "Интервал списков должен быть от 1 до 720 ч.",
            ));
        }
        if !(1..=65535).contains(&self.local_mixed_port) {
            return Err(Error::Invalid("Порт должен быть от 1 до 65535."));
        }
        if self.proxy_override.chars().any(|c| c < ' ' && c != '\t')
            || self.proxy_override.encode_utf16().count() > 2048
        {
            return Err(Error::Invalid("Проверьте исключения системного прокси."));
        }
        if self
            .tun_app_process_paths
            .iter()
            .any(|p| normalize_path(p).is_none())
        {
            return Err(Error::Invalid("Нужен полный путь к файлу .exe."));
        }
        if self.dns_mode == DnsMode::Doh
            && (self.doh_server.trim().is_empty() || self.doh_sni.trim().is_empty())
        {
            return Err(Error::Invalid("Заполните адрес и SNI для DoH."));
        }
        let ranges = [
            &self.xhttp_xmux_max_concurrency,
            &self.xhttp_xmux_max_connections,
            &self.xhttp_xmux_c_max_reuse_times,
            &self.xhttp_xmux_h_max_request_times,
            &self.xhttp_xmux_h_max_reusable_secs,
        ];
        if !ranges.iter().all(|v| valid_range(v.trim())) {
            return Err(Error::Invalid(
                "XMUX ожидает число или диапазон, например 16-32.",
            ));
        }
        if ranges[..2].iter().all(|s| !matches!(s.trim(), "0" | "0-0")) {
            return Err(Error::Invalid(
                "Для XMUX обнулите один из первых двух лимитов.",
            ));
        }
        self.normalize()?;
        if self.tun_address_cidr != "auto"
            && !self
                .tun_address_cidr
                .split_once('/')
                .is_some_and(|(ip, bits)| {
                    ip.parse::<std::net::Ipv4Addr>().is_ok()
                        && matches!(bits.parse::<u8>(), Ok(1..=32))
                })
        {
            return Err(Error::Invalid("Введите auto или адрес IPv4 с префиксом."));
        }
        Ok(())
    }
}

fn builtin(rule: &RuleSet) -> Result<(&'static str, &'static str)> {
    let id = rule.builtin_id.as_deref().ok_or(DOWNLOAD)?;
    let (_, _, file, _, _) = BUILTINS
        .iter()
        .find(|r| r.0 == id && r.2 == rule.file_name)
        .ok_or(DOWNLOAD)?;
    Ok((
        if id.starts_with("sing-geoip:") {
            "sing-geoip"
        } else {
            "sing-geosite"
        },
        file,
    ))
}

impl Store {
    pub fn cancel_rule_transfers(&self) {
        self.cancel_rules
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub fn begin_rule_transfers(&self) {
        self.cancel_rules
            .store(false, std::sync::atomic::Ordering::Release);
    }
    fn check_cancelled(&self) -> Result<()> {
        if self.cancel_rules.load(std::sync::atomic::Ordering::Acquire) {
            Err(Error::Superseded)
        } else {
            Ok(())
        }
    }
    fn rules_dir(&self) -> Result<PathBuf> {
        use std::os::windows::fs::MetadataExt;
        let dir = self.root.join("rulesets");
        std::fs::create_dir_all(&dir).map_err(|_| Error::Write)?;
        let meta = dir.symlink_metadata().map_err(|_| Error::Read)?;
        if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
            return Err(Error::Write);
        }
        Ok(dir)
    }

    pub fn import_rule(&self, path: &Path) -> Result<RuleSet> {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("srs"))
            || !path.is_file()
        {
            return Err(INVALID_RULE);
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|_| INVALID_RULE)?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID_RULE)?;
        if bytes.is_empty() || bytes.len() > LIMIT {
            return Err(INVALID_RULE);
        }
        let tag = format!("user-ruleset-{}", Uuid::new_v4().simple());
        let file_name = format!("{tag}.srs");
        windows::atomic_write(&self.rules_dir()?.join(&file_name), &bytes, None)?;
        Ok(RuleSet {
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            file_name,
            tag,
            ..Default::default()
        })
    }

    pub fn save_preferences(&self, mut draft: AppState, removed: &[RuleSet]) -> Result<AppState> {
        draft.validate_preferences()?;
        for rule in draft
            .user_rule_sets
            .iter_mut()
            .filter(|r| r.builtin_id.is_some() && r.enabled)
        {
            let (_, file) = builtin(rule)?;
            if !self.root.join("rulesets").join(file).is_file() {
                self.download_builtin(rule)?;
            }
        }
        connection::check_rules(&self.root, &draft.user_rule_sets)?;
        let saved = self.edit_settings(move |s| {
            if s.proxy_was_enabled_by_us && draft.local_mixed_port != s.local_mixed_port {
                return Err(Error::Invalid("Перед сменой порта отключите VPN."));
            }
            for rule in &mut draft.user_rule_sets {
                if !rule.enabled && removed.iter().any(|r| r.file_name == rule.file_name) {
                    rule.remote_etag = None;
                    rule.last_downloaded_utc = None;
                    continue;
                }
                if let Some(current) = s
                    .user_rule_sets
                    .iter()
                    .find(|r| r.tag == rule.tag && r.file_name == rule.file_name)
                {
                    if current.last_downloaded_utc.as_ref().map(Timestamp::as_str)
                        > rule.last_downloaded_utc.as_ref().map(Timestamp::as_str)
                    {
                        rule.last_downloaded_utc = current.last_downloaded_utc.clone();
                        rule.remote_etag = current.remote_etag.clone();
                    }
                }
            }
            // Переносим только поля редактора. Выбор профиля и состояние обновлений меняются асинхронно.
            macro_rules! apply {($($field:ident),*)=>{$(s.$field=draft.$field;)*}}
            apply!(
                dns_mode,
                doh_server,
                doh_sni,
                doh_path,
                dns_detour,
                tun_interface_name,
                tun_address_cidr,
                tun_mtu,
                tun_stack,
                tun_auto_route,
                tun_strict_route,
                tun_app_process_paths,
                local_mixed_port,
                proxy_override,
                xhttp_xmux_max_concurrency,
                xhttp_xmux_max_connections,
                xhttp_xmux_c_max_reuse_times,
                xhttp_xmux_h_max_request_times,
                xhttp_xmux_h_max_reusable_secs,
                debug_logs,
                sing_box_log_level,
                close_behavior,
                domain_exceptions,
                user_rule_sets,
                builtin_rule_sets_auto_update,
                builtin_rule_sets_update_interval_hours
            );
            Ok(())
        })?;
        // Удалить копию можно только после успешной записи и при отсутствии других ссылок.
        for r in removed {
            let file = &r.file_name;
            if saved
                .user_rule_sets
                .iter()
                .any(|s| s.file_name.eq_ignore_ascii_case(file) && (s.enabled || s.tag != r.tag))
            {
                continue;
            }
            if file.contains(['/', '\\', ':', '\0'])
                || file.contains("..")
                || !file.to_ascii_lowercase().ends_with(".srs")
            {
                continue;
            }
            if r.builtin_id.is_some() && builtin(r).is_err() {
                continue;
            }
            if let Ok(dir) = self.rules_dir() {
                let path = dir.join(file);
                if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        Ok(saved)
    }

    fn download_builtin(&self, r: &mut RuleSet) -> Result<()> {
        let (repo, file) = builtin(r)?;
        let url = format!(
            "https://raw.githubusercontent.com/SagerNet/{repo}/rule-set/{}",
            file.replace('@', "%40")
        );
        let dest = self.rules_dir()?.join(file);
        if dest.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err(DOWNLOAD);
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| DOWNLOAD)?;
        let download = async {
            let client = reqwest::Client::builder()
                .no_proxy()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(40))
                .build()
                .map_err(|_| DOWNLOAD)?;
            let mut query = client.get(url);
            if let Some(tag) = r.remote_etag.as_ref().filter(|_| dest.is_file()) {
                query = query.header(IF_NONE_MATCH, tag);
            }
            let mut response = query.send().await.map_err(|_| DOWNLOAD)?;
            match response.status().as_u16() {
                304 if dest.is_file() => {}
                200 => {
                    let mut data = Vec::new();
                    while let Some(chunk) = response.chunk().await.map_err(|_| DOWNLOAD)? {
                        if data.len() + chunk.len() > LIMIT {
                            return Err(DOWNLOAD);
                        }
                        data.extend_from_slice(&chunk);
                    }
                    if !matches!(data.as_slice(), [b'S', b'R', b'S', 1..=4, _, ..]) {
                        return Err(DOWNLOAD);
                    }
                    windows::atomic_write(&dest, &data, None)?;
                    r.remote_etag = response
                        .headers()
                        .get(ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(String::from);
                }
                _ => return Err(DOWNLOAD),
            }
            r.last_downloaded_utc = Some(Timestamp::now());
            Ok(())
        };
        runtime.block_on(async {
            let mut download = std::pin::pin!(download);
            loop {
                self.check_cancelled()?;
                if let Ok(reply) =
                    tokio::time::timeout(Duration::from_millis(200), download.as_mut()).await
                {
                    return reply;
                }
            }
        })
    }

    pub fn refresh_rules(&self, manual: bool) -> Result<usize> {
        let mut s = self.load_settings()?.value;
        if !manual
            && (!s.builtin_rule_sets_auto_update
                || !Timestamp::due(
                    s.builtin_rule_sets_last_auto_update_utc.as_ref(),
                    i64::from(s.builtin_rule_sets_update_interval_hours.clamp(1, 720)) * 3600,
                ))
        {
            return Ok(0);
        }
        let mut count = 0;
        let mut failed = false;
        for r in s
            .user_rule_sets
            .iter_mut()
            .filter(|r| r.builtin_id.is_some())
        {
            let (_, file) = builtin(r)?;
            if manual || r.enabled || self.root.join("rulesets").join(file).is_file() {
                if self.download_builtin(r).is_ok() {
                    count += 1;
                } else {
                    failed = true;
                }
            }
        }
        self.check_cancelled()?;
        self.update_settings(|current| {
            for rule in current
                .user_rule_sets
                .iter_mut()
                .filter(|r| r.builtin_id.is_some())
            {
                if let Some(new) = s
                    .user_rule_sets
                    .iter()
                    .find(|r| r.builtin_id == rule.builtin_id)
                {
                    rule.remote_etag = new.remote_etag.clone();
                    rule.last_downloaded_utc = new.last_downloaded_utc.clone();
                }
            }
            current.builtin_rule_sets_last_auto_update_utc = Some(Timestamp::now());
        })?;
        if failed { Err(DOWNLOAD) } else { Ok(count) }
    }
}
