use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use utility_core::config::CoreSettings;
use utility_core::logger;
use utility_core::shell::{self, Help, Product, Shell};
use utility_core::ui::Hint;

use crate::account_block::Backup;
use crate::platforms::{Account, Platform};
use crate::store::Config;
use crate::ui;

/// Everything we know about one platform, refreshed by the scan thread.
#[derive(Debug, Clone, Default)]
pub struct PlatformState {
    pub installed: bool,
    pub running: bool,
    pub accounts: Vec<Account>,
    pub error: Option<String>,
}

pub enum AppEvent {
    Scanned(Vec<PlatformState>),
    Running(Vec<bool>),
    /// Outcome of a switch / save / remove / add-new; triggers a rescan.
    OpDone(Result<String, String>),
}

/// Something that changes a client's session; goes through [`Modal::Confirm`]
/// when the client is running (it will be closed) or the action forgets data.
#[derive(Debug, Clone)]
pub enum Action {
    Switch(Platform, Account),
    Remove(Platform, Account),
    AddNew(Platform),
    /// Put a safety backup back as the live session.
    RestoreBackup(Platform, Backup),
    DeleteBackup(Platform, Backup),
    /// Copy AccSwitch's snapshots into our store: `(platform, [names])`.
    Import(Vec<(Platform, Vec<String>)>),
}

impl Action {
    /// The client this action closes, if any.
    pub fn platform(&self) -> Option<Platform> {
        match self {
            Action::Switch(p, _) | Action::AddNew(p) | Action::RestoreBackup(p, _) => Some(*p),
            Action::Remove(..) | Action::DeleteBackup(..) | Action::Import(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputPurpose {
    /// Name for the live Epic/Discord session being saved.
    SaveName(Platform),
    /// Display-name override for an account.
    Rename(Platform),
}

pub enum Modal {
    None,
    Confirm(Action),
    Input { purpose: InputPurpose, id: String, buf: String },
    /// An operation runs in the background; the title says which.
    Busy(String),
    /// Browser for the safety backups of one platform.
    Backups { platform: Platform, items: Vec<Backup>, sel: usize },
}

pub struct App {
    pub shell: Shell,
    pub cfg: Config,
    pub modal: Modal,
    pub platforms: Vec<PlatformState>,
    /// Index into `Platform::ALL`.
    pub tab: usize,
    /// Selected account per platform.
    pub sel: [usize; 3],
    pub scanning: bool,
    /// Reopen the backup browser for this platform when the running op finishes.
    reopen_backups: Option<Platform>,
    /// Games found running under the client of the action being confirmed.
    pub games_running: Vec<String>,
    first_scan: bool,
    last_poll: Instant,
    tx: Sender<AppEvent>,
    rx: Receiver<AppEvent>,
}

impl App {
    pub fn new(cfg: Config) -> Self {
        Self::with_shell(Shell::new(&crate::APP, ui::THEME), cfg)
    }

    /// Same, without the network: `Shell::offline` — for tests.
    #[cfg(test)]
    pub fn offline(cfg: Config) -> Self {
        Self::with_shell(Shell::offline(&crate::APP, ui::THEME), cfg)
    }

    fn with_shell(shell: Shell, cfg: Config) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut app = App {
            shell,
            cfg,
            modal: Modal::None,
            platforms: vec![PlatformState::default(); Platform::ALL.len()],
            tab: 0,
            sel: [0; 3],
            scanning: false,
            reopen_backups: None,
            games_running: Vec::new(),
            first_scan: true,
            last_poll: Instant::now(),
            tx,
            rx,
        };
        app.rescan();
        app
    }

    pub fn platform(&self) -> Platform {
        Platform::ALL[self.tab]
    }

    pub fn state(&self) -> &PlatformState {
        &self.platforms[self.tab]
    }

    pub fn selected(&self) -> Option<&Account> {
        self.state().accounts.get(self.sel[self.tab])
    }

    /// Display name honouring the user's label override.
    pub fn display_name(&self, a: &Account) -> String {
        self.cfg.label(a.platform, &a.id).map(str::to_string).unwrap_or_else(|| a.name.clone())
    }

    fn set_status(&mut self, msg: impl Into<String>, is_err: bool) {
        self.shell.set_status(msg, is_err);
    }

    // ---------- background work ----------

    fn rescan(&mut self) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let states = Platform::ALL
                .iter()
                .map(|p| {
                    let installed = p.installed();
                    let (accounts, error) = if installed {
                        match p.list() {
                            Ok(a) => (a, None),
                            Err(e) => (Vec::new(), Some(e.to_string())),
                        }
                    } else {
                        (Vec::new(), None)
                    };
                    PlatformState { installed, running: p.is_running(), accounts, error }
                })
                .collect();
            let _ = tx.send(AppEvent::Scanned(states));
        });
    }

