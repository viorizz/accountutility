#[cfg(not(windows))]
compile_error!("accountutility targets Windows");

mod account_block;
mod app;
mod engine;
mod leveldb_reader;
mod platforms;
mod store;
mod ui;
mod vdf;

use utility_core::{cli, AppInfo};

pub static APP: AppInfo = AppInfo {
    name: "accountutility",
    display_name: "Account Utility",
    repo: "viorizz/accountutility",
    tagline: "switch Steam · Epic · Discord accounts",
    version: env!("CARGO_PKG_VERSION"),
    build_epoch: env!("BUILD_EPOCH"),
};

fn main() -> anyhow::Result<()> {
    if let Some(code) = cli::handle_common_args(&APP) {
        std::process::exit(code);
    }
    utility_core::init(&APP);

    // `accountutility --list` — non-interactive read-only listing for scripting / tests.
    if std::env::args().any(|a| a == "--list" || a == "-l") {
        return list();
    }

    // `accountutility --import` — copy AccSwitch's accounts into our store, non-interactively.
    if std::env::args().any(|a| a == "--import") {
        return import();
    }

    let cfg: store::Config = utility_core::config::load();

    // `accountutility --snapshot` — print one rendered frame and exit (layout checks).
    // `--snapshot=backups` opens the backup browser for the first installed
    // Epic/Discord platform first.
    if let Some(arg) = std::env::args().find(|a| a.starts_with("--snapshot")) {
        let mut app = app::App::new(cfg);
        if arg == "--snapshot=backups" {
            if let Some(p) = platforms::Platform::ALL.into_iter().find(|p| p.needs_save() && p.installed()) {
                app.open_backups(p);
            }
        }
        print!("{}", app.snapshot(110, 32, std::time::Duration::from_secs(5))?);
        return Ok(());
    }
    cli::auto_update_on_launch(&APP, cfg.core.auto_update);

    let mut terminal = ratatui::init();
    let _ = utility_core::ui::set_terminal_title(&APP);
    let mut app = app::App::new(cfg);
    let result = app.run(&mut terminal);
    ratatui::restore();
    if app.restart_requested {
        println!("{}: restarting into the new version…", APP.name);
        std::process::exit(utility_core::update::relaunch().map_err(|e| anyhow::anyhow!(e))?);
    }
    result
}

fn list() -> anyhow::Result<()> {
    for p in platforms::Platform::ALL {
        if !p.installed() {
            println!("{:<11} not installed", p.label());
            continue;
        }
        let running = if p.is_running() {
            let games = p.running_games();
            if games.is_empty() { "running".to_string() } else { format!("running, game: {}", games.join(", ")) }
        } else {
            "closed".to_string()
        };
        match p.list() {
            Ok(accounts) => {
                println!("{:<11} {running}, {} account(s)", p.label(), accounts.len());
                for a in accounts {
                    let cur = if a.current { "*" } else { " " };
                    println!("  {cur} {:<24} {:<18} {:<20} {}", a.name, a.account_name, a.id, a.last_used);
                }
            }
            Err(e) => println!("{:<11} {running}, error: {e}", p.label()),
        }
    }
    Ok(())
}

fn import() -> anyhow::Result<()> {
    let mut total = 0;
    for p in platforms::Platform::ALL.into_iter().filter(|p| p.needs_save()) {
        let names = p.import_from_accswitch()?;
        for n in &names {
            println!("{:<11} imported {n}", p.label());
        }
        total += names.len();
    }
    println!("{total} account(s) imported from AccSwitch (copied; its store is untouched)");
    Ok(())
}
