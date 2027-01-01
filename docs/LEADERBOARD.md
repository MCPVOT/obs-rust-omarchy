# Leaderboard — high-value commits only

We rank **value, not volume**. Spam-shaped commits (typo/wip/merge/revert/whitespace/
format/bump) score **0** and are rejected in review. One solid fix beats ten cosmetics.
See `CONTRIBUTING.md` for the no-spam rules.

## Scoring (by commit subject tag, set by the PR `value` label)

| Weight | Kind | Examples |
|---|---|---|
| **4** | real fix / feature / perf / security | `fix: VAAPI HEVC profile id must be int`, `feat: obs-zoom font scale` |
| **3** | theme / UI-UX / hardware tune | `theme: cyan focus ring`, `slice: cap OBS at 150%`, `pad: steer damp` |
| **2** | docs / notes / tests / probes | `docs: architecture flowgraph`, `test: 10 s capture probe` |
| **1** | misc config/glue | `config: app-id desktop file` |
| **0** | spam — not counted, not merged | typo, whitespace, wip, merge, revert, bump, format, cosmetik README |

Each merged PR earns its value weight once; extra commits in the same PR add points only
if they carry their own tag. Maintainer review confirms the evidence (screenshots, ffprobe,
`obs-ws`, `sensors`, logs). Prizes: 💙 bragging rights, a spot in the README, and your
handle in `themes/CyanHUD.ovt` credits when you leave a visible mark.

Refresh with `obs-leaderboard --write`.

## Current standings

<!-- LEADERBOARD:START -->
_Updated 2026-12-31 09:24 by `obs-leaderboard --write`_

| # | Contributor | Value score | Valued commits | Highlights |
|---|---|---|---|---|
| 1 | `MCPVOT <mcpvot@users.noreply.github.com>` | **49** | 20 | feat(cli): portal staleness + repair, preview, MCP server, obs-size, obs-clip, Studio HUD Tauri app; ci: fix grep -P flag combination in path guard; fix(cli): obs-zoom reads user.ini; utf8-safe output; rust launcher; env-dr |
<!-- LEADERBOARD:END -->