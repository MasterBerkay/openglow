//! Restore tokens of the ScreenCast portal, one per monitor choice.
//!
//! A token lets the portal start the same screen again without showing its
//! picker. Every token can be used once: a successful start returns a new one,
//! which replaces the old. They live in their own small file next to
//! `settings.json`, because they change on every start and the settings file
//! is owned by the UI.

use std::collections::BTreeMap;
use std::path::PathBuf;

const FILE: &str = "screencast-tokens.json";

#[derive(Clone)]
pub struct TokenStore {
    path: PathBuf,
}

impl TokenStore {
    pub fn new(dir: Option<PathBuf>) -> Self {
        let dir = dir.unwrap_or_else(default_dir);
        Self { path: dir.join(FILE) }
    }

    fn load(&self) -> BTreeMap<String, String> {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.load().remove(key)
    }

    pub fn set(&self, key: &str, token: Option<&str>) {
        let mut all = self.load();
        match token {
            Some(t) => all.insert(key.to_string(), t.to_string()),
            None => all.remove(key),
        };
        if let Err(e) = self.write(&all) {
            log::warn!("could not save the screen sharing token: {e}");
        }
    }

    /// Forgets all tokens.
    pub fn clear(&self) {
        if let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("could not remove {}: {e}", self.path.display());
        }
    }

    fn write(&self, all: &BTreeMap<String, String>) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(all).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, &self.path)
    }
}

/// `$XDG_CONFIG_HOME/dev.openglow.app` (the folder that also holds settings.json).
fn default_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("dev.openglow.app")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_round_trip_per_key() {
        let dir = std::env::temp_dir().join(format!("openglow-token-test-{}", std::process::id()));
        let store = TokenStore::new(Some(dir.clone()));
        assert_eq!(store.get("DP-1"), None);
        store.set("DP-1", Some("a"));
        store.set("", Some("b"));
        assert_eq!(store.get("DP-1").as_deref(), Some("a"));
        assert_eq!(store.get("").as_deref(), Some("b"));
        store.set("DP-1", None);
        assert_eq!(store.get("DP-1"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
