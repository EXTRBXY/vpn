use crate::{
    AppState, Error, Profile, Result,
    windows::{self, Plaintext},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

const MAGIC: &[u8] = b"NV1";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Missing,
    Primary,
    Backup,
}

pub struct Loaded<T> {
    pub value: T,
    pub source: Source,
    pub legacy: bool,
}

// Не принимаем позиционные массивы вместо объектов, даже если длина совпала с числом полей.
pub(crate) trait Document: Default + Serialize + DeserializeOwned {
    const NAME: &'static str;
    fn valid_shape(json: &Value) -> bool;
}

impl Document for AppState {
    const NAME: &'static str = "state.json";
    fn valid_shape(json: &Value) -> bool {
        json.is_object()
            && !json["previousProxySettings"].is_array()
            && ["domainExceptions", "userRuleSets"].iter().all(|&field| {
                json[field]
                    .as_array()
                    .is_none_or(|entries| entries.iter().all(Value::is_object))
            })
    }
}

impl Document for Vec<Profile> {
    const NAME: &'static str = "profiles.json";
    fn valid_shape(json: &Value) -> bool {
        json.as_array().is_some_and(|profiles| {
            profiles.iter().all(|p| {
                p.is_object() && !p["xhttpExtra"].is_array() && !p["xhttpExtra"]["xmux"].is_array()
            })
        })
    }
}

fn read_one<T: Document>(path: &Path) -> Result<Option<(T, bool)>> {
    let raw = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Error::Unavailable),
    };
    let legacy = !raw.starts_with(MAGIC);
    let bytes = if legacy {
        Plaintext(raw)
    } else {
        windows::unprotect(&raw[MAGIC.len()..])?
    };
    let json = if legacy {
        bytes.0.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes.0)
    } else {
        &bytes.0
    };
    let value: Value = serde_json::from_slice(json).map_err(|_| Error::Read)?;
    if !T::valid_shape(&value) {
        return Err(Error::Read);
    }
    let decoded = serde_json::from_value(value).map_err(|_| Error::Read)?;
    Ok(Some((decoded, legacy)))
}

fn backup<T: Document>(dir: &Path) -> PathBuf {
    dir.join(format!("{}.bak", T::NAME))
}

pub(crate) fn read<T: Document>(dir: &Path) -> Result<Loaded<T>> {
    let primary = read_one(&dir.join(T::NAME));
    // Ошибка доступа не доказывает повреждение. Иначе при временной блокировке
    // можно было бы заменить актуальный файл более старой резервной копией.
    if matches!(primary, Err(Error::Unavailable)) {
        return Err(Error::Unavailable);
    }
    if let Ok(Some((value, legacy))) = primary {
        return Ok(Loaded {
            value,
            source: Source::Primary,
            legacy,
        });
    }
    match read_one(&backup::<T>(dir))? {
        Some((value, legacy)) => Ok(Loaded {
            value,
            source: Source::Backup,
            legacy,
        }),
        None if matches!(primary, Ok(None)) => Ok(Loaded {
            value: T::default(),
            source: Source::Missing,
            legacy: false,
        }),
        None => Err(Error::Read),
    }
}

fn encode<T: Document>(value: &T) -> Result<Vec<u8>> {
    let plain = Plaintext(serde_json::to_vec_pretty(value).map_err(|_| Error::Write)?);
    let encrypted = windows::protect(&plain.0)?;
    let mut output = Vec::with_capacity(MAGIC.len() + encrypted.len());
    output.extend_from_slice(MAGIC);
    output.extend_from_slice(&encrypted);
    Ok(output)
}

pub(crate) fn load_for_update<T: Document>(dir: &Path) -> Result<Loaded<T>> {
    let loaded = read::<T>(dir)?;
    if loaded.legacy || loaded.source == Source::Backup {
        let encrypted = encode(&loaded.value)?;
        if loaded.source == Source::Backup && loaded.legacy {
            windows::atomic_write(&backup::<T>(dir), &encrypted, None)?;
        }
        windows::atomic_write(&dir.join(T::NAME), &encrypted, None)?;
    }
    Ok(loaded)
}

pub(crate) fn save<T: Document>(dir: &Path, value: &T) -> Result<()> {
    windows::atomic_write(&dir.join(T::NAME), &encode(value)?, Some(&backup::<T>(dir)))
}

pub(crate) fn save_and_commit<T: Document>(
    dir: &Path,
    value: &T,
    previous: &T,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    save(dir, value)?;
    if let Err(error) = commit() {
        let rollback = encode(previous)
            .and_then(|bytes| windows::atomic_write(&dir.join(T::NAME), &bytes, None));
        rollback.map_err(|_| Error::Rollback)?;
        return Err(error);
    }
    Ok(())
}
