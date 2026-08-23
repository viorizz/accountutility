//! Local, non-secret state under `%APPDATA%\accountutility`:
//! `config.json` (settings + display-name overrides) and the per-platform
//! session snapshots in `platforms\<key>\` (see `account_block`). No
//! credential is ever interpreted or stored on its own — snapshots are
//! verbatim copies of the clients' own session files.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use utility_core::config::CoreSettings;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(flatten)]
    pub core: CoreSettings,
    /// Relaunch the client after swapping its session.
    #[serde(default = "yes")]
    pub relaunch_after_switch: bool,
    /// Warn before a switch when a game launched by that client is running.
    #[serde(default = "yes")]
    pub warn_game_running: bool,
    /// The first-run "import from AccSwitch?" prompt has been shown once.
    #[serde(default)]
    pub import_prompted: bool,
    /// Display-name overrides keyed by `"<platform>:<id>"`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
}

fn yes() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Config {
            core: CoreSettings::default(),
            relaunch_after_switch: true,
            warn_game_running: true,
            import_prompted: false,
            labels: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn label_key(platform: &str, id: &str) -> String {
        format!("{platform}:{id}")
    }

    pub fn label(&self, platform: &str, id: &str) -> Option<&str> {
        self.labels.get(&Self::label_key(platform, id)).map(String::as_str)
    }
}

/// `%APPDATA%\accountutility` (falls back to the current directory if APPDATA
/// is unset, which never happens on a real Windows session).
pub fn data_dir() -> PathBuf {
    utility_core::config::dir().unwrap_or_else(|| PathBuf::from("."))
}
