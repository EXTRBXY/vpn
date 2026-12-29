use crate::{
    Error, Feed, Result, SUBSCRIPTIONS, Store, SubscriptionClient, Timestamp, feed::address, file,
    vless::label,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::SystemTime;
use uuid::Uuid;

const NOT_CONFIRMED: Error = Error::Invalid(
    "Список узлов резко сократился, и повторная загрузка не подтвердила новый состав.",
);

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub url: String,
    pub enabled: bool,
    pub use_system_proxy: bool,
    pub last_sync_utc: Option<Timestamp>,
    pub last_error: Option<String>,
    pub update_interval_hours: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upload: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    pub expire_utc: Option<Timestamp>,
    #[serde(default)]
    pub expiration_known: Option<bool>,
}
impl Default for Subscription {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            url: String::new(),
            enabled: true,
            use_system_proxy: false,
            last_sync_utc: None,
            last_error: None,
            update_interval_hours: 24,
            upload: None,
            download: None,
            total: None,
            expire_utc: None,
            expiration_known: Some(false),
        }
    }
}
impl file::Document for Vec<Subscription> {
    const NAME: &'static str = "subscriptions.json";
    fn valid_shape(json: &serde_json::Value) -> bool {
        json.as_array()
            .is_some_and(|v| v.iter().all(serde_json::Value::is_object))
    }
}

fn timestamp(date: DateTime<Utc>) -> Result<Timestamp> {
    date.to_rfc3339_opts(SecondsFormat::Millis, false)
        .try_into()
        .map_err(|_| Error::Write)
}

impl Subscription {
    pub fn same_address(&self, other: &Self) -> bool {
        address(&self.url).is_ok_and(|url| address(&other.url).ok().as_ref() == Some(&url))
    }
    pub fn due(&self, now: SystemTime) -> bool {
        let interval = match self.update_interval_hours {
            1..=720 => self.update_interval_hours,
            _ => 24,
        };
        self.enabled
            && self
                .last_sync_utc
                .as_ref()
                .and_then(|s| DateTime::parse_from_rfc3339(s.as_str()).ok())
                .is_none_or(|last| {
                    last.timestamp() + i64::from(interval) * 3600
                        <= DateTime::<Utc>::from(now).timestamp()
                })
    }

    fn with_headers(&self, feed: &Feed) -> Result<Self> {
        let mut next = Self {
            id: self.id.clone(),
            name: self.name.clone(),
            url: self.url.clone(),
            enabled: self.enabled,
            use_system_proxy: self.use_system_proxy,
            update_interval_hours: feed.interval.unwrap_or(self.update_interval_hours),
            last_sync_utc: Some(timestamp(SystemTime::now().into())?),
            ..Self::default()
        };
        if let Some(title) = feed.title.as_deref().map(label).filter(|s| !s.is_empty()) {
            if self.name.trim().is_empty() || self.name == "Подписка" {
                next.name = title;
            }
        }
        for item in feed.info.as_deref().unwrap_or("").split(';') {
            let Some((key, value)) = item.split_once('=') else {
                continue;
            };
            let Some(n) = value.trim().parse::<i64>().ok().filter(|&n| n >= 0) else {
                continue;
            };
            match key.trim().to_ascii_lowercase().as_str() {
                "upload" => next.upload = Some(n),
                "download" => next.download = Some(n),
                "total" => next.total = Some(n),
                "expire" if n <= 253402300799 => {
                    next.expiration_known = Some(true);
                    next.expire_utc = if n == 0 {
                        None
                    } else {
                        DateTime::from_timestamp(n, 0).map(timestamp).transpose()?
                    };
                }
                _ => (),
            }
        }
        Ok(next)
    }
}

pub struct Refresh {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub duplicates: usize,
    pub skipped: usize,
}

impl Store {
    pub fn cancel_refreshes(&self) {
        if let Ok(mut active) = self.requests.lock() {
            active.clear();
        }
    }

    pub fn subscriptions(&self) -> Result<crate::Loaded<Vec<Subscription>>> {
        let _lock = SUBSCRIPTIONS.lock().map_err(|_| Error::Lock)?;
        let mut data = file::read::<Vec<Subscription>>(&self.root)?;
        for row in &mut data.value {
            for n in [&mut row.upload, &mut row.download, &mut row.total] {
                if n.is_some_and(|v| v < 0 || (v == 0 && row.expiration_known.is_none())) {
                    *n = None;
                }
            }
            row.expiration_known.get_or_insert(row.expire_utc.is_some());
        }
        Ok(data)
    }

