use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use utility_core::text::fit;
use utility_core::ui::{draw_footer, draw_header, modal_block, spinner, HeaderStatus, Hint, Theme};

use crate::app::{Action, App, InputPurpose, Modal, PlatformState};
use crate::platforms::Platform;
use crate::APP;

pub const THEME: Theme = Theme::ACCOUNT;

const HINTS: &[Hint] = &[
    ("←→", "platform"),
    ("↑↓", "select"),
    ("⏎/1-9", "switch"),
    ("s", "save"),
    ("a", "add"),
    ("x", "forget"),
    ("b", "backups"),
    ("m", "import"),
    ("?", "help"),
    ("q", "quit"),
];

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    let rows = Layout::vertical([Constraint::Length(3), Constraint::Min(6), Constraint::Length(1)]).split(area);

    let status = HeaderStatus {
        update_available: app.update.clone(),
        show_elevation: false,
        elevated: app.elevated,
        ..Default::default()
    };
    draw_header(f, rows[0], &THEME, &APP, &status);

    let cols = Layout::horizontal([Constraint::Length(32), Constraint::Min(30)]).split(rows[1]);
    draw_platforms(f, cols[0], app);
    draw_accounts(f, cols[1], app);

    draw_footer(f, rows[2], &THEME, app.status.as_ref().map(|(m, e, _)| (m.as_str(), *e)), HINTS);

    match &app.modal {
        Modal::None => {}
        Modal::Help => draw_help(f, area),
        Modal::Update { steps, done } => draw_update(f, area, app, steps, done.as_ref()),
        Modal::Confirm(action) => draw_confirm(f, area, app, action),
        Modal::Input { purpose, buf, .. } => draw_input(f, area, *purpose, buf),
        Modal::Busy(title) => draw_busy(f, area, app, title),
        Modal::Backups { platform, items, sel } => draw_backups(f, area, *platform, items, *sel),
    }
}

fn draw_platforms(f: &mut Frame, area: Rect, app: &App) {
    let title = if app.scanning {
        Line::from(vec![
            Span::styled(" Platforms ", Style::new().fg(THEME.text).bold()),
            Span::styled(format!("{} ", spinner(app.tick)), Style::new().fg(THEME.accent)),
        ])
    } else {
        Line::from(Span::styled(" Platforms ", Style::new().fg(THEME.text).bold()))
    };
    let block = THEME.bordered(title);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let items: Vec<ListItem> = Platform::ALL
        .iter()
        .zip(&app.platforms)
        .enumerate()
        .map(|(i, (p, s))| {
            let selected = i == app.tab;
            let (dot, dot_style) = if !s.installed {
                ("○", Style::new().fg(THEME.dim))
            } else if s.running {
                ("●", Style::new().fg(THEME.ok))
            } else {
                ("●", Style::new().fg(THEME.dim))
            };
            let name_style = if !s.installed {
                Style::new().fg(THEME.dim)
            } else if selected {
                Style::new().fg(THEME.text).bold()
            } else {
                Style::new().fg(THEME.text)
            };
            let count = if s.installed { format!("{:>2}", s.accounts.len()) } else { "  ".into() };
            let mut line = Line::from(vec![
                Span::styled(if selected { " ▸ " } else { "   " }, Style::new().fg(THEME.accent)),
                Span::styled(dot, dot_style),
                Span::raw(" "),
                Span::styled(format!("{:<12}", p.label()), name_style),
                Span::styled(count, Style::new().fg(THEME.dim)),
            ]);
            if selected {
                line = line.style(Style::new().bg(THEME.sel_bg));
            }
            ListItem::new(line)
        })
        .collect();
    let mut state = ListState::default().with_selected(Some(app.tab));
    f.render_stateful_widget(List::new(items), inner, &mut state);

    // Legend + settings at the bottom of the column.
    if inner.height > 6 {
        let legend = Rect { y: inner.y + inner.height - 3, height: 3, ..inner };
        let relaunch = if app.cfg.relaunch_after_switch { "on" } else { "off" };
        let lines = vec![
            Line::from(vec![
                Span::styled(" ● ", Style::new().fg(THEME.ok)),
                THEME.dim("running  "),
                Span::styled("○ ", Style::new().fg(THEME.dim)),
                THEME.dim("missing"),
            ]),
            Line::from(vec![
                THEME.dim(" relaunch: "),
                THEME.key(relaunch),
                THEME.dim("  game guard: "),
                THEME.key(if app.cfg.warn_game_running { "on" } else { "off" }),
            ]),
            Line::from(THEME.dim(" no credentials are stored")),
        ];
        f.render_widget(Paragraph::new(lines), legend);
    }
}

