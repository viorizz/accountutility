//! Shared swap-engine primitives: process control, registry access and install
//! detection. Everything is on-demand — there is no background loop, no daemon.
//! Each platform module composes these into its own freeze/swap/unfreeze flow.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
    TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

use winreg::enums::*;
use winreg::RegKey;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, EngineError>;

// ---------- process control ----------

/// Force-terminate every running process whose image name is in `names`
/// (case-insensitive). Returns the count of processes asked to terminate.
/// Best-effort: a process we cannot open (access denied) is skipped.
pub fn kill_by_names(names: &[&str]) -> Result<usize> {
    let targets: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut pids: Vec<u32> = Vec::new();

    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Err(EngineError::Other("CreateToolhelp32Snapshot failed".into()));
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let name = utf16_to_string(&entry.szExeFile);
                if targets.iter().any(|t| name.eq_ignore_ascii_case(t)) {
                    pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }

    let mut killed = 0usize;
    for pid in &pids {
        let opened = unsafe { OpenProcess(PROCESS_TERMINATE, 0, *pid) };
        if opened.is_null() {
            continue;
        }
        let ok = unsafe { TerminateProcess(opened, 1) };
        let _ = unsafe { CloseHandle(opened) };
        if ok != 0 {
            killed += 1;
        }
    }
    Ok(killed)
}

/// Wait until no process matching `names` remains, up to `timeout`.
pub fn wait_until_none(names: &[&str], timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if matching_pids(names).is_empty() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    matching_pids(names).is_empty()
}

/// One snapshot row: (pid, parent pid, image name).
fn process_table() -> Vec<(u32, u32, String)> {
    let mut rows = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return rows;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                rows.push((entry.th32ProcessID, entry.th32ParentProcessID, utf16_to_string(&entry.szExeFile)));
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    rows
}

/// Image names of the processes whose parent is one of `parents` (by image
/// name, case-insensitive), minus `ignore` and the parents themselves. This is
/// how a launcher's running games show up: Steam and the Epic launcher spawn
/// them as direct children. Sorted, de-duplicated.
pub fn children_of(parents: &[&str], ignore: &[&str]) -> Vec<String> {
    let table = process_table();
    let is_in = |name: &str, set: &[&str]| set.iter().any(|t| name.eq_ignore_ascii_case(t));
    let parent_pids: Vec<u32> = table.iter().filter(|(_, _, n)| is_in(n, parents)).map(|(pid, _, _)| *pid).collect();
    let mut out: Vec<String> = table
        .iter()
        .filter(|(_, ppid, n)| parent_pids.contains(ppid) && !is_in(n, parents) && !is_in(n, ignore))
        .map(|(_, _, n)| n.clone())
        .collect();
    out.sort_by_key(|n| n.to_ascii_lowercase());
    out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    out
}

fn matching_pids(names: &[&str]) -> Vec<u32> {
    let targets: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut pids = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return pids;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let name = utf16_to_string(&entry.szExeFile);
                if targets.iter().any(|t| name.eq_ignore_ascii_case(t)) {
                    pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    pids
}

fn utf16_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// True if any process matching `names` is running.
pub fn is_running(names: &[&str]) -> bool {
    !matching_pids(names).is_empty()
}

// ---------- process launch ----------

/// Launch an executable detached, returning immediately.
pub fn launch(exe: &Path) -> Result<()> {
    std::process::Command::new(exe)
        .current_dir(exe.parent().unwrap_or(Path::new(".")))
        .spawn()
        .map_err(EngineError::Io)?;
    Ok(())
}

/// Launch an executable detached with extra arguments.
pub fn launch_with_args(exe: &str, args: &[String]) -> Result<()> {
    let exe_path = Path::new(exe);
    std::process::Command::new(exe_path)
        .args(args)
        .current_dir(exe_path.parent().unwrap_or(Path::new(".")))
        .spawn()
        .map_err(EngineError::Io)?;
    Ok(())
}

// ---------- registry ----------

/// Read a string value from HKLM, trying the 32-bit (WOW64) view first then the
/// native view. This matches how 32-bit installers (Steam) publish their paths.
pub fn read_hklm_string(path: &str, value: &str) -> Result<String> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for flags in [KEY_READ | KEY_WOW64_32KEY, KEY_READ | KEY_WOW64_64KEY] {
        if let Ok(key) = hklm.open_subkey_with_flags(path, flags) {
            if let Ok(v) = key.get_value::<String, _>(value) {
                return Ok(v);
            }
        }
    }
    Err(EngineError::NotFound(format!("HKLM\\{}:{}", path, value)))
}

