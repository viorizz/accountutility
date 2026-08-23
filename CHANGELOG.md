# Changelog

Every release needs a `## vX.Y.Z` section here — the release workflow
extracts it as the GitHub release notes and fails without one.

## v0.2.0

Toward MVP: bring over AccSwitch's accounts, don't kill a running game by accident, and show when a snapshot was last used.

- **Import from AccSwitch** (`m`, and `accountutility --import`): accounts in `%APPDATA%\AccSwitch\platforms\<key>` that Account Utility does not know yet are copied (never moved; AccSwitch's store stays as is) into our store, `ids.json` merged by account id. On the first launch with an empty Epic/Discord store and an AccSwitch store present, the import is offered once.
- **Game-running guard**: before a switch, sign-out or backup restore closes Steam or the Epic launcher, the confirm modal lists any game that client has running (direct child processes, launcher helpers filtered out) and warns that closing the client kills it. `g` toggles the guard (persisted as `warn_game_running`). `--list` shows running games too.
- **Last used** for Epic / Discord snapshots: a `meta.json` sidecar is written on every save and switch and shown like Steam's timestamps; snapshots without one (imports) show the newest file's time instead.
- Snapshot folder names drop trailing dots/spaces explicitly (Windows does it silently), so an account called `Name.` resolves to the folder that really exists.
- Now on **utility-core v0.2.1**'s `shell`: the event loop, Shift+U update dialog, `?` help, `c` copy-log and `--snapshot` renderer are the shared ones — ~200 lines of local copies gone, behaviour unchanged. GitHub Actions pinned by commit SHA; `packaging/release.ps1` cuts a release after checking CHANGELOG/Cargo.toml/tree.
- Footer hints trimmed to fit 110 columns (`l` rename and `t` relaunch stay in `?`).
- Tested on the author's machine: Steam live switch verified; **Epic and Discord switching has not been exercised live yet** — only the import, listing and snapshot paths.

## v0.1.0

First release — the TUI port of [accswitch](https://github.com/viorizz/accswitch) on [utility-core](https://github.com/viorizz/utility-core).

- **Steam**: lists every remembered login from `loginusers.vdf` (most recent first, active one marked), switches by rewriting the `AutoLogin`/`MostRecent`/`RememberPassword` markers and `HKCU\Software\Valve\Steam\AutoLoginUser`, forgets a login, signs out for adding a new account. `loginusers.vdf` is backed up to `loginusers.vdf_last` before every write.
- **Epic Games** and **Discord**: save the live session under a name (`s`), switch by restoring a snapshot, sign out to add another account (`a`), forget a snapshot (`x`). Discord's account id and username are read from a temp copy of its leveldb.
- **Safety**: the client is closed before its files are touched and a confirmation is asked when it is running; before any wipe the live session is copied to `%APPDATA%\accountutility\backup\<platform>\<timestamp>` (last 3 kept) so an unsaved session is never lost.
- **Backup browser** (`b`): lists those safety backups (time + size, newest first), `Enter` puts one back as the live session (what is live at that moment is backed up first, so a restore is itself undoable), `x` deletes one. Restores only ever read from `%APPDATA%ccountutilityackup\<platform>`.
- Quick switch with `1`–`9`, display-name overrides (`l`), `t` toggles relaunching the client after a switch, live running/closed indicator per platform.
- `--list` non-interactive listing, `--snapshot` renders one frame for layout checks.
- From utility-core: Shift+U SHA-256-verified self-update with optional auto-update, `c` copy log, `%APPDATA%\accountutility\config.json`.
