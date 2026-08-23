//! Generic account-block engine for the "freeze / swap / unfreeze" platforms
//! (Epic, Discord). Each platform owns a [`Spec`] describing its session files
//! and registry values; this module snapshots that block into a per-account
//! cache and restores it to switch accounts.
//!
//! Storage layout under `%AppData%\AccSwitch\platforms\<key>\`:
//!   - `ids.json`  → `{ "<uniqueId>": "<displayName>" }`
//!   - `<safeName>/`  → copied login files + `reg.json`
//!
//! No credentials are interpreted: files and registry cells are copied verbatim
//! and only ever written back to the same platform's own locations.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::store;
use crate::engine::{self, expand_env, has_glob, EngineError};

/// One piece of session state to snapshot and restore.
#[allow(dead_code)]
pub enum LoginItem {
    /// A file, directory, or glob of files copied to/from `cache_rel`.
    Path { live: String, cache_rel: String, required: bool },
    /// An `HKCU` registry value persisted in `reg.json` under `cache_key`.
    Reg { key_path: String, value: String, cache_key: String, required: bool },
}

/// A platform's switcher definition.
pub struct Spec {
    pub key: &'static str,
    pub kill_names: &'static [&'static str],
    pub exe: String,
    pub launch_args: Vec<String>,
    pub login_items: Vec<LoginItem>,
    /// Live paths/globs to wipe before restoring (Discord's "SAME_AS_LOGIN_FILES").
    pub clear_live: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct RegDump(BTreeMap<String, RegEntry>);

#[derive(Serialize, Deserialize)]
struct RegEntry {
    value: String,
    dword: bool,
}

// ---------- storage paths ----------

pub fn platform_dir(key: &str) -> PathBuf {
    store::data_dir().join("platforms").join(key)
}

fn ids_path(key: &str) -> PathBuf {
    platform_dir(key).join("ids.json")
}

pub fn cache_root(key: &str, name: &str) -> PathBuf {
    platform_dir(key).join(sanitize_name(name))
}

/// Read the uid → display-name map.
pub fn read_ids(key: &str) -> BTreeMap<String, String> {
    match fs::read(ids_path(key)) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(_) => BTreeMap::new(),
    }
}

pub fn write_ids(key: &str, map: &BTreeMap<String, String>) -> Result<(), EngineError> {
    fs::create_dir_all(platform_dir(key))?;
    let bytes = serde_json::to_vec_pretty(map).expect("ids serialize");
    fs::write(ids_path(key), bytes).map_err(EngineError::Io)
}

fn sanitize_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.trim().chars() {
        match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => out.push('_'),
            c if (c as u32) < 0x20 => out.push('_'),
            _ => out.push(c),
        }
    }
    // Windows drops trailing dots/spaces from folder names; do it explicitly so
    // the cache path we compute is the one that actually exists on disk.
    let trimmed = out.trim_end_matches(['.', ' ']).to_string();
    if trimmed.is_empty() {
        return "_".to_string();
    }
    trimmed
}

// ---------- per-snapshot metadata ----------

#[derive(Serialize, Deserialize, Default)]
struct Meta {
    /// Unix seconds of the last save or switch to this snapshot.
    last_used: i64,
}

fn meta_path(key: &str, name: &str) -> PathBuf {
    cache_root(key, name).join("meta.json")
}

/// Record "now" as the last time this snapshot was saved or switched to.
fn touch_meta(key: &str, name: &str) {
    let m = Meta { last_used: chrono::Local::now().timestamp() };
    if let Ok(json) = serde_json::to_vec_pretty(&m) {
        let _ = fs::write(meta_path(key, name), json);
    }
}

