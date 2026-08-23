//! Epic Games account switching, built on the generic account-block engine.
//!
//! Session state (from Platforms.json):
//!   - file:  `%LocalAppData%\EpicGamesLauncher\Saved\Config\WindowsEditor\GameUserSettings.ini`
//!   - reg:   `HKCU\Software\Epic Games\Unreal Engine\Identifiers:AccountId`
//!
//! The `AccountId` registry value is the platform's unique id (REGKEY method).
//! Switching = snapshot the current block, clear, restore the target's block.

use std::path::PathBuf;

use crate::account_block::{self, LoginItem, Spec};
use crate::platforms::Account;
use crate::engine::{self, EngineError};

const KEY: &str = "epic";
const KILL: &[&str] = &["EpicGamesLauncher.exe"];
const REG_IDENTIFIERS: &str = "Software\\Epic Games\\Unreal Engine\\Identifiers";
const REG_VALUE_ACCOUNTID: &str = "AccountId";

fn exe_candidates() -> Vec<String> {
    vec![
        r"%ProgramFiles(x86)%\Epic Games\Launcher\Portal\Binaries\Win32\EpicGamesLauncher.exe".into(),
        r"%ProgramFiles%\Epic Games\Launcher\Portal\Binaries\Win32\EpicGamesLauncher.exe".into(),
    ]
}

fn exe_path() -> Option<PathBuf> {
    for c in exe_candidates() {
        let p = engine::expand_env(&c);
        if PathBuf::from(&p).is_file() {
            return Some(PathBuf::from(p));
        }
    }
    None
}

fn spec(exe: &str) -> Spec {
    Spec {
        key: KEY,
        kill_names: KILL,
        exe: exe.to_string(),
        launch_args: vec![],
        login_items: vec![
            LoginItem::Path {
                live: r"%LocalAppData%\EpicGamesLauncher\Saved\Config\WindowsEditor\GameUserSettings.ini".into(),
                cache_rel: "GameUserSettings.ini".into(),
                required: true,
            },
            LoginItem::Reg {
                key_path: REG_IDENTIFIERS.into(),
                value: REG_VALUE_ACCOUNTID.into(),
                cache_key: REG_VALUE_ACCOUNTID.into(),
                required: true,
            },
        ],
        // `add_new` wipes the saved-login file so the launcher shows a fresh
        // sign-in; switching overwrites it from cache during restore instead.
        clear_live: vec![
            r"%LocalAppData%\EpicGamesLauncher\Saved\Config\WindowsEditor\GameUserSettings.ini".into(),
        ],
    }
}

/// Resolve the current live `AccountId`, or empty if not signed in / not installed.
fn current_uid() -> String {
    engine::read_hkcu_string(REG_IDENTIFIERS, REG_VALUE_ACCOUNTID)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// The launcher's own child processes that are not games.
const HELPERS: &[&str] = &[
    "EpicWebHelper.exe",
    "EpicOnlineServicesHost.exe",
    "EpicOnlineServicesUserHelper.exe",
    "EpicOnlineServicesUIHelper.exe",
    "EpicGamesLauncher.exe",
    "CrashReportClient.exe",
    "UnrealCEFSubProcess.exe",
    "EOSOverlayRenderer-Win64-Shipping.exe",
    "EpicOnlineServices.exe",
];

/// Image names of games currently launched by the Epic launcher.
pub fn running_games() -> Vec<String> {
    engine::children_of(KILL, HELPERS)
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
            platform: "epic",
        })
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    Ok(out)
}

/// Snapshot the currently-signed-in Epic account under `name`.
pub fn save_current(name: &str) -> Result<Account, EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Epic install".into()))?
        .to_string_lossy()
        .into_owned();
    let s = spec(&exe);
    let uid = account_block::save_current(&s, name, || {
        let u = current_uid();
        if u.is_empty() {
            return Err(EngineError::NotFound("Epic AccountId".into()));
        }
        Ok(u)
    })?;
    Ok(Account {
        id: uid,
        name: name.to_string(),
        account_name: String::new(),
        current: true,
        last_used: String::new(),
        platform: "epic",
    })
}

pub fn switch(uid: &str, relaunch: bool) -> Result<(), EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Epic install".into()))?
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

/// Wipe the live Epic session and relaunch the launcher so the user can sign
/// into a new account themselves. Follow up with [`save_current`] to capture it.
pub fn add_new(relaunch: bool) -> Result<(), EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Epic install".into()))?
        .to_string_lossy()
        .into_owned();
    account_block::add_new(&spec(&exe), relaunch)
}

/// Safety backups of the live Epic session, newest first.
pub fn list_backups() -> Vec<account_block::Backup> {
    account_block::list_backups(KEY)
}

/// Put a safety backup back as the live session (see `account_block::restore_backup`).
pub fn restore_backup(backup: &std::path::Path, relaunch: bool) -> Result<(), EngineError> {
    let exe = exe_path()
        .ok_or_else(|| EngineError::NotFound("Epic install".into()))?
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
