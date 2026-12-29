use crate::{Error, Loaded, PROFILES, Profile, Result, Store, file, windows};
use indexmap::IndexMap;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

impl Profile {
    // Только при импорте. Загрузка никогда не пересчитывает уже записанный идентификатор.
    pub fn stable_id(&self) -> Result<String> {
        fn optional(value: &Option<String>) -> &str {
            value.as_deref().unwrap_or_default()
        }
        let mut key = format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.uuid,
            self.host,
            self.port,
            self.transport,
            self.security,
            optional(&self.sni),
            optional(&self.flow),
            optional(&self.reality_public_key),
            optional(&self.reality_short_id),
            optional(&self.ws_path),
            optional(&self.ws_host),
            optional(&self.grpc_service_name)
        );
        if self.transport == "xhttp" {
            write!(
                key,
                "|{}|{}|{}|",
                optional(&self.xhttp_path),
                optional(&self.xhttp_host),
                self.xhttp_mode.value()
            )
            .unwrap();
            if let Some(extra) = &self.xhttp_extra {
                let json = serde_json::to_string(extra).map_err(|_| Error::Identity)?;
                append_dotnet_json(&mut key, &json);
            }
        }
        if self.encryption != "none" {
            key.push_str("|encryption=");
            key.push_str(&self.encryption);
        }
        let bytes = windows::Plaintext(key.into_bytes());
        let hash = windows::sha256(&bytes.0)?;
        Ok(hash[..8].iter().map(|b| format!("{b:02x}")).collect())
    }
}

// System.Text.Json с JavaScriptEncoder.Default. Сохраняем служебные кавычки и парные слеши.
fn append_dotnet_json(out: &mut String, json: &str) {
    let mut chars = json.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('"') => out.push_str("\\u0022"),
                Some('u') => {
                    out.push_str("\\u");
                    for digit in chars.by_ref().take(4) {
                        out.push(digit.to_ascii_uppercase());
                    }
                }
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => unreachable!(),
            },
            c if !c.is_ascii() || matches!(c, '<' | '>' | '&' | '\'' | '+' | '\x60' | '\x7f') => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    write!(out, "\\u{unit:04X}").unwrap();
                }
            }
            _ => out.push(c),
        }
    }
}

pub struct ProfileList {
    pub visible: Vec<Profile>,
    sources: IndexMap<String, BTreeMap<Option<String>, Option<String>>>,
}

fn source_key(id: Option<&str>) -> Option<String> {
    id.map(str::to_ascii_uppercase)
}

impl ProfileList {
    pub(crate) fn new(profiles: Vec<Profile>) -> Self {
        let mut visible: Vec<Profile> = Vec::new();
        let mut sources = IndexMap::<String, BTreeMap<Option<String>, Option<String>>>::new();
        for p in profiles {
            let group = sources.entry(p.id.to_ascii_uppercase());
            let index = group.index();
            let variants = group.or_default();
            let source = source_key(p.subscription_id.as_deref());
            let preferred = variants
                .first_key_value()
                .is_none_or(|(first, _)| &source < first);
            variants
                .entry(source)
                .or_insert_with(|| p.subscription_id.clone());
            if index == visible.len() {
                visible.push(p);
            } else if preferred {
                visible[index] = p;
            }
        }
        Self { visible, sources }
    }

    pub fn sources(&self, id: &str) -> Vec<Option<&str>> {
        self.sources
            .get(&id.to_ascii_uppercase())
            .into_iter()
            .flat_map(|group| group.values().map(Option::as_deref))
            .collect()
    }
}

fn same_source(profile: &Profile, source: Option<&str>) -> bool {
    match (profile.subscription_id.as_deref(), source) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    }
}

pub struct SyncResult {
    pub profiles: ProfileList,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
}

impl Store {
    pub fn load_profiles(&self) -> Result<Loaded<ProfileList>> {
        let _lock = PROFILES.lock().map_err(|_| Error::Lock)?;
        let raw = file::load_for_update(&self.root)?;
        Ok(Loaded {
            value: ProfileList::new(raw.value),
            source: raw.source,
            legacy: raw.legacy,
        })
    }

