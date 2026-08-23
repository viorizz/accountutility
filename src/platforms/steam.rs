//! Steam account switching.
//!
//! Mechanics (reverse-engineered from base-tcno, verified against its tests):
//!
//! - Account list and session markers live in `{Steam}\config\loginusers.vdf`,
//!   a VDF file with one object per SteamID64 holding `AccountName`, `PersonaName`,
//!   `Timestamp`, `MostRecent`, `AutoLogin`, `RememberPassword`, ...
//! - The active session is the single account with `AutoLogin = "1"` (current
//!   Steam), falling back to `MostRecent = "1"` for legacy layouts. Ambiguous
//!   (zero or multiple) means "no current account".
//! - Switching: kill Steam processes → back up `loginusers.vdf` → `.vdf_last`,
//!   rewrite the file marking the target with `MostRecent`/`AutoLogin`/
//!   `RememberPassword = "1"` and every other account `= "0"` → set
//!   `HKCU\Software\Valve\Steam\AutoLoginUser` (account name) and
//!   `RememberPassword` (DWORD 1) → relaunch `steam.exe`.
//! - No password, token or 2FA secret is ever read or written. Steam's own
//!   remembered-login token does all the work once the markers point at it.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;

use crate::engine::{self, EngineError};
use crate::vdf::{self, Value};

const REG_BASE: &str = "Software\\Valve\\Steam";
const STEAM_EXES: &[&str] = &["steam.exe", "steamwebhelper.exe", "GameOverlayUI.exe"];

#[derive(Debug, Clone, Serialize)]
pub struct SteamAccount {
    pub steam_id64: String,
    pub persona_name: String,
    pub account_name: String,
    pub timestamp: String,
    pub current: bool,
}

fn loginusers_path() -> Result<PathBuf, EngineError> {
    let root = engine::steam_install_root().ok_or_else(|| EngineError::NotFound("Steam install".into()))?;
    Ok(root.join("config").join("loginusers.vdf"))
}

fn steam_exe() -> Result<PathBuf, EngineError> {
    let root = engine::steam_install_root().ok_or_else(|| EngineError::NotFound("Steam install".into()))?;
    Ok(root.join("steam.exe"))
}

/// Load the `users` container from loginusers.vdf (with `.vdf_last` fallback).
fn load_users_container() -> Result<Vec<Value>, EngineError> {
    let path = loginusers_path()?;
    let raw = match fs::read(&path) {
        Ok(b) => b,
        Err(_) => {
            // Try the last-known-good backup.
            let alt = path.with_extension("vdf_last");
            fs::read(&alt).map_err(EngineError::Io)?
        }
    };
    let text = String::from_utf8_lossy(&raw).into_owned();
    let root = vdf::parse(&text).map_err(|e| EngineError::Other(format!("vdf parse: {e}")))?;
    // Prefer a "users" child; otherwise treat the root itself as the container.
    if let Some(u) = root.get("users") {
        Ok(u.children.clone())
    } else {
        Ok(root.children.clone())
    }
}

fn account_from_node(node: &Value) -> SteamAccount {
    SteamAccount {
        steam_id64: node.key.clone(),
        persona_name: node.str("PersonaName"),
        account_name: node.str("AccountName"),
        timestamp: node.str("Timestamp"),
        current: false,
    }
}

/// Resolve the active session id from the current file.
fn active_id(users: &[Value]) -> Option<String> {
    // Current Steam uses "AutoLogin"; fall back to legacy "MostRecent".
    let autologin: Vec<&Value> = users
        .iter()
        .filter(|u| u.str("AutoLogin") == "1")
        .collect();
    if !autologin.is_empty() {
        return if autologin.len() == 1 {
            Some(autologin[0].key.clone())
        } else {
            None
        };
    }
    let mostrecent: Vec<&Value> = users
        .iter()
        .filter(|u| u.str("MostRecent") == "1")
        .collect();
    if mostrecent.len() == 1 {
        Some(mostrecent[0].key.clone())
    } else {
        None
    }
}

/// List every saved Steam account, marking the active session.
pub fn list_accounts() -> Result<Vec<SteamAccount>, EngineError> {
    let users = load_users_container()?;
    let cur = active_id(&users);
    let mut out: Vec<SteamAccount> = users
        .iter()
        .map(account_from_node)
        .map(|mut a| {
            a.current = cur.as_deref() == Some(&a.steam_id64);
            a
        })
        .filter(|a| !(a.persona_name.is_empty() && a.account_name.is_empty()))
        .collect();
    // Most-recently-used first (descending timestamp), stable on ties.
    out.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    Ok(out)
}

