//! Platform switcher modules. Each platform owns its own add/list/switch/remove
//! flow, composing the shared swap-engine primitives in `crate::engine`.
//! [`Platform`] is the uniform facade the TUI talks to.

pub mod discord;
pub mod epic;
pub mod steam;

use std::path::Path;

use crate::account_block::Backup;
use crate::engine::EngineError;

/// Account descriptor shared across platforms. Platform-specific ids
/// (SteamID64, Epic AccountId, Discord user id) live in `id`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Account {
    pub id: String,
    /// Primary display name.
    pub name: String,
    /// Secondary name (account/login name) where distinct from the display name.
    pub account_name: String,
    /// True if this account holds the current active session for its platform.
    pub current: bool,
    /// Human-friendly last-used hint, when known.
    pub last_used: String,
    /// Platform key: "steam" | "epic" | "discord".
    pub platform: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Steam,
    Epic,
    Discord,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::Steam, Platform::Epic, Platform::Discord];

    pub fn key(self) -> &'static str {
        match self {
            Platform::Steam => "steam",
            Platform::Epic => "epic",
            Platform::Discord => "discord",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Platform::Steam => "Steam",
            Platform::Epic => "Epic Games",
            Platform::Discord => "Discord",
        }
    }

    /// Name of the client process we have to close before a switch.
    pub fn client(self) -> &'static str {
        match self {
            Platform::Steam => "Steam",
            Platform::Epic => "Epic Games Launcher",
            Platform::Discord => "Discord",
        }
    }

    /// Steam keeps every remembered login itself, so accounts appear on their
    /// own; Epic and Discord hold one session at a time and must be saved.
    pub fn needs_save(self) -> bool {
        !matches!(self, Platform::Steam)
    }

    pub fn installed(self) -> bool {
        match self {
            Platform::Steam => steam::installed(),
            Platform::Epic => epic::installed(),
            Platform::Discord => discord::installed(),
        }
    }

    pub fn is_running(self) -> bool {
        match self {
            Platform::Steam => steam::is_running(),
            Platform::Epic => epic::is_running(),
            Platform::Discord => discord::is_running(),
        }
    }

    pub fn list(self) -> Result<Vec<Account>, EngineError> {
        match self {
            Platform::Steam => steam::list_accounts().map(|v| v.into_iter().map(Account::from).collect()),
            Platform::Epic => epic::list_accounts(),
            Platform::Discord => discord::list_accounts(),
        }
    }

    pub fn switch(self, id: &str, relaunch: bool) -> Result<(), EngineError> {
        match self {
            Platform::Steam => steam::switch(id, relaunch),
            Platform::Epic => epic::switch(id, relaunch),
            Platform::Discord => discord::switch(id, relaunch),
        }
    }

    pub fn remove(self, id: &str) -> Result<(), EngineError> {
        match self {
            Platform::Steam => steam::remove(id),
            Platform::Epic => epic::remove(id),
            Platform::Discord => discord::remove(id),
        }
    }

    /// Sign out / wipe the live session and (optionally) relaunch the client
    /// so the user can log into a new account.
    pub fn add_new(self, relaunch: bool) -> Result<(), EngineError> {
        match self {
            Platform::Steam => steam::sign_out_current(relaunch),
            Platform::Epic => epic::add_new(relaunch),
            Platform::Discord => discord::add_new(relaunch),
        }
    }

    /// Snapshot the live session under `name` (Epic / Discord only).
    pub fn save_current(self, name: &str) -> Result<Account, EngineError> {
        match self {
            Platform::Steam => Err(EngineError::Other("Steam remembers logins by itself — nothing to save".into())),
            Platform::Epic => epic::save_current(name),
            Platform::Discord => discord::save_current(name),
        }
    }
}

impl Platform {
    /// Safety backups taken before every wipe of the live session (Epic /
    /// Discord). Steam keeps a single `loginusers.vdf_last` instead.
    pub fn list_backups(self) -> Vec<Backup> {
        match self {
            Platform::Steam => Vec::new(),
            Platform::Epic => epic::list_backups(),
            Platform::Discord => discord::list_backups(),
        }
    }

    /// Put a safety backup back as the live session. The current live
    /// session is backed up first, so this is itself undoable.
    pub fn restore_backup(self, backup: &Path, relaunch: bool) -> Result<(), EngineError> {
        match self {
            Platform::Steam => Err(EngineError::Other("Steam has no session backups to restore".into())),
            Platform::Epic => epic::restore_backup(backup, relaunch),
            Platform::Discord => discord::restore_backup(backup, relaunch),
        }
    }

    /// Games currently launched by this platform's client (image names).
    /// Discord launches nothing, so it is always empty there.
    pub fn running_games(self) -> Vec<String> {
        match self {
            Platform::Steam => steam::running_games(),
            Platform::Epic => epic::running_games(),
            Platform::Discord => Vec::new(),
        }
    }

    /// Accounts found in the predecessor AccSwitch's store that are not in
    /// ours yet, as `(uid, name)`. Steam needs no import (Steam itself
    /// remembers the logins).
    pub fn importable(self) -> Vec<(String, String)> {
        match self {
            Platform::Steam => Vec::new(),
            Platform::Epic => epic::importable(),
            Platform::Discord => discord::importable(),
        }
    }

    /// Copy the importable AccSwitch snapshots into our store; returns the
    /// names imported.
    pub fn import_from_accswitch(self) -> Result<Vec<String>, EngineError> {
        match self {
            Platform::Steam => Ok(Vec::new()),
            Platform::Epic => epic::import_from_accswitch(),
            Platform::Discord => discord::import_from_accswitch(),
        }
    }

    pub fn delete_backup(self, backup: &Path) -> Result<(), EngineError> {
        match self {
            Platform::Steam => Err(EngineError::Other("Steam has no session backups".into())),
            Platform::Epic => epic::delete_backup(backup),
            Platform::Discord => discord::delete_backup(backup),
        }
    }
}

impl From<steam::SteamAccount> for Account {
    fn from(s: steam::SteamAccount) -> Self {
        let last_used = s
            .timestamp
            .parse::<i64>()
            .ok()
            .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
            .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default();
        Account {
            id: s.steam_id64,
            name: s.persona_name,
            account_name: s.account_name,
            current: s.current,
            last_used,
            platform: "steam",
        }
    }
}
