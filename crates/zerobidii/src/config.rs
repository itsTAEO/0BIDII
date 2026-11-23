//! Where 0BIDII keeps things (~/0BIDII by default) and its small settings file.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::{env, util, APP_NAME};

/// All of 0BIDII's folders hang off one root, so tests can point it anywhere.
#[derive(Debug, Clone, PartialEq)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Paths { root: root.into() }
    }

    /// `$OBIDI_HOME`, or `~/0BIDII` (moving a folder from before a rename over, once).
    pub fn default_root() -> PathBuf {
        if let Some(h) = env("HOME") {
            return PathBuf::from(h);
        }
        data_dir_in(&util::home_dir())
    }

    pub fn from_env() -> Self {
        Paths::new(Self::default_root())
    }

    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
    pub fn discovery(&self) -> PathBuf {
        self.root.join("discovery")
    }
    pub fn service(&self) -> PathBuf {
        self.root.join("service")
    }
    pub fn link(&self) -> PathBuf {
        self.root.join("link")
    }
    pub fn logos(&self) -> PathBuf {
        self.root.join("logos")
    }
    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.json")
    }

    pub fn load_config(&self) -> Map<String, Value> {
        load_config_at(&self.config_file())
    }

    /// Merge `changes` into config.json. A `null` value removes the key.
    pub fn save_config(&self, changes: Map<String, Value>) -> Map<String, Value> {
        save_config_at(&self.config_file(), changes)
    }

    pub fn config_str(&self, key: &str) -> Option<String> {
        self.load_config().get(key).and_then(|v| v.as_str().map(str::to_string))
    }

    pub fn config_bool(&self, key: &str) -> bool {
        self.load_config().get(key).map(truthy).unwrap_or(false)
    }
}

/// `~/0BIDII`, migrating `~/0BiDi` or `~/CivicOBD` (folders from before the renames) once.
pub fn data_dir_in(home: &Path) -> PathBuf {
    let new = home.join(APP_NAME);
    let old_names = ["0BiDi", "CivicOBD"]; // old names, from before the renames
    for old in old_names {
        let prev = home.join(old);
        if prev.is_dir() && !new.exists() && fs::rename(&prev, &new).is_err() {
            return prev;
        }
    }
    new
}

pub fn load_config_at(path: &Path) -> Map<String, Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub fn save_config_at(path: &Path, changes: Map<String, Value>) -> Map<String, Value> {
    let mut cfg = load_config_at(path);
    for (k, v) in changes {
        cfg.insert(k, v);
    }
    let write = || -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_string_pretty(&cfg).unwrap_or_default())
    };
    if let Err(e) = write() {
        eprintln!("0bidii: couldn't save settings: {e}");
    }
    cfg
}

/// Python truthiness for JSON values.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Build a JSON object from pairs: `obj([("a", json!(1))])`.
pub fn obj<const N: usize>(pairs: [(&str, Value); N]) -> Map<String, Value> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_data_folder_moves_to_the_new_name() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("0BiDi/logs")).unwrap(); // old name
        fs::write(tmp.path().join("0BiDi/logs/drive.csv"), "x").unwrap(); // old name
        let new = data_dir_in(tmp.path());
        assert_eq!(new, tmp.path().join("0BIDII"));
        assert_eq!(fs::read_to_string(new.join("logs/drive.csv")).unwrap(), "x");
        assert!(!tmp.path().join("0BiDi").exists()); // old name
    }

    #[test]
    fn settings_merge_and_survive() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::new(tmp.path());
        p.save_config(obj([("theme", "light".into())]));
        p.save_config(obj([("auto_connect", true.into())]));
        let c = p.load_config();
        assert_eq!(c["theme"], "light");
        assert_eq!(c["auto_connect"], true);
    }
}
