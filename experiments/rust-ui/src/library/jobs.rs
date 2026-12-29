use nothing_vpn_storage::{
    Engine, Error, Feed, Mode, Profile, Result, Store, Subscription, SubscriptionClient,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) type Fetch = fn(&Subscription, &AtomicBool) -> Result<Feed>;
struct Download(Arc<AtomicBool>, Fetch);
impl SubscriptionClient for Download {
    fn fetch(&self, sub: &Subscription) -> Result<Feed> {
        if self.0.load(Ordering::Acquire) {
            return Err(Error::Superseded);
        }
        let result = (self.1)(sub, &self.0);
        if self.0.load(Ordering::Acquire) {
            return Err(Error::Superseded);
        }
        result
    }
}

pub(super) enum Job {
    Mode(Mode),
    Select(String),
    Import(Option<Profile>, String, String, Option<Engine>),
    Delete(Profile),
    SaveSub(Option<Subscription>, String, String, bool, bool),
    DeleteSub(Subscription),
    Refresh(Vec<String>, bool),
}
impl Job {
    pub(super) fn run(self, store: &Store, stop: Arc<AtomicBool>, fetch: Fetch) -> Result<String> {
        match self {
            Self::Mode(mode) => {
                store.update_settings(|s| s.mode = mode)?;
                Ok("Режим сохранён.".into())
            }
            Self::Select(id) => {
                store.select_profile(&id)?;
                Ok("Профиль выбран.".into())
            }
            Self::Import(Some(old), link, name, engine) => {
                store.edit_profile(&old, &link, &name, engine.unwrap_or(old.engine))?;
                Ok("Профиль сохранён.".into())
            }
            Self::Import(None, link, name, engine) => {
                let count = store.import_links(&link, &name, engine)?;
                Ok(format!("Импортировано профилей — {count}."))
            }
            Self::Delete(p) => {
                store.remove_profile(&p)?;
                Ok("Профиль удалён.".into())
            }
            Self::SaveSub(old, name, url, enabled, proxy) => {
                store.save_subscription(old.as_ref(), &name, &url, enabled, proxy)?;
                Ok("Подписка сохранена.".into())
            }
            Self::DeleteSub(s) => {
                store.remove_subscription(&s)?;
                Ok("Подписка удалена.".into())
            }
            Self::Refresh(ids, due) => {
                let count = ids.len();
                let mut failed = 0;
                let client = Download(stop.clone(), fetch);
                for id in ids {
                    if stop.load(Ordering::Acquire) {
                        return Err(Error::Superseded);
                    }
                    let result = if due {
                        store.refresh_due(&id, &client)
                    } else {
                        store.refresh(&id, &client)
                    };
                    if count == 1 {
                        let r = result?;
                        return Ok(format!(
                            "Добавлено {}, обновлено {}, удалено {}.",
                            r.added, r.updated, r.removed
                        ));
                    }
                    if matches!(result, Err(Error::Rollback)) {
                        return Err(Error::Rollback);
                    }
                    if result.is_err() {
                        failed += 1;
                    }
                }
                Ok(format!(
                    "Обновлено подписок — {} из {count}.",
                    count - failed
                ))
            }
        }
    }
}