fn draw_accounts(f: &mut Frame, area: Rect, app: &App) {
    let p = app.platform();
    let s: &PlatformState = app.state();
    let mut title = vec![Span::styled(format!(" {} accounts ", p.label()), Style::new().fg(THEME.text).bold())];
    if s.installed {
        if s.running {
            title.push(Span::styled("running ", Style::new().fg(THEME.ok)));
        } else {
            title.push(Span::styled("closed ", Style::new().fg(THEME.dim)));
        }
    }
    let block = THEME.bordered(Line::from(title));
    let inner = block.inner(area);
    f.render_widget(block, area);

    if !s.installed {
        let msg = format!("  {} is not installed on this machine.", p.label());
        f.render_widget(Paragraph::new(Line::from(THEME.dim(msg))), inner);
        return;
    }
    if let Some(e) = &s.error {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(format!("  {e}"), Style::new().fg(THEME.err)))).wrap(Wrap { trim: false }),
            inner,
        );
        return;
    }
    if s.accounts.is_empty() {
        let lines = if p.needs_save() {
            vec![
                Line::from(THEME.dim("  No saved sessions yet.")),
                Line::from(""),
                Line::from(vec![
                    THEME.dim("  Log into "),
                    THEME.dim(p.client()),
                    THEME.dim(", come back here and press "),
                    THEME.key("s"),
                    THEME.dim(" to save the session under a name."),
                ]),
                Line::from(vec![
                    THEME.dim("  Then "),
                    THEME.key("a"),
                    THEME.dim(" signs out so you can log into the next account and save it too."),
                ]),
            ]
        } else {
            vec![
                Line::from(THEME.dim("  No remembered Steam logins found.")),
                Line::from(""),
                Line::from(THEME.dim("  Log into Steam with \"Remember me\" ticked; accounts appear here automatically.")),
            ]
        };
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        return;
    }

    let w = inner.width as usize;
    let name_w = (w.saturating_sub(46)).clamp(12, 24);
    let items: Vec<ListItem> = s
        .accounts
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let selected = i == app.sel[app.tab];
            let name = app.display_name(a);
            let key = if i < 9 { format!(" {} ", i + 1) } else { "   ".into() };
            let mut spans = vec![
                Span::styled(key, Style::new().fg(THEME.accent_soft).bold()),
                Span::styled(
                    if a.current { "● " } else { "  " },
                    Style::new().fg(THEME.ok),
                ),
                Span::styled(
                    format!("{:<name_w$}", fit(&name, name_w)),
                    if selected { Style::new().fg(THEME.text).bold() } else { Style::new().fg(THEME.text) },
                ),
            ];
            if !a.account_name.is_empty() && a.account_name != a.name {
                spans.push(Span::styled(format!(" {:<14}", fit(&a.account_name, 14)), Style::new().fg(THEME.dim)));
            }
            if !a.last_used.is_empty() {
                spans.push(Span::styled(format!("  {}", a.last_used), Style::new().fg(THEME.dim)));
            }
            if a.current {
                spans.push(Span::styled("  current", Style::new().fg(THEME.ok)));
            }
            let mut line = Line::from(spans);
            if selected {
                line = line.style(Style::new().bg(THEME.sel_bg));
            }
            ListItem::new(line)
        })
        .collect();
    let list_area = Rect { height: inner.height.saturating_sub(2), ..inner };
    let mut state = ListState::default().with_selected(Some(app.sel[app.tab]));
    f.render_stateful_widget(List::new(items), list_area, &mut state);

    if inner.height > 3 {
        let detail = Rect { y: inner.y + inner.height - 1, height: 1, ..inner };
        if let Some(a) = app.selected() {
            let line = Line::from(vec![THEME.dim(" id "), Span::styled(a.id.clone(), Style::new().fg(THEME.text))]);
            f.render_widget(Paragraph::new(line), detail);
        }
    }
}

