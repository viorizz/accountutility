# Next round — AccountUtility toward MVP (then winget)

Done in v0.2.0 (commit on main, not tagged): import from AccSwitch (`m`, `--import`, first-run
prompt), game-running guard (`g`), last-used for Epic/Discord snapshots. Steam live switch
verified by Guillaume; **Epic/Discord switching still not exercised live** — the two Epic
accounts imported from AccSwitch (ViorisE, Rizzzyyy.) are the natural test: switch between them.

1. When utility-core tags **v0.2.0** (shared `shell` module), bump and delete the local copies
   of the update modal / event loop. (v0.1.1 is the latest tag as of 2026-08-23.)
2. Guillaume: one live Epic switch (and a Discord save + switch). Fix whatever that shakes out.
3. Tagging v0.2.0 is coordinated by the DiskUtility session; winget submission once Guillaume
   calls MVP (needs his PAT as the `WINGET_TOKEN` repo secret).