    fn poll_running(&self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let running = Platform::ALL.iter().map(|p| p.is_running()).collect();
            let _ = tx.send(AppEvent::Running(running));
        });
    }

    fn run_action(&mut self, action: Action) {
        let relaunch = self.cfg.relaunch_after_switch;
        let name = match &action {
            Action::Switch(_, a) | Action::Remove(_, a) => self.display_name(a),
            Action::RestoreBackup(_, b) | Action::DeleteBackup(_, b) => b.when.clone(),
            Action::AddNew(_) | Action::Import(_) => String::new(),
        };
        let title = match &action {
            Action::Switch(p, _) => format!("Switching {} to {name}…", p.label()),
            Action::Remove(p, _) => format!("Forgetting {name} on {}…", p.label()),
            Action::AddNew(p) => format!("Signing out of {}…", p.label()),
            Action::RestoreBackup(p, _) => format!("Restoring the {} backup from {name}…", p.label()),
            Action::DeleteBackup(p, _) => format!("Deleting the {} backup from {name}…", p.label()),
            Action::Import(_) => "Importing accounts from AccSwitch…".to_string(),
        };
        self.games_running.clear();
        logger::log(format!("action: {title}"));
        self.modal = Modal::Busy(title);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = match action {
                Action::Switch(p, a) => p.switch(&a.id, relaunch).map(|_| {
                    let tail = if relaunch { " and relaunched" } else { "" };
                    format!("{} switched to {name}{tail}", p.label())
                }),
                Action::Remove(p, a) => p.remove(&a.id).map(|_| format!("{name} forgotten on {}", p.label())),
                Action::AddNew(p) => p.add_new(relaunch).map(|_| {
                    let tail = if p.needs_save() { ", then press s here to save it" } else { "" };
                    format!("{} signed out — log into the new account{tail}", p.label())
                }),
                Action::RestoreBackup(p, b) => p.restore_backup(&b.path, relaunch).map(|_| {
                    let tail = if relaunch { " and relaunched" } else { "" };
                    format!("{} session restored from the {name} backup{tail}", p.label())
                }),
                Action::DeleteBackup(p, b) => {
                    p.delete_backup(&b.path).map(|_| format!("{} backup from {name} deleted", p.label()))
                }
                Action::Import(plan) => {
                    let mut total = 0;
                    let mut err = None;
                    for (p, _) in plan {
                        match p.import_from_accswitch() {
                            Ok(names) => total += names.len(),
                            Err(e) => err = Some(format!("{}: {e}", p.label())),
                        }
                    }
                    match err {
                        Some(e) if total == 0 => Err(crate::engine::EngineError::Other(e)),
                        Some(e) => Ok(format!("imported {total} account(s) from AccSwitch; {e}")),
                        None => Ok(format!("imported {total} account(s) from AccSwitch (copied, AccSwitch's store is untouched)")),
                    }
                }
            };
            let _ = tx.send(AppEvent::OpDone(r.map_err(|e| e.to_string())));
        });
    }

    fn run_save(&mut self, p: Platform, name: String) {
        self.modal = Modal::Busy(format!("Saving the live {} session…", p.label()));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = p.save_current(&name).map(|a| format!("{} session saved as {}", p.label(), a.name));
            let _ = tx.send(AppEvent::OpDone(r.map_err(|e| e.to_string())));
        });
    }

    // ---------- events ----------

    fn on_event(&mut self, ev: AppEvent) {
        match ev {
            AppEvent::Scanned(states) => {
                self.platforms = states;
                self.scanning = false;
                for (i, s) in self.platforms.iter().enumerate() {
                    self.sel[i] = self.sel[i].min(s.accounts.len().saturating_sub(1));
                }
                // Land on the first installed platform at startup.
                if self.first_scan {
                    self.first_scan = false;
                    if let Some(i) = self.platforms.iter().position(|s| s.installed) {
                        self.tab = i;
                    }
                    // Once: offer to bring over AccSwitch's accounts when we have none.
                    let ours_empty = Platform::ALL
                        .iter()
                        .zip(&self.platforms)
                        .all(|(p, s)| !p.needs_save() || s.accounts.is_empty());
                    if !self.cfg.import_prompted && ours_empty && matches!(self.modal, Modal::None) {
                        let plan = self.import_plan();
                        if !plan.is_empty() {
                            self.cfg.import_prompted = true;
                            self.save_cfg();
                            self.modal = Modal::Confirm(Action::Import(plan));
                        }
                    }
                }
            }
            AppEvent::Running(r) => {
                for (s, running) in self.platforms.iter_mut().zip(r) {
                    s.running = running;
                }
            }
            AppEvent::OpDone(r) => {
                if matches!(self.modal, Modal::Busy(_)) {
                    self.modal = Modal::None;
                }
                match r {
                    Ok(msg) => self.set_status(msg, false),
                    Err(e) => self.set_status(e, true),
                }
                if let Some(p) = self.reopen_backups.take() {
                    self.open_backups(p);
                }
                self.rescan();
            }
        }
    }

    /// Keys while one of our own modals is open. Always consumed.
    fn on_modal_key(&mut self, k: KeyEvent) {
        match &mut self.modal {
            Modal::None | Modal::Busy(_) => {}
            Modal::Confirm(action) => match k.code {
                KeyCode::Enter | KeyCode::Char('y') => {
                    let action = action.clone();
                    if let Action::DeleteBackup(p, _) = &action {
                        self.reopen_backups = Some(*p);
                    }
                    self.run_action(action);
                }
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('q') => {
                    // Backup actions back out to the browser, not the main screen.
                    self.games_running.clear();
                    match action {
                        Action::RestoreBackup(p, _) | Action::DeleteBackup(p, _) => {
                            let p = *p;
                            self.open_backups(p);
                        }
                        _ => self.modal = Modal::None,
                    }
                }
                _ => {}
            },
            Modal::Backups { platform, items, sel } => {
                let n = items.len();
                match k.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('b') => self.modal = Modal::None,
                    KeyCode::Up | KeyCode::Char('k') if n > 0 => *sel = (*sel + n - 1) % n,
                    KeyCode::Down | KeyCode::Char('j') if n > 0 => *sel = (*sel + 1) % n,
                    KeyCode::Enter if n > 0 => {
                        let action = Action::RestoreBackup(*platform, items[*sel].clone());
                        self.confirm(action);
                    }
                    KeyCode::Char('x') | KeyCode::Delete if n > 0 => {
                        self.modal = Modal::Confirm(Action::DeleteBackup(*platform, items[*sel].clone()));
                    }
                    _ => {}
                }
            }
            Modal::Input { purpose, id, buf } => match k.code {
                KeyCode::Esc => self.modal = Modal::None,
                KeyCode::Enter => {
                    let (purpose, id, text) = (*purpose, id.clone(), buf.trim().to_string());
                    match purpose {
                        InputPurpose::SaveName(p) => {
                            // Discord can fall back to the live username; Epic has no name to read.
                            if text.is_empty() && p != Platform::Discord {
                                return;
                            }
                            self.run_save(p, text);
                        }
                        InputPurpose::Rename(p) => {
                            let key = Config::label_key(p.key(), &id);
                            if text.is_empty() {
                                self.cfg.labels.remove(&key);
                            } else {
                                self.cfg.labels.insert(key, text);
                            }
                            self.save_cfg();
                            self.modal = Modal::None;
                        }
                    }
                }
                _ => {
                    shell::edit_key(buf, &k);
                }
            },
        }
    }

    /// Main-screen keys; `false` hands the key to the shell (`?`, `U`, `c`, `q`…).
    fn on_main_key(&mut self, k: KeyEvent) -> bool {
        let n = self.state().accounts.len();
        match (k.code, k.modifiers) {
            (KeyCode::Left, _) | (KeyCode::BackTab, _) => {
                self.tab = (self.tab + Platform::ALL.len() - 1) % Platform::ALL.len();
            }
            (KeyCode::Right, _) | (KeyCode::Tab, _) => self.tab = (self.tab + 1) % Platform::ALL.len(),
            (KeyCode::Up, _) | (KeyCode::Char('k'), _) => {
                if n > 0 {
                    self.sel[self.tab] = (self.sel[self.tab] + n - 1) % n;
                }
            }
            (KeyCode::Down, _) | (KeyCode::Char('j'), _) => {
                if n > 0 {
                    self.sel[self.tab] = (self.sel[self.tab] + 1) % n;
                }
            }
            (KeyCode::Enter, _) => self.switch_selected(),
            (KeyCode::Char(d @ '1'..='9'), _) => {
                let i = d as usize - '1' as usize;
                if i < n {
                    self.sel[self.tab] = i;
                    self.switch_selected();
                }
            }
            (KeyCode::Char('r'), _) => {
                self.rescan();
                self.set_status("rescanning…", false);
            }
            (KeyCode::Char('t'), _) => {
                self.cfg.relaunch_after_switch = !self.cfg.relaunch_after_switch;
                self.save_cfg();
                let s = if self.cfg.relaunch_after_switch { "on" } else { "off" };
                self.set_status(format!("relaunch client after switch: {s}"), false);
            }
            (KeyCode::Char('s'), _) => {
                let p = self.platform();
                if !self.state().installed {
                    self.set_status(format!("{} is not installed", p.label()), true);
                } else if !p.needs_save() {
                    self.set_status("Steam remembers logins by itself — accounts appear here automatically", false);
                } else {
                    self.modal = Modal::Input { purpose: InputPurpose::SaveName(p), id: String::new(), buf: String::new() };
                }
            }
            (KeyCode::Char('a'), _) => {
                let p = self.platform();
                if !self.state().installed {
                    self.set_status(format!("{} is not installed", p.label()), true);
                } else {
                    self.confirm(Action::AddNew(p));
                }
            }
            (KeyCode::Char('x'), _) | (KeyCode::Delete, _) => {
                if let Some(a) = self.selected().cloned() {
                    self.modal = Modal::Confirm(Action::Remove(self.platform(), a));
                }
            }
            (KeyCode::Char('g'), _) => {
                self.cfg.warn_game_running = !self.cfg.warn_game_running;
                self.save_cfg();
                let s = if self.cfg.warn_game_running { "on" } else { "off" };
                self.set_status(format!("warn when a game is running before a switch: {s}"), false);
            }
            (KeyCode::Char('m'), _) => {
                let plan = self.import_plan();
                if plan.is_empty() {
                    let msg = if Platform::ALL.iter().any(|p| crate::account_block::accswitch_platform_dir(p.key()).is_some()) {
                        "nothing to import — every AccSwitch account is already here"
                    } else {
                        "no AccSwitch store found under %APPDATA%\\AccSwitch"
                    };
                    self.set_status(msg, false);
                } else {
                    self.modal = Modal::Confirm(Action::Import(plan));
                }
            }
            (KeyCode::Char('b'), _) => {
                let p = self.platform();
                if !self.state().installed {
                    self.set_status(format!("{} is not installed", p.label()), true);
                } else if !p.needs_save() {
                    self.set_status("Steam keeps one loginusers.vdf_last next to loginusers.vdf — nothing to browse", false);
                } else {
                    self.open_backups(p);
                }
            }
            (KeyCode::Char('l'), _) => {
                if let Some(a) = self.selected().cloned() {
                    let buf = self.cfg.label(a.platform, &a.id).unwrap_or("").to_string();
                    self.modal = Modal::Input { purpose: InputPurpose::Rename(self.platform()), id: a.id, buf };
                }
            }
            _ => return false,
        }
        true
    }

    /// Open the safety-backup browser for `p` (lists synchronously — it is a
    /// handful of folders under %APPDATA%). Keeps the cursor if already open.
    pub fn open_backups(&mut self, p: Platform) {
        let items = p.list_backups();
        let sel = match &self.modal {
            Modal::Backups { platform, sel, .. } if *platform == p => (*sel).min(items.len().saturating_sub(1)),
            Modal::Confirm(Action::RestoreBackup(_, b) | Action::DeleteBackup(_, b)) => {
                items.iter().position(|i| i == b).unwrap_or(0)
            }
            _ => 0,
        };
        self.modal = Modal::Backups { platform: p, items, sel };
    }

    fn switch_selected(&mut self) {
        let Some(a) = self.selected().cloned() else { return };
        let p = self.platform();
        if a.current && !self.state().running {
            self.set_status(format!("{} is already the active {} account", self.display_name(&a), p.label()), false);
            return;
        }
        let action = Action::Switch(p, a);
        if self.state().running {
            self.confirm(action);
        } else {
            self.run_action(action);
        }
    }

    /// Open the confirm modal for an action that closes a client, first
    /// looking for games that client has running (when the guard is on).
    fn confirm(&mut self, action: Action) {
        self.games_running = match action.platform() {
            Some(p) if self.cfg.warn_game_running => p.running_games(),
            _ => Vec::new(),
        };
        if !self.games_running.is_empty() {
            logger::log(format!("games running under {}: {}", action.platform().map(|p| p.label()).unwrap_or(""), self.games_running.join(", ")));
        }
        self.modal = Modal::Confirm(action);
    }

    /// What `m` would import, per platform, in `Platform::ALL` order.
    fn import_plan(&self) -> Vec<(Platform, Vec<String>)> {
        Platform::ALL
            .iter()
            .filter(|p| p.needs_save())
            .map(|p| (*p, p.importable().into_iter().map(|(_, name)| name).collect::<Vec<_>>()))
            .filter(|(_, names)| !names.is_empty())
            .collect()
    }

    fn save_cfg(&mut self) {
        if let Err(e) = utility_core::config::save(&self.cfg) {
            self.set_status(e, true);
        }
    }
}