// ---------- modals ----------

fn draw_help(f: &mut Frame, area: Rect) {
    let inner = modal_block(f, area, 72, 25, "Help", THEME.accent);
    let row = |k: &str, t: &str| Line::from(vec![THEME.key(format!("{k:>8}")), THEME.dim(format!("  {t}"))]);
    let lines = vec![
        row("←→ Tab", "choose platform (Steam · Epic Games · Discord)"),
        row("↑↓", "select an account"),
        row("⏎ / 1-9", "switch to it — the client is closed first if it is running"),
        row("s", "save the live Epic / Discord session under a name"),
        row("a", "sign out so you can log into another account (then s to save it)"),
        row("l", "rename (display label only)"),
        row("x / Del", "forget the account here — never touches the platform's servers"),
        row("t", "toggle relaunching the client after a switch"),
        row("b", "browse the safety backups of the live session; ⏎ restores one, x deletes it"),
        row("m", "import accounts from AccSwitch's store (copied, never moved)"),
        row("g", "toggle the warning when a game is running before a switch"),
        row("r", "rescan"),
        row("Shift+U", "check for / install an update"),
        row("c", "copy the session log to the clipboard"),
        Line::from(""),
        Line::from(THEME.dim("  How it works: the clients' own session files and registry values are")),
        Line::from(THEME.dim("  copied verbatim, never read. Before any wipe, the live session is backed")),
        Line::from(THEME.dim("  up to %APPDATA%\\accountutility\\backup (last 3 kept); Steam's")),
        Line::from(THEME.dim("  loginusers.vdf is copied to loginusers.vdf_last.")),
    ];
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_confirm(f: &mut Frame, area: Rect, app: &App, action: &Action) {
    let (title, color, lines) = match action {
        Action::Switch(p, a) => {
            let name = app.display_name(a);
            (
                format!("Switch {} account", p.label()),
                THEME.accent,
                vec![
                    Line::from(vec![THEME.dim("Switch to "), Span::styled(name, Style::new().fg(THEME.text).bold()), THEME.dim("?")]),
                    Line::from(""),
                    Line::from(Span::styled(
                        format!("{} is running and will be closed first.", p.client()),
                        Style::new().fg(THEME.warn),
                    )),
                    Line::from(THEME.dim("Anything unsaved in it (downloads, chats) is interrupted.")),
                ],
            )
        }
        Action::Remove(p, a) => {
            let name = app.display_name(a);
            let detail = if p.needs_save() {
                "Its saved session snapshot is deleted. The account itself is untouched."
            } else {
                "Steam forgets this remembered login; you will need the password next time."
            };
            (
                format!("Forget {} account", p.label()),
                THEME.err,
                vec![
                    Line::from(vec![THEME.dim("Forget "), Span::styled(name, Style::new().fg(THEME.text).bold()), THEME.dim("?")]),
                    Line::from(""),
                    Line::from(THEME.dim(detail)),
                ],
            )
        }
        Action::RestoreBackup(p, b) => {
            let mut v = vec![
                Line::from(vec![
                    THEME.dim("Restore the "),
                    Span::styled(b.when.clone(), Style::new().fg(THEME.text).bold()),
                    THEME.dim(" backup as the live session?"),
                ]),
                Line::from(""),
            ];
            if app.state().running {
                v.push(Line::from(Span::styled(format!("{} will be closed.", p.client()), Style::new().fg(THEME.warn))));
            }
            v.push(Line::from(THEME.dim("What is live right now is backed up first, so this can be undone.")));
            v.push(Line::from(THEME.dim("The backup folder itself is kept.")));
            (format!("Restore {} backup", p.label()), THEME.accent, v)
        }
        Action::DeleteBackup(p, b) => (
            format!("Delete {} backup", p.label()),
            THEME.err,
            vec![
                Line::from(vec![
                    THEME.dim("Delete the "),
                    Span::styled(b.when.clone(), Style::new().fg(THEME.text).bold()),
                    THEME.dim(" backup?"),
                ]),
                Line::from(""),
                Line::from(THEME.dim("Only the backup folder is removed; the live session and saved accounts stay.")),
            ],
        ),
        Action::Import(plan) => {
            let mut v = vec![
                Line::from(THEME.dim("Copy these accounts from AccSwitch into Account Utility?")),
                Line::from(""),
            ];
            for (p, names) in plan {
                v.push(Line::from(vec![
                    Span::styled(format!("{:<12}", p.label()), Style::new().fg(THEME.text).bold()),
                    Span::styled(names.join(", "), Style::new().fg(THEME.text)),
                ]));
            }
            v.push(Line::from(""));
            v.push(Line::from(THEME.dim("AccSwitch's own store is left untouched; m re-imports later.")));
            ("Import from AccSwitch".to_string(), THEME.accent, v)
        }
        Action::AddNew(p) => {
            let mut v = vec![
                Line::from(vec![THEME.dim("Sign out of "), Span::styled(p.client(), Style::new().fg(THEME.text).bold()), THEME.dim("?")]),
                Line::from(""),
            ];
            if app.state().running {
                v.push(Line::from(Span::styled(format!("{} will be closed.", p.client()), Style::new().fg(THEME.warn))));
            }
            if p.needs_save() {
                v.push(Line::from(THEME.dim("The live session is backed up, then wiped so the login screen appears.")));
                v.push(Line::from(vec![
                    THEME.dim("Log into the new account, come back and press "),
                    THEME.key("s"),
                    THEME.dim(" to save it."),
                ]));
            } else {
                v.push(Line::from(THEME.dim("Steam shows its login screen; saved accounts stay remembered.")));
            }
            (format!("Add {} account", p.label()), THEME.warn, v)
        }
    };
    let mut lines = lines;
    if !app.games_running.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("A game is running: {}", app.games_running.join(", ")),
            Style::new().fg(THEME.err).bold(),
        )));
        lines.push(Line::from(THEME.dim("Closing the client will kill it — unsaved progress is lost.")));
    }
    let height = (lines.len() as u16 + 5).max(11);
    let inner = modal_block(f, area, 66, height, &title, color);
    lines.push(Line::from(""));
    lines.push(Line::from(vec![THEME.key("Enter"), THEME.dim(" confirm   "), THEME.key("Esc"), THEME.dim(" cancel")]));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_input(f: &mut Frame, area: Rect, purpose: InputPurpose, buf: &str) {
    let (title, prompt, hint) = match purpose {
        InputPurpose::SaveName(Platform::Discord) => (
            "Save Discord session",
            "Name for this account",
            "Leave empty to use the Discord username. Discord is closed while copying.",
        ),
        InputPurpose::SaveName(p) => (
            if p == Platform::Epic { "Save Epic Games session" } else { "Save session" },
            "Name for this account",
            "The launcher is closed while its session files are copied.",
        ),
        InputPurpose::Rename(_) => ("Rename", "Display label", "Empty restores the platform's own name."),
    };
    let inner = modal_block(f, area, 60, 8, title, THEME.accent);
    let lines = vec![
        Line::from(THEME.dim(prompt)),
        Line::from(vec![
            Span::styled("› ", Style::new().fg(THEME.accent)),
            Span::styled(buf.to_string(), Style::new().fg(THEME.text)),
            Span::styled("▏", Style::new().fg(THEME.accent_soft)),
        ]),
        Line::from(""),
        Line::from(THEME.dim(hint)),
        Line::from(vec![THEME.key("Enter"), THEME.dim(" save   "), THEME.key("Esc"), THEME.dim(" cancel")]),
    ];
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_backups(f: &mut Frame, area: Rect, p: Platform, items: &[crate::account_block::Backup], sel: usize) {
    let inner = modal_block(f, area, 64, 12, &format!("{} session backups", p.label()), THEME.accent);
    if items.is_empty() {
        let lines = vec![
            Line::from(THEME.dim("No safety backups yet.")),
            Line::from(""),
            Line::from(THEME.dim("One is taken automatically before every switch or sign-out")),
            Line::from(THEME.dim(format!("wipes the live {} session (last 3 kept).", p.client()))),
            Line::from(""),
            Line::from(vec![THEME.key("Esc"), THEME.dim(" close")]),
        ];
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        return;
    }
    let rows = Layout::vertical([Constraint::Min(3), Constraint::Length(3)]).split(inner);
    let list: Vec<ListItem> = items
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let selected = i == sel;
            let age = if i == 0 { "  newest" } else { "" };
            let mut line = Line::from(vec![
                Span::styled(if selected { " ▸ " } else { "   " }, Style::new().fg(THEME.accent)),
                Span::styled(
                    b.when.clone(),
                    if selected { Style::new().fg(THEME.text).bold() } else { Style::new().fg(THEME.text) },
                ),
                Span::styled(format!("  {:>9}", human_size(b.size)), Style::new().fg(THEME.dim)),
                Span::styled(age, Style::new().fg(THEME.ok)),
            ]);
            if selected {
                line = line.style(Style::new().bg(THEME.sel_bg));
            }
            ListItem::new(line)
        })
        .collect();
    let mut state = ListState::default().with_selected(Some(sel));
    f.render_stateful_widget(List::new(list), rows[0], &mut state);

    let path = items.get(sel).map(|b| b.path.display().to_string()).unwrap_or_default();
    let foot = vec![
        Line::from(THEME.dim(fit_left(&path, rows[1].width as usize))),
        Line::from(""),
        Line::from(vec![
            THEME.key("↑↓"),
            THEME.dim(" select   "),
            THEME.key("Enter"),
            THEME.dim(" restore   "),
            THEME.key("x"),
            THEME.dim(" delete   "),
            THEME.key("Esc"),
            THEME.dim(" close"),
        ]),
    ];
    f.render_widget(Paragraph::new(foot), rows[1]);
}