    pub fn save_subscription(
        &self,
        previous: Option<&Subscription>,
        name: &str,
        url: &str,
        enabled: bool,
        proxy: bool,
    ) -> Result<Subscription> {
        let name = label(name);
        if name.is_empty() {
            return Err(Error::Invalid("Введите название подписки."));
        }
        let canonical = address(url)?;
        let mut requests = self.requests.lock().map_err(|_| Error::Lock)?;
        let _lock = SUBSCRIPTIONS.lock().map_err(|_| Error::Lock)?;
        let mut rows: Vec<Subscription> = file::load_for_update(&self.root)?.value;
        let id = previous
            .map(|s| s.id.clone())
            .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        if rows.iter().any(|s| {
            !s.id.eq_ignore_ascii_case(&id) && address(&s.url).ok().as_ref() == Some(&canonical)
        }) {
            return Err(Error::Invalid("Подписка с таким адресом уже существует."));
        }
        let mut row = Subscription::default();
        if let Some(prev) = previous {
            let found = rows
                .iter()
                .find(|r| r.id.eq_ignore_ascii_case(&id))
                .ok_or(Error::Superseded)?;
            if prev.url != found.url
                || prev.name != found.name
                || prev.enabled != found.enabled
                || prev.use_system_proxy != found.use_system_proxy
            {
                return Err(Error::Superseded);
            }
            if address(&found.url).ok().as_ref() == Some(&canonical) {
                row = found.clone();
            }
        }
        row.id = id.clone();
        row.url = url.trim().into();
        row.name = name;
        row.enabled = enabled;
        row.use_system_proxy = proxy;
        if let Some(existing) = rows.iter_mut().find(|r| r.id.eq_ignore_ascii_case(&id)) {
            *existing = row.clone();
        } else {
            rows.push(row.clone());
        }
        file::save(&self.root, &rows)?;
        requests.remove(&id.to_ascii_lowercase());
        Ok(row)
    }

    fn commit_subscription(
        &self,
        source: &Subscription,
        replacement: Option<&Subscription>,
        profiles: Option<&crate::ProfileList>,
    ) -> Result<()> {
        let _lock = SUBSCRIPTIONS.lock().map_err(|_| Error::Lock)?;
        let old: Vec<Subscription> = file::load_for_update(&self.root)?.value;
        let idx = old
            .iter()
            .position(|r| r.id.eq_ignore_ascii_case(&source.id))
            .ok_or(Error::Superseded)?;
        let current = &old[idx];
        if current.url != source.url
            || current.name != source.name
            || current.last_sync_utc != source.last_sync_utc
            || current.enabled != source.enabled
            || current.use_system_proxy != source.use_system_proxy
        {
            return Err(Error::Superseded);
        }
        let mut rows = old.clone();
        if let Some(next) = replacement {
            rows[idx] = next.clone();
        } else {
            rows.remove(idx);
        }
        file::save_and_commit(&self.root, &rows, &old, || {
            if let Some(list) = profiles {
                self.update_selection(list, None, None, false)?;
            }
            Ok(())
        })
    }

    pub fn remove_subscription(&self, previous: &Subscription) -> Result<()> {
        let mut requests = self.requests.lock().map_err(|_| Error::Lock)?;
        self.delete_subscription(&previous.id, |list| {
            self.commit_subscription(previous, None, Some(list))
        })?;
        requests.remove(&previous.id.to_ascii_lowercase());
        Ok(())
    }

    pub fn refresh(&self, id: &str, client: &impl SubscriptionClient) -> Result<Refresh> {
        self.refresh_inner(id, client, false)
    }

    pub fn refresh_due(&self, id: &str, client: &impl SubscriptionClient) -> Result<Refresh> {
        self.refresh_inner(id, client, true)
    }

    fn refresh_inner(
        &self,
        id: &str,
        client: &impl SubscriptionClient,
        due_only: bool,
    ) -> Result<Refresh> {
        let key = id.to_ascii_lowercase();
        let token = Uuid::new_v4();
        let row = {
            let mut requests = self.requests.lock().map_err(|_| Error::Lock)?;
            let row = self
                .subscriptions()?
                .value
                .into_iter()
                .find(|s| s.id.eq_ignore_ascii_case(id))
                .ok_or(Error::Superseded)?;
            if due_only && (!row.due(SystemTime::now()) || requests.contains_key(&key)) {
                return Err(Error::Superseded);
            }
            requests.insert(key.clone(), token);
            row
        };
        let mut confirmation: Option<HashSet<String>> = None;
        loop {
            let payload = address(&row.url).and_then(|_| client.fetch(&row));
            let mut requests = self.requests.lock().map_err(|_| Error::Lock)?;
            if requests.get(&key) != Some(&token) {
                return Err(Error::Superseded);
            }
            let result = (|| {
                let feed = payload.map_err(|e| {
                    if confirmation.is_some() {
                        NOT_CONFIRMED
                    } else {
                        e
                    }
                })?;
                let ids = feed
                    .profiles
                    .iter()
                    .map(|p| p.id.clone())
                    .collect::<HashSet<_>>();
                if confirmation.as_ref().is_some_and(|first| first != &ids) {
                    return Err(NOT_CONFIRMED);
                }
                let updated = row.with_headers(&feed)?;
                let sync = self.sync_subscription(
                    &row.id,
                    feed.profiles,
                    confirmation.is_some(),
                    |delta| self.commit_subscription(&row, Some(&updated), Some(&delta.profiles)),
                )?;
                let Some(change) = sync else {
                    confirmation = Some(ids);
                    return Ok(None);
                };
                Ok(Some(Refresh {
                    added: change.added,
                    updated: change.updated,
                    removed: change.removed,
                    skipped: feed.skipped,
                    duplicates: feed.duplicates,
                }))
            })();
            if matches!(result, Ok(None)) {
                continue;
            }
            requests.remove(&key);
            return match result {
                Ok(Some(change)) => Ok(change),
                Err(e @ (Error::Invalid(_) | Error::Http(_))) => {
                    let mut failed = row.clone();
                    failed.last_error = Some(e.to_string());
                    self.commit_subscription(&row, Some(&failed), None)?;
                    Err(e)
                }
                Err(e) => Err(e),
                Ok(None) => unreachable!(),
            };
        }
    }
}