/// Human `YYYY-MM-DD HH:MM` of the snapshot's last save/switch, or empty.
/// Snapshots without `meta.json` (imported from AccSwitch, or saved before
/// it existed) fall back to the newest file in the snapshot — `fs::copy`
/// keeps last-write times on Windows, so imports show when they were saved.
pub fn last_used(key: &str, name: &str) -> String {
    let from_meta = fs::read(meta_path(key, name))
        .ok()
        .and_then(|b| serde_json::from_slice::<Meta>(&b).ok())
        .and_then(|m| chrono::DateTime::from_timestamp(m.last_used, 0))
        .map(|d| d.with_timezone(&chrono::Local));
    let when = from_meta.or_else(|| {
        fs::read_dir(cache_root(key, name))
            .ok()?
            .flatten()
            .filter_map(|e| e.metadata().ok()?.modified().ok())
            .max()
            .map(chrono::DateTime::<chrono::Local>::from)
    });
    when.map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

// ---------- import from AccSwitch ----------

/// AccSwitch (the predecessor) kept the very same layout under
/// `%APPDATA%\AccSwitch\platforms\<key>\` — `ids.json` + one folder per
/// account. Importing copies (never moves) what is not already known.
pub fn accswitch_platform_dir(key: &str) -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    let dir = PathBuf::from(base).join("AccSwitch").join("platforms").join(key);
    dir.is_dir().then_some(dir)
}

/// `(uid, name)` pairs in AccSwitch's store that we do not have yet.
pub fn importable(key: &str) -> Vec<(String, String)> {
    let Some(dir) = accswitch_platform_dir(key) else { return Vec::new() };
    let theirs: BTreeMap<String, String> = fs::read(dir.join("ids.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let ours = read_ids(key);
    theirs
        .into_iter()
        .filter(|(uid, name)| !ours.contains_key(uid) && dir.join(sanitize_name(name)).is_dir())
        .collect()
}

/// Copy every importable AccSwitch snapshot into our store. Returns the names
/// imported. Existing accounts (same uid) are left untouched.
pub fn import_from_accswitch(key: &str) -> Result<Vec<String>, EngineError> {
    let todo = importable(key);
    if todo.is_empty() {
        return Ok(Vec::new());
    }
    let dir = accswitch_platform_dir(key).ok_or_else(|| EngineError::NotFound("AccSwitch store".into()))?;
    let mut ids = read_ids(key);
    let mut done = Vec::new();
    for (uid, name) in todo {
        let dest = cache_root(key, &name);
        if dest.is_dir() {
            // A folder with that name but another uid: do not clobber it.
            utility_core::logger::log(format!("{key}: import skipped {name} — {} already exists", dest.display()));
            continue;
        }
        copy_dir(&dir.join(sanitize_name(&name)), &dest)?;
        ids.insert(uid, name.clone());
        done.push(name);
    }
    write_ids(key, &ids)?;
    utility_core::logger::log(format!("{key}: imported {} account(s) from AccSwitch: {}", done.len(), done.join(", ")));
    Ok(done)
}

// ---------- file helpers ----------

fn rm_rf(p: &Path) {
    let meta = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(_) => return,
    };
    let _ = if meta.is_dir() { fs::remove_dir_all(p) } else { fs::remove_file(p) };
}

fn copy_file(src: &Path, dst: &Path) -> Result<(), EngineError> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(src, dst).map_err(EngineError::Io)?;
    Ok(())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<(), EngineError> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            copy_file(&from, &to)?;
        }
    }
    Ok(())
}

/// Resolve where a non-glob source lands inside the cache root. A trailing
/// separator (or empty) on `cache_rel` means "into a directory".
fn cache_target(cache_root: &Path, cache_rel: &str, src_basename: &str) -> PathBuf {
    let ends_dir = cache_rel.is_empty() || cache_rel.ends_with('/') || cache_rel.ends_with('\\');
    if ends_dir {
        cache_root.join(cache_rel.trim_end_matches(['/', '\\'])).join(src_basename)
    } else {
        cache_root.join(cache_rel)
    }
}

// ---------- snapshot (save) ----------

/// Snapshot the currently-live session for `account_name`, returning its uid.
/// `resolve_uid` reads the platform's current unique id from live state.
pub fn save_current<F>(spec: &Spec, account_name: &str, resolve_uid: F) -> Result<String, EngineError>
where
    F: Fn() -> Result<String, EngineError>,
{
    engine::kill_by_names(spec.kill_names)?;
    engine::wait_until_none(spec.kill_names, Duration::from_secs(15));

    let uid = resolve_uid()?;
    let dest = cache_root(spec.key, account_name);
    rm_rf(&dest);
    snapshot_to(spec, &dest)?;

    let mut ids = read_ids(spec.key);
    ids.insert(uid.clone(), account_name.to_string());
    write_ids(spec.key, &ids)?;
    touch_meta(spec.key, account_name);

    Ok(uid)
}

