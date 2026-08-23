# Next round — AccountUtility toward MVP (then winget)

Guillaume verified a live Steam switch works. Epic/Discord switching not yet exercised by him — say so in the changelog.

1. **Import from accswitch**: read `%APPDATA%\AccSwitch\platforms\<key>\ids.json` and the
   snapshot folders; offer to import (copy, never move). Key `m`, plus a first-run prompt when
   our store is empty and AccSwitch's exists.
2. **Game-running guard** (accswitch's `warn_if_game_running`): before a switch, warn when a
   game from that platform is running (children of steam.exe / EpicGamesLauncher.exe). Confirm
   modal; toggle persisted in config like `t`.
3. **Last-used timestamp** for Epic/Discord snapshots (meta sidecar), shown like Steam's.
4. When utility-core tags **v0.2.0** (shared `shell` module), bump and delete the local copies
   of the update modal / event loop.
5. clippy -D warnings + tests green, CHANGELOG `## v0.2.0`, commit to main. Tagging is
   coordinated by the DiskUtility session; winget submission once Guillaume calls MVP
   (needs his PAT as the `WINGET_TOKEN` repo secret).
