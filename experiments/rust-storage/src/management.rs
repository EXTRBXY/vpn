use crate::{
    AppState, Engine, Error, PROFILES, Profile, ProfileList, Result, STATE, Store, file,
    vless::label,
};
use std::collections::HashSet;

impl Store {
    pub fn select_profile(&self, id: &str) -> Result<()> {
        self.select_for_launch(Some(id), None)
    }

    pub fn select_for_launch(&self, id: Option<&str>, mode: Option<crate::Mode>) -> Result<()> {
        if id.is_none() && mode.is_none() {
            return Ok(());
        }
        let _lock = PROFILES.lock().map_err(|_| Error::Lock)?;
        let selected = if let Some(id) = id {
            let rows: Vec<Profile> = file::load_for_update(&self.root)?.value;
            Some(
                rows.into_iter()
                    .find(|p| p.id.eq_ignore_ascii_case(id))
                    .ok_or(Error::Superseded)?
                    .id,
            )
        } else {
            None
        };
        self.update_settings(|s| {
            if selected.is_some() {
                choose(s, selected);
            }
            if let Some(mode) = mode {
                s.mode = mode;
            }
        })?;
        Ok(())
    }

    pub(crate) fn update_selection(
        &self,
        list: &ProfileList,
        old_id: Option<&str>,
        replacement: Option<&str>,
        manual: bool,
    ) -> Result<()> {
        let _lock = STATE.lock().map_err(|_| Error::Lock)?;
        let mut state: AppState = file::load_for_update(&self.root)?.value;
        let old = state
            .active_profile_id
            .as_deref()
            .or(state.disconnected_profile_id.as_deref())
            .filter(|s| !s.trim().is_empty());
        let next = if manual
            && (old.is_none()
                || old_id.is_some_and(|id| old.is_some_and(|s| s.eq_ignore_ascii_case(id))))
            && replacement.is_some()
        {
            replacement.map(String::from)
        } else if old.is_some_and(|id| !list.visible.iter().any(|p| p.id.eq_ignore_ascii_case(id)))
        {
            if manual {
                list.visible.first().map(|p| p.id.clone())
            } else {
                None
            }
        } else {
            return Ok(());
        };
        choose(&mut state, next);
        state.ensure_builtins();
        state.normalize()?;
        file::save(&self.root, &state)
    }

    /// Проверяем все строки до записи. Повторный импорт сохраняет движок ручной версии.
    pub fn import_links(&self, text: &str, name: &str, engine: Option<Engine>) -> Result<usize> {
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for link in text
            .trim_start_matches('\u{feff}')
            .split(['\n', '\r'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let p = Profile::from_vless(link)?;
            if seen.insert(p.id.clone()) {
                rows.push(p);
            }
        }
        if rows.is_empty() {
            return Err(Error::Invalid("Вставьте ссылку VLESS."));
        }
        if rows.len() == 1 && !label(name).is_empty() {
            rows[0].name = label(name);
        }
        let count = rows.len();
        self.edit_rows(None, rows, engine)?;
        Ok(count)
    }

    pub fn edit_profile(
        &self,
        previous: &Profile,
        link: &str,
        name: &str,
        engine: Engine,
    ) -> Result<()> {
        let mut p = Profile::from_vless(link)?;
        if !label(name).is_empty() {
            p.name = label(name);
        }
        self.edit_rows(Some(previous), vec![p], Some(engine))
    }

    pub fn remove_profile(&self, previous: &Profile) -> Result<()> {
        self.edit_rows(Some(previous), vec![], None)
    }

    fn edit_rows(
        &self,
        previous: Option<&Profile>,
        mut incoming: Vec<Profile>,
        engine: Option<Engine>,
    ) -> Result<()> {
        let _lock = PROFILES.lock().map_err(|_| Error::Lock)?;
        let original: Vec<Profile> = file::load_for_update(&self.root)?.value;
        let mut rows = original.clone();
        let replacement = incoming.first().map(|p| p.id.clone());
        if let Some(old) = previous {
            if !original.contains(old) {
                return Err(Error::Superseded);
            }
            // Редактирование версии подписки создаёт ручное переопределение.
            if incoming.is_empty()
                || (old.subscription_id.is_none() && replacement.as_ref() != Some(&old.id))
            {
                rows.retain(|p| p != old);
            }
        }
        let mut manual: std::collections::HashMap<_, _> = rows
            .iter()
            .enumerate()
            .filter(|(_, p)| p.subscription_id.is_none())
            .map(|(i, p)| (p.id.to_ascii_lowercase(), i))
            .collect();
        for mut p in incoming.drain(..) {
            let index = manual.get(&p.id).copied();
            if previous.is_some_and(|old| !old.id.eq_ignore_ascii_case(&p.id)) && index.is_some() {
                return Err(Error::Invalid(
                    "Другой ручной профиль уже использует эту ссылку.",
                ));
            }
            p.set_engine(
                engine
                    .or_else(|| index.map(|i| rows[i].engine))
                    .unwrap_or_default(),
            )?;
            if let Some(i) = index {
                rows[i] = p;
            } else {
                manual.insert(p.id.clone(), rows.len());
                rows.push(p);
            }
        }
        file::save_and_commit(&self.root, &rows, &original, || {
            self.update_selection(
                &ProfileList::new(rows.clone()),
                previous.map(|p| p.id.as_str()),
                replacement.as_deref(),
                true,
            )
        })
    }
}

fn choose(state: &mut AppState, id: Option<String>) {
    state.profile_selection_required = id.is_none();
    state.active_profile_id = id;
    state.disconnected_profile_id = None;
}
