use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;
use utility_core::{logger, update};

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
    LatestRelease(Option<String>),
    Progress(String),
    Finished(Result<String, String>),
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
    Help,
    Update { steps: Vec<String>, done: Option<Result<String, String>> },
    Confirm(Action),
    Input { purpose: InputPurpose, id: String, buf: String },
    /// An operation runs in the background; the title says which.
    Busy(String),
    /// Browser for the safety backups of one platform.
    Backups { platform: Platform, items: Vec<Backup>, sel: usize },
}

pub struct App {
    pub cfg: Config,
    pub elevated: bool,
    pub modal: Modal,
    pub update: Option<String>,
    pub status: Option<(String, bool, Instant)>,
    pub tick: usize,
    pub restart_requested: bool,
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
    quit: bool,
    first_scan: bool,
    last_poll: Instant,
    tx: Sender<AppEvent>,
    rx: Receiver<AppEvent>,
}

impl App {
    pub fn new(cfg: Config) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut app = App {
            cfg,
            elevated: utility_core::is_elevated(),
            modal: Modal::None,
            update: None,
            status: None,
            tick: 0,
            restart_requested: false,
            platforms: vec![PlatformState::default(); Platform::ALL.len()],
            tab: 0,
            sel: [0; 3],
            scanning: false,
            reopen_backups: None,
            games_running: Vec::new(),
            quit: false,
            first_scan: true,
            last_poll: Instant::now(),
            tx,
            rx,
        };
        if !utility_core::cli::update_check_opted_out(&crate::APP) {
            let tx = app.tx.clone();
            std::thread::spawn(move || {
                let tag = update::check_latest().ok().flatten().map(|(t, _)| t);
                let _ = tx.send(AppEvent::LatestRelease(tag));
            });
        }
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

    /// Render one frame to an in-memory backend after the first scan has
    /// landed (or `timeout` elapsed) — `--snapshot`, for eyeballing the layout
    /// from a script.
    pub fn snapshot(&mut self, width: u16, height: u16, timeout: Duration) -> anyhow::Result<String> {
        let deadline = Instant::now() + timeout;
        while self.scanning && Instant::now() < deadline {
            if let Ok(ev) = self.rx.recv_timeout(Duration::from_millis(50)) {
                self.on_event(ev);
            }
        }
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend)?;
        terminal.draw(|f| ui::draw(f, self))?;
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..height {
            let line: String = (0..width).map(|x| buf[(x, y)].symbol()).collect();
            out.push_str(line.trim_end());
            out.push('\n');
        }
        Ok(out)
    }

    pub fn run(&mut self, terminal: &mut DefaultTerminal) -> anyhow::Result<()> {
        while !self.quit {
            terminal.draw(|f| ui::draw(f, self))?;
            if event::poll(Duration::from_millis(100))? {
                if let Event::Key(k) = event::read()? {
                    if k.kind == KeyEventKind::Press {
                        self.on_key(k);
                    }
                }
            }
            while let Ok(ev) = self.rx.try_recv() {
                self.on_event(ev);
            }
            self.tick = self.tick.wrapping_add(1);
            if self.status.as_ref().is_some_and(|(_, _, t)| t.elapsed() > Duration::from_secs(5)) {
                self.status = None;
            }
            if self.last_poll.elapsed() > Duration::from_secs(2) && !self.scanning {
                self.last_poll = Instant::now();
                self.poll_running();
            }
        }
        Ok(())
    }

    pub fn set_status(&mut self, msg: impl Into<String>, is_err: bool) {
        let msg = msg.into();
        logger::log(format!("status: {msg}"));
        self.status = Some((msg, is_err, Instant::now()));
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
            AppEvent::LatestRelease(tag) => self.update = tag,
            AppEvent::Progress(s) => {
                if let Modal::Update { steps, .. } = &mut self.modal {
                    steps.push(s);
                }
            }
            AppEvent::Finished(r) => {
                if let Modal::Update { done, .. } = &mut self.modal {
                    *done = Some(r);
                }
            }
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

    fn on_key(&mut self, k: KeyEvent) {
        match &mut self.modal {
            Modal::Busy(_) => {}
            Modal::Help => self.modal = Modal::None,
            Modal::Update { done, .. } => match (k.code, done.as_ref()) {
                (KeyCode::Char('a'), Some(Ok(_))) => {
                    self.cfg.core.auto_update = !self.cfg.core.auto_update;
                    self.save_cfg();
                }
                (KeyCode::Enter, Some(Ok(msg))) if update::updated(msg) => {
                    self.restart_requested = true;
                    self.quit = true;
                }
                (KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q'), Some(_)) => self.modal = Modal::None,
                _ => {}
            },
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
                KeyCode::Backspace => {
                    buf.pop();
                }
                KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => buf.push(c),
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
                _ => {}
            },
            Modal::None => self.on_main_key(k),
        }
    }

    fn on_main_key(&mut self, k: KeyEvent) {
        let n = self.state().accounts.len();
        match (k.code, k.modifiers) {
            (KeyCode::Char('q'), _) | (KeyCode::Esc, _) => self.quit = true,
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => self.quit = true,
            (KeyCode::Char('?'), _) => self.modal = Modal::Help,
            (KeyCode::Char('U'), _) => self.start_update(),
            (KeyCode::Char('c'), _) => match logger::copy_to_clipboard() {
                Ok(n) => self.set_status(format!("copied {n} log lines to the clipboard"), false),
                Err(e) => self.set_status(e, true),
            },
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
            _ => {}
        }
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

    fn start_update(&mut self) {
        self.modal = Modal::Update { steps: Vec::new(), done: None };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = update::self_update_with(&|s| {
                let _ = tx.send(AppEvent::Progress(s.to_string()));
            });
            let _ = tx.send(AppEvent::Finished(r));
        });
    }
}