    pub fn upsert(&self, mut profile: Profile, preserve_engine: bool) -> Result<ProfileList> {
        let _lock = PROFILES.lock().map_err(|_| Error::Lock)?;
        if profile.id.trim().is_empty()
            || profile
                .subscription_id
                .as_ref()
                .is_some_and(|s| s.trim().is_empty())
        {
            return Err(Error::InvalidProfile);
        }
        let mut profiles: Vec<Profile> = file::load_for_update(&self.root)?.value;
        if let Some(old) = profiles.iter_mut().find(|p| {
            p.id.eq_ignore_ascii_case(&profile.id)
                && same_source(p, profile.subscription_id.as_deref())
        }) {
            if preserve_engine {
                profile.engine = old.engine;
            }
            *old = profile;
        } else {
            profiles.push(profile);
        }
        file::save(&self.root, &profiles)?;
        Ok(ProfileList::new(profiles))
    }

    pub fn delete(&self, id: &str, subscription: Option<&str>) -> Result<ProfileList> {
        let _lock = PROFILES.lock().map_err(|_| Error::Lock)?;
        let mut profiles: Vec<Profile> = file::load_for_update(&self.root)?.value;
        let count = profiles.len();
        profiles.retain(|p| !(p.id.eq_ignore_ascii_case(id) && same_source(p, subscription)));
        if count != profiles.len() {
            file::save(&self.root, &profiles)?;
        }
        Ok(ProfileList::new(profiles))
    }

    /// None означает, что требуется подтверждение массового удаления повторной загрузкой.
    /// commit выполняется под локом профилей, может обращаться только к подпискам и состоянию.
    pub fn sync_subscription(
        &self,
        source: &str,
        incoming: Vec<Profile>,
        confirmed: bool,
        commit: impl FnOnce(&SyncResult) -> Result<()>,
    ) -> Result<Option<SyncResult>> {
        if source.trim().is_empty() {
            return Err(Error::InvalidProfile);
        }
        let _lock = PROFILES.lock().map_err(|_| Error::Lock)?;
        let current: Vec<Profile> = file::load_for_update(&self.root)?.value;
        let mut replacements = IndexMap::new();
        for mut profile in incoming {
            if profile.id.trim().is_empty() {
                return Err(Error::InvalidProfile);
            }
            profile.subscription_id = Some(source.into());
            replacements
                .entry(profile.id.to_ascii_uppercase())
                .or_insert(profile);
        }
        let existing: HashSet<_> = current
            .iter()
            .filter(|p| same_source(p, Some(source)))
            .map(|p| p.id.to_ascii_uppercase())
            .collect();
        if !confirmed
            && existing.len() >= 3
            && existing
                .iter()
                .filter(|id| !replacements.contains_key(*id))
                .count()
                > existing.len() / 2
        {
            return Ok(None);
        }

        let mut profiles = Vec::with_capacity(current.len() + replacements.len());
        let (mut updated, mut removed) = (0, 0);
        let mut used = HashSet::new();
        for old in &current {
            if !same_source(old, Some(source)) {
                profiles.push(old.clone());
                continue;
            }
            let key = old.id.to_ascii_uppercase();
            if let Some(profile) = replacements.get_mut(&key).filter(|_| used.insert(key)) {
                profile.engine = old.engine;
                profiles.push(std::mem::take(profile));
                updated += 1;
            } else {
                removed += 1;
            }
        }
        let added = replacements.len() - updated;
        profiles.extend(
            replacements
                .into_iter()
                .filter(|(id, _)| !used.contains(id))
                .map(|(_, p)| p),
        );
        let result = SyncResult {
            profiles: ProfileList::new(profiles.clone()),
            added,
            updated,
            removed,
        };
        if added + updated + removed == 0 {
            commit(&result)?;
        } else {
            file::save_and_commit(&self.root, &profiles, &current, || commit(&result))?;
        }
        Ok(Some(result))
    }

    pub fn delete_subscription(
        &self,
        source: &str,
        commit: impl FnOnce(&ProfileList) -> Result<()>,
    ) -> Result<ProfileList> {
        let result =
            self.sync_subscription(source, Vec::new(), true, |sync| commit(&sync.profiles))?;
        Ok(result.ok_or(Error::InvalidProfile)?.profiles)
    }
}
