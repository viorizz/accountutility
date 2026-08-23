//! Discord account switching, built on the generic account-block engine.
//!
//! Session state (from Platforms.json): a set of files and directories under
//! `%AppData%\discord\` — most importantly `Local Storage\leveldb\`, which holds
//! the login. The unique id and display name are read from that leveldb's
//! `_https://discord.comMultiAccountStore` key (see [`leveldb_reader`]).
//!
//! Switching = close Discord (Electron), swap the whole session file set for
//! the target account's snapshot, relaunch. No tokens are interpreted; the
//! leveldb bytes are copied verbatim.

use std::path::PathBuf;

use crate::account_block::{self, LoginItem, Spec};
use crate::leveldb_reader;
use crate::platforms::Account;
use crate::engine::{self, EngineError};

const KEY: &str = "discord";
const KILL: &[&str] = &["Discord.exe"];

fn exe_path() -> Option<PathBuf> {
    let p = engine::expand_env(r"%LocalAppData%\Discord\Update.exe");
    if PathBuf::from(&p).is_file() {
        Some(PathBuf::from(p))
    } else {
        None
    }
}

fn spec(exe: &str) -> Spec {
    let base = r"%AppData%\discord";
    Spec {
        key: KEY,
        kill_names: KILL,
        exe: exe.to_string(),
        launch_args: vec!["--processStart".into(), "Discord.exe".into()],
        login_items: vec![
            LoginItem::Path { live: format!(r"{}\blob_storage", base), cache_rel: "blob_storage".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Cache\index", base), cache_rel: r"Cache\index".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Cache\data_*", base), cache_rel: r"Cache".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Code Cache\js\index-dir\the-real-index", base), cache_rel: r"Code Cache\js\index-dir\the-real-index".into(), required: false },
            LoginItem::Path { live: format!(r"{}\DawnGraphiteCache\data_*", base), cache_rel: r"DawnGraphiteCache".into(), required: false },
            LoginItem::Path { live: format!(r"{}\DawnWebGPUCache\data_*", base), cache_rel: r"DawnWebGPUCache".into(), required: false },
            LoginItem::Path { live: format!(r"{}\GPUCache\data_*", base), cache_rel: r"GPUCache".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Local Storage\leveldb", base), cache_rel: r"Local Storage\leveldb".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Network", base), cache_rel: "Network".into(), required: false },
            LoginItem::Path { live: format!(r"{}\sentry", base), cache_rel: "sentry".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Service Worker\CacheStorage", base), cache_rel: r"Service Worker\CacheStorage".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Session Storage", base), cache_rel: r"Session Storage".into(), required: false },
            LoginItem::Path { live: format!(r"{}\shared_proto_db", base), cache_rel: "shared_proto_db".into(), required: false },
            LoginItem::Path { live: format!(r"{}\settings.json", base), cache_rel: "settings.json".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Network Persistent State", base), cache_rel: "Network Persistent State".into(), required: false },
            LoginItem::Path { live: format!(r"{}\Preferences", base), cache_rel: "Preferences".into(), required: false },
            LoginItem::Path { live: format!(r"{}\TransportSecurity", base), cache_rel: "TransportSecurity".into(), required: false },
        ],
        // PathListToClear == SAME_AS_LOGIN_FILES: wipe the live session first.
        clear_live: vec![
            format!(r"{}\blob_storage", base),
            format!(r"{}\Cache\index", base),
            format!(r"{}\Cache\data_*", base),
            format!(r"{}\Code Cache\js\index-dir\the-real-index", base),
            format!(r"{}\DawnGraphiteCache\data_*", base),
            format!(r"{}\DawnWebGPUCache\data_*", base),
            format!(r"{}\GPUCache\data_*", base),
            format!(r"{}\Local Storage\leveldb", base),
            format!(r"{}\Network", base),
            format!(r"{}\sentry", base),
            format!(r"{}\Service Worker\CacheStorage", base),
            format!(r"{}\Session Storage", base),
            format!(r"{}\shared_proto_db", base),
            format!(r"{}\settings.json", base),
            format!(r"{}\Network Persistent State", base),
            format!(r"{}\Preferences", base),
            format!(r"{}\TransportSecurity", base),
        ],
    }
}

fn current_uid() -> String {
    leveldb_reader::read_identity()
        .map(|i| i.id)
        .unwrap_or_default()
}

pub fn installed() -> bool {
    exe_path().is_some()
}

pub fn is_running() -> bool {
    engine::is_running(KILL)
}

pub fn list_accounts() -> Result<Vec<Account>, EngineError> {
    let ids = account_block::read_ids(KEY);
    let cur = current_uid();
    let mut out: Vec<Account> = ids
        .iter()
        .map(|(uid, name)| Account {
            id: uid.clone(),
            name: name.clone(),
            account_name: String::new(),
            current: !cur.is_empty() && uid.eq_ignore_ascii_case(&cur),
            last_used: account_block::last_used(KEY, name),
            platform: "discord",
        })
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    Ok(out)
}

/// Snapshot the currently-signed-in Discord account. If `name` is empty, the
/// live username from the leveldb is used.
pub fn save_current(name: &str) -> Result<Account, EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Discord install".into()))?
        .to_string_lossy()
        .into_owned();
    let identity = leveldb_reader::read_identity()
        .ok_or_else(|| EngineError::NotFound("Discord session (sign in first)".into()))?;
    let display = {
        let n = name.trim();
        if n.is_empty() {
            identity.username.clone()
        } else {
            n.to_string()
        }
    };
    if display.is_empty() {
        return Err(EngineError::Other("could not determine an account name".into()));
    }
    let id = identity.id.clone();
    let s = spec(&exe);
    account_block::save_current(&s, &display, || Ok(id.clone()))?;
    Ok(Account {
        id,
        name: display,
        account_name: identity.username,
        current: true,
        last_used: String::new(),
        platform: "discord",
    })
}

pub fn switch(uid: &str, relaunch: bool) -> Result<(), EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Discord install".into()))?
        .to_string_lossy()
        .into_owned();
    let s = spec(&exe);
    account_block::switch(&s, uid, relaunch, || Ok(current_uid()))
}

pub fn remove(uid: &str) -> Result<(), EngineError> {
    let exe = exe_path()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    account_block::remove(&spec(&exe), uid)
}

/// Wipe Discord's live session and relaunch so the user can sign into a new
/// account. Follow up with [`save_current`] to capture it.
pub fn add_new(relaunch: bool) -> Result<(), EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Discord install".into()))?
        .to_string_lossy()
        .into_owned();
    account_block::add_new(&spec(&exe), relaunch)
}

/// Safety backups of the live Discord session, newest first.
pub fn list_backups() -> Vec<account_block::Backup> {
    account_block::list_backups(KEY)
}

/// Put a safety backup back as the live session (see `account_block::restore_backup`).
pub fn restore_backup(backup: &std::path::Path, relaunch: bool) -> Result<(), EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Discord install".into()))?
        .to_string_lossy()
        .into_owned();
    account_block::restore_backup(&spec(&exe), backup, relaunch)
}

pub fn delete_backup(backup: &std::path::Path) -> Result<(), EngineError> {
    account_block::delete_backup(KEY, backup)
}

/// Accounts AccSwitch knows that we do not (see `account_block::importable`).
pub fn importable() -> Vec<(String, String)> {
    account_block::importable(KEY)
}

pub fn import_from_accswitch() -> Result<Vec<String>, EngineError> {
    account_block::import_from_accswitch(KEY)
}