/// Copy every login item of the live session into `dest` (files verbatim,
/// registry cells into `reg.json`). Required items that are missing abort.
fn snapshot_to(spec: &Spec, dest: &Path) -> Result<(), EngineError> {
    fs::create_dir_all(dest)?;
    let mut reg_dump = RegDump::default();

    for item in &spec.login_items {
        match item {
            LoginItem::Path { live, cache_rel, required } => {
                let live_expanded = expand_env(live);
                if has_glob(&live_expanded) {
                    let target_dir = dest.join(cache_rel.trim_end_matches(['/', '\\']));
                    fs::create_dir_all(&target_dir)?;
                    let matched: Vec<PathBuf> = glob::glob(&live_expanded)
                        .map_err(|e| EngineError::Other(e.to_string()))?
                        .flatten()
                        .collect();
                    if matched.is_empty() && *required {
                        return Err(EngineError::NotFound(live_expanded));
                    }
                    for m in matched {
                        let base = m.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        let to = target_dir.join(&base);
                        if m.is_dir() { copy_dir(&m, &to)?; } else { copy_file(&m, &to)?; }
                    }
                    continue;
                }
                let meta = match fs::symlink_metadata(&live_expanded) {
                    Ok(m) => m,
                    Err(e) => {
                        if *required {
                            return Err(EngineError::Io(e));
                        }
                        continue;
                    }
                };
                if meta.is_dir() {
                    let target_dir = dest.join(cache_rel.trim_end_matches(['/', '\\']));
                    copy_dir(Path::new(&live_expanded), &target_dir)?;
                } else {
                    let base = Path::new(&live_expanded)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let to = cache_target(dest, cache_rel, &base);
                    if let Err(e) = copy_file(Path::new(&live_expanded), &to) {
                        if *required {
                            return Err(e);
                        }
                    }
                }
            }
            LoginItem::Reg { key_path, value, cache_key, required } => {
                match engine::read_hkcu_value(key_path, value) {
                    Ok((val, dword)) => {
                        reg_dump.0.insert(cache_key.clone(), RegEntry { value: val, dword });
                    }
                    Err(e) if *required => return Err(e),
                    Err(_) => {}
                }
            }
        }
    }

    if !reg_dump.0.is_empty() {
        let json = serde_json::to_vec_pretty(&reg_dump).expect("reg serialize");
        fs::write(dest.join("reg.json"), json)?;
    }
    Ok(())
}

// ---------- safety backup ----------

/// How many live-session backups to keep per platform.
const KEEP_BACKUPS: usize = 3;

pub fn backup_dir(key: &str) -> PathBuf {
    store::data_dir().join("backup").join(key)
}

/// Before any wipe of the live session, copy it to
/// `backup\<key>\<timestamp>\` so a switch can never lose a session that was
/// not saved as an account. Oldest backups beyond [`KEEP_BACKUPS`] are pruned.
/// A required item that is missing means there is no live session to lose
/// (nobody signed in): that is logged and the wipe proceeds without a backup.
pub fn backup_live(spec: &Spec) -> Result<Option<PathBuf>, EngineError> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let dest = backup_dir(spec.key).join(stamp);
    if let Err(e) = snapshot_to(spec, &dest) {
        rm_rf(&dest);
        utility_core::logger::log(format!("{}: no live session to back up ({e})", spec.key));
        return Ok(None);
    }
    utility_core::logger::log(format!("{}: live session backed up to {}", spec.key, dest.display()));
    if let Ok(entries) = fs::read_dir(backup_dir(spec.key)) {
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        while dirs.len() > KEEP_BACKUPS {
            rm_rf(&dirs.remove(0));
        }
    }
    Ok(Some(dest))
}

/// One safety backup of a live session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub path: PathBuf,
    /// Folder name, `YYYYMMDD-HHMMSS`.
    pub stamp: String,
    /// `YYYY-MM-DD HH:MM:SS` derived from the stamp.
    pub when: String,
    /// Total bytes of the copied files.
    pub size: u64,
}