/// Write a string value under HKCU\`path`. Creates the key if missing.
pub fn write_hkcu_string(path: &str, value: &str, data: &str) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(path)?;
    key.set_value(value, &data)?;
    Ok(())
}

/// Write a DWORD (u32) value under HKCU\`path`.
pub fn write_hkcu_dword(path: &str, value: &str, data: u32) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(path)?;
    key.set_value(value, &data)?;
    Ok(())
}

/// Read a string value from HKCU, if present.
pub fn read_hkcu_string(path: &str, value: &str) -> Result<String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu.open_subkey(path)?;
    let v: String = key.get_value(value)?;
    Ok(v)
}

/// Read a registry value from HKCU as a string, trying REG_SZ then DWORD.
/// Returns `(textual_value, is_dword)`.
pub fn read_hkcu_value(path: &str, value: &str) -> Result<(String, bool)> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu.open_subkey(path)?;
    if let Ok(s) = key.get_value::<String, _>(value) {
        return Ok((s, false));
    }
    if let Ok(d) = key.get_value::<u32, _>(value) {
        return Ok((d.to_string(), true));
    }
    Err(EngineError::NotFound(format!("HKCU\\{}:{}", path, value)))
}

/// Write a registry value under HKCU, choosing REG_SZ or REG_DWORD by `dword`.
pub fn write_hkcu_value(path: &str, value: &str, data: &str, dword: bool) -> Result<()> {
    if dword {
        let n: u32 = data.parse::<u32>().unwrap_or(0);
        write_hkcu_dword(path, value, n)
    } else {
        write_hkcu_string(path, value, data)
    }
}

/// Delete a value under HKCU\`path`, if present. No error if it's missing.
pub fn delete_hkcu_value(path: &str, value: &str) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey(path) {
        let _ = key.delete_value(value);
    }
    Ok(())
}

// ---------- path expansion ----------

/// Expand Windows-style `%VAR%` tokens using the process environment
/// (case-insensitive on the variable name). Unknown tokens are left as-is.
pub fn expand_env(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if let Some(end) = bytes[i + 1..].iter().position(|&b| b == b'%') {
                let name = &input[i + 1..i + 1 + end];
                if let Ok(val) = std::env::var(name) {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
                i += 1 + end + 1;
                continue;
            }
        }
        // Copy one UTF-8 char (paths are ASCII for the env tokens, but be safe).
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Resolve the Steam install root (the folder that contains `steam.exe`).
/// Order mirrors TcNo: registry SteamPath → default `Program Files (x86)\Steam`,
/// validated by the presence of `config\loginusers.vdf`.
pub fn steam_install_root() -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = [
        read_hklm_string("SOFTWARE\\Valve\\Steam", "SteamPath").ok(),
        Some(r"C:\Program Files (x86)\Steam".to_string()),
    ]
    .into_iter()
    .flatten()
    .map(PathBuf::from)
    .collect();

    for c in &candidates {
        if c.join("config").join("loginusers.vdf").is_file() {
            return Some(c.clone());
        }
    }
    // Fall back to the first candidate that at least contains steam.exe.
    candidates.into_iter().find(|c| c.join("steam.exe").is_file())
}

/// True if `p` contains glob metacharacters.
pub fn has_glob(p: &str) -> bool {
    p.contains('*') || p.contains('?')
}

/// Split an expanded path with possible glob into (base_dir, pattern).
pub fn split_glob(path: &str) -> (PathBuf, String) {
    let parent = Path::new(path).parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let pat = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    (parent, pat)
}
