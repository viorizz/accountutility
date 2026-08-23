//! Read-only access to Discord's Local Storage LevelDB to extract the current
//! account identity (id, username, avatar). Discord stores this under the
//! `_https://discord.comMultiAccountStore` key as JSON: `state.users[0]`.
//!
//! The live database is locked while Discord runs, so we copy the folder to a
//! temp directory and open the copy. Reading never touches credentials — only
//! the public user id / name / avatar reference that the client itself caches.

use std::fs;
use std::path::PathBuf;

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiscordIdentity {
    pub id: String,
    pub username: String,
    pub avatar: String,
}

fn db_path() -> PathBuf {
    let appdata = std::env::var("AppData").unwrap_or_default();
    PathBuf::from(appdata)
        .join("discord")
        .join("Local Storage")
        .join("leveldb")
}

/// Copy a directory tree (best-effort), used to snapshot the live leveldb so we
/// can open it without contending Discord's lock.
fn copy_dir(src: &PathBuf, dst: &PathBuf) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Read the current Discord identity from the live Local Storage. Returns
/// `None` if Discord is not signed in, not installed, or the value can't be read.
pub fn read_identity() -> Option<DiscordIdentity> {
    let live = db_path();
    if !live.is_dir() {
        return None;
    }

    // Work on a temp copy so we never fight Discord's LOCK file.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("accountutility-dsc-{}", stamp));
    if copy_dir(&live, &tmp).is_err() {
        return None;
    }

    let result = read_from_dir(&tmp);
    let _ = fs::remove_dir_all(&tmp);
    result
}

fn read_from_dir(dir: &PathBuf) -> Option<DiscordIdentity> {
    let opts = rusty_leveldb::Options { create_if_missing: false, ..Default::default() };
    let mut db = rusty_leveldb::DB::open(dir, opts).ok()?;

    // Scan for the MultiAccountStore key. Chrome prefixes keys with control
    // bytes, so match case-insensitively after stripping non-printables.
    use rusty_leveldb::LdbIterator;
    let mut iter = db.new_iter().ok()?;
    let mut best: Option<Vec<u8>> = None;
    while let Some((k, v)) = iter.next() {
        let knorm: String = k
            .iter()
            .filter(|&&b| b >= 0x20 && b != 0x7f)
            .map(|&b| (b as char).to_ascii_lowercase())
            .collect();
        if knorm.contains("multiaccountstore") {
            best = Some(v);
        }
    }

    let raw = best?;
    parse_identity(&raw)
}

fn parse_identity(raw: &[u8]) -> Option<DiscordIdentity> {
    // Chrome may store the value verbatim (UTF-8 JSON) or with a leading type
    // byte. Try a few offsets until JSON parses.
    for skip in 0..=2 {
        if raw.len() <= skip {
            break;
        }
        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw[skip..]) {
            let user = val.get("state").and_then(|s| s.get("users"))?.get(0)?;
            let id = user.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if id.is_empty() {
                return None;
            }
            return Some(DiscordIdentity {
                id,
                username: user.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                avatar: user.get("avatar").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            });
        }
    }
    None
}