/// Safety backups for a platform, newest first.
pub fn list_backups(key: &str) -> Vec<Backup> {
    let mut out: Vec<Backup> = match fs::read_dir(backup_dir(key)) {
        Ok(entries) => entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .filter_map(|path| {
                let stamp = path.file_name()?.to_string_lossy().into_owned();
                let when = format_stamp(&stamp)?;
                let size = dir_size(&path);
                Some(Backup { path, stamp, when, size })
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    out.sort_by(|a, b| b.stamp.cmp(&a.stamp));
    out
}

/// `20260823-141500` → `2026-08-23 14:15:00`; `None` for anything that is not
/// one of our stamps (stray folders are ignored rather than offered).
fn format_stamp(stamp: &str) -> Option<String> {
    let b = stamp.as_bytes();
    if b.len() != 15 || b[8] != b'-' || !b[..8].iter().chain(&b[9..]).all(u8::is_ascii_digit) {
        return None;
    }
    Some(format!(
        "{}-{}-{} {}:{}:{}",
        &stamp[0..4],
        &stamp[4..6],
        &stamp[6..8],
        &stamp[9..11],
        &stamp[11..13],
        &stamp[13..15]
    ))
}

fn dir_size(p: &Path) -> u64 {
    let mut total = 0;
    if let Ok(entries) = fs::read_dir(p) {
        for e in entries.flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => total += dir_size(&e.path()),
                Ok(m) => total += m.len(),
                Err(_) => {}
            }
        }
    }
    total
}

/// Put a safety backup back as the live session: close the client, back up
/// what is live right now (so this is itself undoable), wipe, copy the backup
/// in, optionally relaunch. The backup folder is kept.
pub fn restore_backup(spec: &Spec, backup: &Path, relaunch: bool) -> Result<(), EngineError> {
    if !backup.is_dir() {
        return Err(EngineError::NotFound(format!("backup: {}", backup.display())));
    }
    // Only ever restore from our own backup folder.
    let root = backup_dir(spec.key);
    if backup.parent() != Some(root.as_path()) {
        return Err(EngineError::Other(format!("{} is not under {}", backup.display(), root.display())));
    }
    engine::kill_by_names(spec.kill_names)?;
    engine::wait_until_none(spec.kill_names, Duration::from_secs(15));
    backup_live(spec)?;
    clear_session(spec)?;
    restore_from(spec, backup)?;
    utility_core::logger::log(format!("{}: restored live session from {}", spec.key, backup.display()));
    if relaunch {
        engine::launch_with_args(&spec.exe, &spec.launch_args)?;
    }
    Ok(())
}

/// Delete one safety backup folder.
pub fn delete_backup(key: &str, backup: &Path) -> Result<(), EngineError> {
    let root = backup_dir(key);
    if backup.parent() != Some(root.as_path()) {
        return Err(EngineError::Other(format!("{} is not under {}", backup.display(), root.display())));
    }
    fs::remove_dir_all(backup).map_err(EngineError::Io)
}

// ---------- restore (login) ----------

fn restore(spec: &Spec, account_name: &str) -> Result<(), EngineError> {
    let src = cache_root(spec.key, account_name);
    if !src.is_dir() {
        return Err(EngineError::NotFound(format!("account cache: {}", src.display())));
    }
    restore_from(spec, &src)
}

/// Copy every login item from a snapshot directory (an account cache or a
/// safety backup — both are written by [`snapshot_to`]) back to the live
/// locations, and write its `reg.json` cells back to the registry.
fn restore_from(spec: &Spec, src: &Path) -> Result<(), EngineError> {
    let reg_dump: RegDump = match fs::read(src.join("reg.json")) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(_) => RegDump::default(),
    };

    for item in &spec.login_items {
        match item {
            LoginItem::Path { live, cache_rel, required } => {
                let live_expanded = expand_env(live);
                if has_glob(&live_expanded) {
                    let cache_dir = src.join(cache_rel.trim_end_matches(['/', '\\']));
                    let dest_base = engine::split_glob(&live_expanded).0;
                    match fs::read_dir(&cache_dir) {
                        Ok(entries) => {
                            for e in entries.flatten() {
                                let from = e.path();
                                let to = dest_base.join(e.file_name());
                                if from.is_dir() { copy_dir(&from, &to)?; } else { copy_file(&from, &to)?; }
                            }
                        }
                        Err(e) if *required => return Err(EngineError::Io(e)),
                        Err(_) => {}
                    }
                } else {
                    let cache_path = src.join(cache_rel.trim_end_matches(['/', '\\']));
                    match fs::symlink_metadata(&cache_path) {
                        Ok(m) if m.is_dir() => {
                            copy_dir(&cache_path, Path::new(&live_expanded))?;
                        }
                        Ok(_) => {
                            if let Some(parent) = Path::new(&live_expanded).parent() {
                                fs::create_dir_all(parent)?;
                            }
                            if let Err(e) = copy_file(&cache_path, Path::new(&live_expanded)) {
                                if *required {
                                    return Err(e);
                                }
                            }
                        }
                        Err(e) if *required => return Err(EngineError::Io(e)),
                        Err(_) => {}
                    }
                }
            }
            LoginItem::Reg { key_path, value, cache_key, required } => {
                if let Some(entry) = reg_dump.0.get(cache_key) {
                    engine::write_hkcu_value(key_path, value, &entry.value, entry.dword)?;
                } else if *required {
                    return Err(EngineError::NotFound(format!("reg entry {}", cache_key)));
                }
            }
        }
    }
    Ok(())
}

