# Changelog

Every release needs a `## vX.Y.Z` section here — the release workflow
extracts it as the GitHub release notes and fails without one.

## v0.1.0

First release — the TUI port of [accswitch](https://github.com/viorizz/accswitch) on [utility-core](https://github.com/viorizz/utility-core).

- **Steam**: lists every remembered login from `loginusers.vdf` (most recent first, active one marked), switches by rewriting the `AutoLogin`/`MostRecent`/`RememberPassword` markers and `HKCU\Software\Valve\Steam\AutoLoginUser`, forgets a login, signs out for adding a new account. `loginusers.vdf` is backed up to `loginusers.vdf_last` before every write.
- **Epic Games** and **Discord**: save the live session under a name (`s`), switch by restoring a snapshot, sign out to add another account (`a`), forget a snapshot (`x`). Discord's account id and username are read from a temp copy of its leveldb.
- **Safety**: the client is closed before its files are touched and a confirmation is asked when it is running; before any wipe the live session is copied to `%APPDATA%\accountutility\backup\<platform>\<timestamp>` (last 3 kept) so an unsaved session is never lost.
- **Backup browser** (`b`): lists those safety backups (time + size, newest first), `Enter` puts one back as the live session (what is live at that moment is backed up first, so a restore is itself undoable), `x` deletes one. Restores only ever read from `%APPDATA%ccountutilityackup\<platform>`.
- Quick switch with `1`–`9`, display-name overrides (`l`), `t` toggles relaunching the client after a switch, live running/closed indicator per platform.
- `--list` non-interactive listing, `--snapshot` renders one frame for layout checks.
- From utility-core: Shift+U SHA-256-verified self-update with optional auto-update, `c` copy log, `%APPDATA%\accountutility\config.json`.