/// Like `fit` but keeps the *end* of the string (the part of a path that matters).
fn fit_left(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n <= width {
        return s.to_string();
    }
    let keep = width.saturating_sub(1);
    format!("…{}", s.chars().skip(n - keep).collect::<String>())
}

fn human_size(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

fn draw_busy(f: &mut Frame, area: Rect, app: &App, title: &str) {
    let inner = modal_block(f, area, 60, 5, "Working", THEME.accent);
    let line = Line::from(vec![
        Span::styled(format!("{} ", spinner(app.tick)), Style::new().fg(THEME.accent)),
        Span::styled(title.to_string(), Style::new().fg(THEME.text)),
    ]);
    f.render_widget(Paragraph::new(line).wrap(Wrap { trim: false }), inner);
}

fn draw_update(f: &mut Frame, area: Rect, app: &App, steps: &[String], done: Option<&Result<String, String>>) {
    let inner = modal_block(f, area, 70, 14, "Update", THEME.accent);
    let mut lines: Vec<Line> = steps.iter().map(|s| Line::from(THEME.dim(format!("  {s}")))).collect();
    match done {
        None => lines.push(Line::from(vec![
            Span::styled(format!("  {} ", spinner(app.tick)), Style::new().fg(THEME.accent)),
            THEME.dim("working…"),
        ])),
        Some(Ok(msg)) => {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(format!("  {msg}"), Style::new().fg(THEME.ok))));
            lines.push(Line::from(""));
            let auto = if app.cfg.core.auto_update { "on" } else { "off" };
            lines.push(Line::from(vec![THEME.key("  a"), THEME.dim(format!(" auto-update at launch: {auto}"))]));
            if utility_core::update::updated(msg) {
                lines.push(Line::from(vec![THEME.key("  Enter"), THEME.dim(" restart now")]));
            }
            lines.push(Line::from(vec![THEME.key("  Esc"), THEME.dim(" close")]));
        }
        Some(Err(e)) => {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(format!("  {e}"), Style::new().fg(THEME.err))));
            lines.push(Line::from(vec![THEME.key("  Esc"), THEME.dim(" close")]));
        }
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}