/// Is Steam currently running?
pub fn is_running() -> bool {
    engine::is_running(STEAM_EXES)
}

/// True if a Steam install with loginusers.vdf is present.
pub fn installed() -> bool {
    engine::steam_install_root()
        .map(|r| r.join("config").join("loginusers.vdf").is_file())
        .unwrap_or(false)
}

/// Write the users container back as a `"users" { ... }` document.
fn write_users_document(users: &[Value]) -> String {
    let mut root = Value::default();
    let mut container = Value::new_obj("users");
    container.children = users.to_vec();
    root.children.push(container);
    vdf::serialize(&root)
}

/// Switch to the account with `steam_id64`. No-op if it is already the single
/// active session. When `relaunch` is set, Steam is restarted afterwards.
/// Steam's own child processes that are not games.
const HELPERS: &[&str] = &[
    "steamwebhelper.exe",
    "steamservice.exe",
    "steamerrorreporter.exe",
    "steamerrorreporter64.exe",
    "gameoverlayui.exe",
    "steam_monitor.exe",
    "crashhandler.exe",
    "crashhandler64.exe",
];

/// Image names of games currently launched by Steam.
pub fn running_games() -> Vec<String> {
    engine::children_of(&["steam.exe"], HELPERS)
}

pub fn switch(steam_id64: &str, relaunch: bool) -> Result<(), EngineError> {
    let path = loginusers_path()?;
    let users = load_users_container()?;

    // Skip work if already the unambiguous active session.
    if let Some(cur) = active_id(&users) {
        if cur == steam_id64 && !engine::is_running(STEAM_EXES) {
            return Ok(());
        }
    }

    // Kill Steam before touching its files.
    engine::kill_by_names(STEAM_EXES)?;
    engine::wait_until_none(STEAM_EXES, Duration::from_secs(10));

    // Flip the session markers, preserving every other field/key/order.
    let mut next = users.clone();
    let target = steam_id64.trim();
    let mut auto_user = String::new();
    for u in next.iter_mut() {
        let selected = u.key == target;
        u.set_leaf("MostRecent", if selected { "1" } else { "0" });
        u.set_leaf("AutoLogin", if selected { "1" } else { "0" });
        u.set_leaf("RememberPassword", if selected { "1" } else { "0" });
        if selected {
            auto_user = u.str("AccountName");
        }
    }

    // Back up the current file, then write the new one.
    if let Ok(prev) = fs::read(&path) {
        if !prev.is_empty() {
            let _ = fs::write(path.with_extension("vdf_last"), prev);
        }
    }
    fs::write(&path, write_users_document(&next))?;

    // Point Steam's autologin at the chosen account.
    engine::write_hkcu_string(REG_BASE, "AutoLoginUser", &auto_user)?;
    engine::write_hkcu_dword(REG_BASE, "RememberPassword", 1)?;

    if relaunch {
        engine::launch(&steam_exe()?)?;
    }
    Ok(())
}

/// Remove an account from loginusers.vdf (does not touch Steam's servers; it
/// only forgets the local remembered-login entry).
pub fn remove(steam_id64: &str) -> Result<(), EngineError> {
    let path = loginusers_path()?;
    let users = load_users_container()?;
    let target = steam_id64.trim();
    let next: Vec<Value> = users.into_iter().filter(|u| u.key != target).collect();

    if let Ok(prev) = fs::read(&path) {
        if !prev.is_empty() {
            let _ = fs::write(path.with_extension("vdf_last"), prev);
        }
    }
    fs::write(&path, write_users_document(&next))?;
    Ok(())
}

/// Sign out of the current Steam account so Steam shows its login screen — used
/// to add a new account. Clears the autologin markers and the `AutoLoginUser`
/// registry value, then relaunches Steam. Existing accounts stay saved.
pub fn sign_out_current(relaunch: bool) -> Result<(), EngineError> {
    let path = loginusers_path()?;
    let users = load_users_container()?;

    engine::kill_by_names(STEAM_EXES)?;
    engine::wait_until_none(STEAM_EXES, Duration::from_secs(10));

    let mut next = users.clone();
    for u in next.iter_mut() {
        u.set_leaf("MostRecent", "0");
        u.set_leaf("AutoLogin", "0");
        u.set_leaf("RememberPassword", "0");
    }
    if let Ok(prev) = fs::read(&path) {
        if !prev.is_empty() {
            let _ = fs::write(path.with_extension("vdf_last"), prev);
        }
    }
    fs::write(&path, write_users_document(&next))?;
    let _ = engine::delete_hkcu_value(REG_BASE, "AutoLoginUser");

    if relaunch {
        engine::launch(&steam_exe()?)?;
    }
    Ok(())
}