// ---------- clear ----------

/// Delete the live session paths (files/dirs/globs) listed in `spec.clear_live`.
pub fn clear_session(spec: &Spec) -> Result<(), EngineError> {
    for p in &spec.clear_live {
        let expanded = expand_env(p);
        if has_glob(&expanded) {
            for m in glob::glob(&expanded).map_err(|e| EngineError::Other(e.to_string()))?.flatten() {
                rm_rf(&m);
            }
        } else {
            rm_rf(Path::new(&expanded));
        }
    }
    Ok(())
}

// ---------- switch / remove / add ----------

/// Switch to the account identified by `target_uid`.
pub fn switch<F>(spec: &Spec, target_uid: &str, relaunch: bool, resolve_uid: F) -> Result<(), EngineError>
where
    F: Fn() -> Result<String, EngineError>,
{
    let cur = resolve_uid().ok();
    if let Some(c) = cur.as_deref() {
        if !c.is_empty() && c == target_uid {
            return Ok(());
        }
    }

    engine::kill_by_names(spec.kill_names)?;
    engine::wait_until_none(spec.kill_names, Duration::from_secs(15));

    // Freeze the outgoing session under its name, if known.
    if let Some(c) = cur.as_deref() {
        if !c.is_empty() {
            let ids = read_ids(spec.key);
            if let Some(prev_name) = ids.get(c) {
                save_current(spec, prev_name, resolve_uid)?;
            }
        }
    }

    // Wipe the live session (after a safety backup), then restore the target account's block.
    backup_live(spec)?;
    clear_session(spec)?;

    let ids = read_ids(spec.key);
    let target_name = ids
        .get(target_uid)
        .cloned()
        .ok_or_else(|| EngineError::NotFound(format!("account id: {}", target_uid)))?;
    restore(spec, &target_name)?;
    touch_meta(spec.key, &target_name);

    if relaunch {
        engine::launch_with_args(&spec.exe, &spec.launch_args)?;
    }
    Ok(())
}

/// Forget an account: delete its cache and drop it from ids.json.
pub fn remove(spec: &Spec, uid: &str) -> Result<(), EngineError> {
    let mut ids = read_ids(spec.key);
    if let Some(name) = ids.remove(uid) {
        rm_rf(&cache_root(spec.key, &name));
    }
    write_ids(spec.key, &ids)?;
    Ok(())
}

/// "Add new account": close the client, wipe its live session so the launcher
/// shows a fresh login screen, then relaunch it. The user signs in themselves;
/// a later save captures the new session.
pub fn add_new(spec: &Spec, relaunch: bool) -> Result<(), EngineError> {
    engine::kill_by_names(spec.kill_names)?;
    engine::wait_until_none(spec.kill_names, Duration::from_secs(15));
    backup_live(spec)?;
    clear_session(spec)?;
    if relaunch {
        engine::launch_with_args(&spec.exe, &spec.launch_args)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_formatting() {
        assert_eq!(format_stamp("20260823-141500").as_deref(), Some("2026-08-23 14:15:00"));
        assert_eq!(format_stamp("2026-08-23"), None);
        assert_eq!(format_stamp("20260823-14150x"), None);
        assert_eq!(format_stamp("notabackup"), None);
    }

    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize_name("  my:acc/ount? "), "my_acc_ount_");
        assert_eq!(sanitize_name(""), "_");
        assert_eq!(sanitize_name("Rizzzyyy."), "Rizzzyyy");
        assert_eq!(sanitize_name("..."), "_");
    }
}
