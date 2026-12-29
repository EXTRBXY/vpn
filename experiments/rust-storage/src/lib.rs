//! Данные пользователя Windows. Snapshot читает без записи, Store используется под мьютексом клиента.
mod appearance;
mod connection;
pub use connection::ConnectRequest;
mod feed;
mod file;
mod management;
mod model;
mod preferences;
mod profiles;
mod settings;
pub use settings::normalize_path as normalize_app_path;
mod subscriptions;
mod vless;
pub use feed::{Feed, HttpClient, SubscriptionClient};
pub use subscriptions::{Refresh, Subscription};
mod windows;

pub use file::{Loaded, Source};
pub use model::*;
pub use profiles::{ProfileList, SyncResult};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Read,
    Unavailable,
    Write,
    Rollback,
    Identity,
    InvalidDomain,
    InvalidProfile,
    Invalid(&'static str),
    Superseded,
    Http(u16),
    Lock,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Http(code) => return write!(f, "Сервер подписки вернул HTTP {code}."),
            Self::Read => "Не удалось прочитать данные и резервную копию.",
            Self::Unavailable => "Файл временно недоступен. Изменения не записаны.",
            Self::Write => "Не удалось записать данные.",
            Self::Rollback => "Не удалось восстановить данные после ошибки записи.",
            Self::Identity => "Не удалось вычислить идентификатор профиля.",
            Self::InvalidDomain => "Проверьте доменные исключения и повторы в списке.",
            Self::InvalidProfile => "Не задан идентификатор профиля или источника.",
            Self::Invalid(reason) => reason,
            Self::Superseded => "Данные изменились. Обновите список и повторите действие.",
            Self::Lock => "Хранилище недоступно после внутренней ошибки.",
        })
    }
}
impl std::error::Error for Error {}

// Порядок блокировок для синхронизации: профили → подписки → состояние.
// Один лок на тип файла во всём процессе, включая разные экземпляры Store.
static PROFILES: Mutex<()> = Mutex::new(());
static SUBSCRIPTIONS: Mutex<()> = Mutex::new(());
static STATE: Mutex<()> = Mutex::new(());

pub struct Snapshot {
    pub profiles: Loaded<ProfileList>,
    pub settings: Loaded<AppState>,
}

impl Snapshot {
    pub fn current_user() -> Result<Self> {
        Self::read(windows::user_root()?)
    }

    pub fn read(root: impl AsRef<Path>) -> Result<Self> {
        let _profiles = PROFILES.lock().map_err(|_| Error::Lock)?;
        let _state = STATE.lock().map_err(|_| Error::Lock)?;
        let raw: Loaded<Vec<Profile>> = file::read(root.as_ref())?;
        let mut settings: Loaded<AppState> = file::read(root.as_ref())?;
        settings.value.ensure_builtins();
        Ok(Self {
            profiles: Loaded {
                value: ProfileList::new(raw.value),
                source: raw.source,
                legacy: raw.legacy,
            },
            settings,
        })
    }

    pub fn selected_index(&self) -> Option<usize> {
        let state = &self.settings.value;
        if state.profile_selection_required {
            return None;
        }
        let profiles = &self.profiles.value.visible;
        let id = state
            .active_profile_id
            .as_ref()
            .or(state.disconnected_profile_id.as_ref());
        id.and_then(|id| profiles.iter().position(|p| p.id.eq_ignore_ascii_case(id)))
            .or_else(|| {
                (!profiles.is_empty() && state.disconnected_profile_id.is_none()).then_some(0)
            })
    }
}

/// Запись в каталог пользователя доступна интерфейсу только после захвата общего мьютекса.
pub struct Store {
    root: PathBuf,
    cancel_rules: std::sync::atomic::AtomicBool,
    requests: Mutex<std::collections::HashMap<String, uuid::Uuid>>,
}
impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            cancel_rules: Default::default(),
            requests: Mutex::default(),
        }
    }

    pub fn current_user() -> Result<Self> {
        Ok(Self::new(windows::user_root()?))
    }
    pub fn logs_directory(&self) -> PathBuf {
        self.root.join("logs")
    }
    pub fn snapshot(&self) -> Result<Snapshot> {
        Snapshot::read(&self.root)
    }

    pub fn load_settings(&self) -> Result<Loaded<AppState>> {
        let _lock = STATE.lock().map_err(|_| Error::Lock)?;
        let mut current: Loaded<AppState> = file::load_for_update(&self.root)?;
        current.value.ensure_builtins();
        Ok(current)
    }

    pub fn save_missing_builtins(&self) -> Result<bool> {
        let _lock = STATE.lock().map_err(|_| Error::Lock)?;
        let mut state: AppState = file::load_for_update(&self.root)?.value;
        let count = state.user_rule_sets.len();
        state.ensure_builtins();
        if state.user_rule_sets.len() == count {
            return Ok(false);
        }
        file::save(&self.root, &state)?;
        Ok(true)
    }

    pub fn update_settings(&self, edit: impl FnOnce(&mut AppState)) -> Result<AppState> {
        self.edit_settings(|s| {
            edit(s);
            Ok(())
        })
    }

    fn edit_settings(&self, edit: impl FnOnce(&mut AppState) -> Result<()>) -> Result<AppState> {
        let _lock = STATE.lock().map_err(|_| Error::Lock)?;
        let mut state: AppState = file::load_for_update(&self.root)?.value;
        state.ensure_builtins();
        let runtime = (
            state.proxy_was_enabled_by_us,
            state.previous_proxy_settings.clone(),
        );
        edit(&mut state)?;
        (state.proxy_was_enabled_by_us, state.previous_proxy_settings) = runtime;
        state.normalize()?;
        file::save(&self.root, &state)?;
        Ok(state)
    }
}
