//! What Link remembers between runs: odometer/MPG tracker, oil life, Honda's
//! oil-life recipe once found, and the last status. Lives in ~/0BIDII/link/.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::oil_life::OilLife;
use super::status::Tracker;

/// How to read Honda's own oil-life number, once the hunter found it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    pub header: String,
    pub did: String,
    pub offset: usize,
    pub width: usize,
    pub scale: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkState {
    pub tracker: Tracker,
    pub oil: OilLife,
    #[serde(rename = "honda_oil_recipe")]
    pub recipe: Option<Recipe>,
    pub last_status: Option<Map<String, Value>>,
    pub settings: Map<String, Value>,
}

pub struct LinkStore {
    pub folder: PathBuf,
    pub path: PathBuf,
    state: Mutex<LinkState>,
}

impl LinkStore {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        let folder = folder.into();
        let path = folder.join("state.json");
        let state = fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        LinkStore { folder, path, state: Mutex::new(state) }
    }

    pub fn lock(&self) -> MutexGuard<'_, LinkState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Write the state you hold the lock on (atomically, via a temp file).
    pub fn save(&self, st: &LinkState) {
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(&self.folder)?;
            let tmp = self.path.with_extension("tmp");
            fs::write(&tmp, serde_json::to_string_pretty(st).unwrap_or_default())?;
            fs::rename(&tmp, &self.path)
        };
        let _ = write();
    }

    pub fn hunt_dir(&self) -> PathBuf {
        self.folder.join("hunt")
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }
}
