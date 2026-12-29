use crate::{Error, Result, Store, file};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;

// Private UI preference, not part of the shared .NET/Rust state.json schema.
// Stored alongside existing user data so normal migration and data removal
// retain/remove it together with the rest of the user's preferences.
#[derive(Default, Deserialize, Serialize)]
struct Appearance {
    dark: Option<bool>,
}

impl file::Document for Appearance {
    const NAME: &'static str = "appearance.json";
    fn valid_shape(json: &Value) -> bool {
        json.is_object()
    }
}

static APPEARANCE: Mutex<()> = Mutex::new(());

impl Store {
    pub fn load_dark_theme(&self) -> Result<Option<bool>> {
        let _lock = APPEARANCE.lock().map_err(|_| Error::Lock)?;
        Ok(file::read::<Appearance>(&self.root)?.value.dark)
    }

    pub fn save_dark_theme(&self, dark: bool) -> Result<()> {
        let _lock = APPEARANCE.lock().map_err(|_| Error::Lock)?;
        file::save(&self.root, &Appearance { dark: Some(dark) })
    }
}