impl Product for App {
    fn shell(&self) -> &Shell {
        &self.shell
    }
    fn shell_mut(&mut self) -> &mut Shell {
        &mut self.shell
    }
    fn core_settings(&self) -> &CoreSettings {
        &self.cfg.core
    }
    fn core_settings_mut(&mut self) -> &mut CoreSettings {
        &mut self.cfg.core
    }
    fn save_config(&self) -> Result<(), String> {
        utility_core::config::save(&self.cfg)
    }
    fn hints(&self) -> &[Hint] {
        ui::HINTS
    }
    fn help(&self) -> Help {
        ui::help()
    }
    fn draw(&self, f: &mut Frame) {
        ui::draw(f, self)
    }
    fn loading(&self) -> bool {
        self.scanning
    }

    fn on_tick(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            self.on_event(ev);
        }
        if self.last_poll.elapsed() > Duration::from_secs(2) && !self.scanning {
            self.last_poll = Instant::now();
            self.poll_running();
        }
    }

    fn on_key(&mut self, k: KeyEvent) -> bool {
        if matches!(self.modal, Modal::None) {
            self.on_main_key(k)
        } else {
            self.on_modal_key(k);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    fn app() -> App {
        utility_core::register(&crate::APP);
        App::offline(Config::default())
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn frame_renders_header_and_hints() {
        let mut app = app();
        let frame = shell::snapshot(&mut app, 110, 30, Duration::from_secs(5)).unwrap();
        assert!(frame.contains("Account Utility"));
        assert!(frame.contains("Platforms"));
        assert!(frame.contains("b backups"));
    }

    #[test]
    fn help_overlay_shows_long_labels() {
        let mut app = app();
        shell::handle_key(&mut app, key('?'));
        let frame = shell::snapshot(&mut app, 110, 36, Duration::ZERO).unwrap();
        assert!(frame.contains("closed first if it is running"));
        assert!(frame.contains("rename (display label only)"));
    }

    #[test]
    fn g_toggles_the_game_guard_and_reports() {
        let mut app = app();
        assert!(app.cfg.warn_game_running);
        shell::handle_key(&mut app, key('g'));
        assert!(!app.cfg.warn_game_running);
        assert!(app.shell.status_ref().is_some_and(|(m, _)| m.contains("off")));
    }

    #[test]
    fn own_modals_swallow_shell_globals() {
        let mut app = app();
        app.modal = Modal::Input { purpose: InputPurpose::Rename(Platform::Steam), id: "1".into(), buf: String::new() };
        shell::handle_key(&mut app, key('q'));
        assert!(!app.shell.quit, "q inside a text input must type, not quit");
        assert!(matches!(&app.modal, Modal::Input { buf, .. } if buf == "q"));
        shell::handle_key(&mut app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        shell::handle_key(&mut app, key('?'));
        assert!(app.shell.modal_open());
    }
}
