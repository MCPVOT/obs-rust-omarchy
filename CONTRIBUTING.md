# Contributing

This project makes **OBS-Studio-Rust** a first-class Linux desktop app (Cyan HUD theme,
iGPU-only encoding, capped slice, keybinds, websocket automation, docs & flowgraphs).
Everyone — humans *and* coding agents — is welcome. We only care about **high-value work**.

## Ground rules (no spam)

- **No filler commits**: no typo-only, whitespace-only, revert churn, "update README",
  "wip", comment tweaks, or duplicated content. One PR = one real problem or feature.
- **No AI slop floods**: don't open multiple PRs a day; batch a session's work into one
  coherent PR with evidence (screenshots, ffprobe, logs, commands + output).
- **Verify live**: any UI/encoder/config change must include the probe that proves it
  (screenshot, `obs-ws`, `ffprobe`, `sensors | grep Tctl`, `pw-metadata`). Unverified
  claims are rejected. Never claim GPU/CI results you did not observe.
- **Hardware safety**: heavy builds/tests run only through a CPU-capped wrapper (here
  `evox2-build-run`; CPUQuota 50 %, `CARGO_BUILD_JOBS=1`). Keep Tctl < 87 °C. Never restart
  the owner's OBS while in use.
- **Secrets**: never commit credentials, obs-websocket passwords, Steam tickets, API keys.
  Redact logs. `~/.config/obs-studio-rust/plugin_config/obs-websocket/config.json` is local.
- **Respect the HUD palette**: navy glass `#04080c`,
  cyan `#38e8f2`, green `#a7f25a`, amber `#f6c453`, red `#ff6157`, ink `#e6f3f8`; no pure
  white, no pink/purple, no emoji panels, mono numerals, tiny caps labels.
- **Rust quality gate**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  and `cargo test` must pass in `cli/`.
- **Public-repo hygiene**: never commit personal usernames (`/home/<user>`), private
  project/profile names, or secrets. Machine-specific overrides belong in local
  `~/.config/obs-rust-omarchy/config.toml`.
- **Licences**: MIT for code (systemd, cli, profiles), CC BY-SA 4.0 for docs & theme.
  Contributions are accepted under these licences.

## What we want (good first tasks)

1. **Theme**: extend `themes/CyanHUD.ovt` (panel chrome, mixer/meters, icons), fix any
   Yami-variable traps.
2. **Upstream**: `CyanHUD.ovt` is a valid Yami variant → help get it into
   `obs-rust/obs-studio/themes/`. Report the VAAPI HEVC `profile` integer bug (string
   names become 0 → "No usable encoding profile found") + live FontScale apply.
3. **Omarchy widget & Studio UX**: extend `omarchy-plugin/mcpvot.obs-rust/` (REC duration,
   chapter mark / pause menu) and VAAPI post-processing presets in `docs/STUDIO-WORKFLOW.md`.
4. **Hardware presets**: add tested `profiles/` presets for NVIDIA NVENC, Intel QSV/VAAPI,
   and multi-monitor Hyprland layouts.
5. **Docs/audit**: keep AGENTS.md, ARCHITECTURE.md, AI-CUSTOMIZATION.md, notes/pitfalls.md
   honest (evidence-first, one rule per lesson).

## Pull requests

- Branch `feat/<slug>`, `fix/<slug>`, `docs/<slug>`; commits follow
  `area: what & why` (e.g. `theme: cyan-focus ring on combo boxes`).
- Fill `.github/PULL_REQUEST_TEMPLATE.md` (evidence section is mandatory).
- Pre-commit: `git status`, run the checks you claim, attach screenshots/ffprobe/logs.
- **Commit identity**: use your own GitHub noreply identity (`MCPVOT
  <mcpvot@users.noreply.github.com>` for maintainer commits); never a personal email.
- PRs get a **value label** (`high-value`, `feature`, `fix`, `docs`, `docs-theme`).
  Only labelled PRs count on the leaderboard (see `docs/LEADERBOARD.md`).

## Issues & agents

Use `.github/ISSUE_TEMPLATE/agent_task.md` for agent tasks; paste-ready prompts for
agents and humans live in `docs/AGENT_TEMPLATES.md` — they include the safety rules,
verification commands and expected output. Agents: read `AGENTS.md` first, then
`notes/pitfalls.md`, and never invent results.

## Style

- Docs: condensed, pointer-first, one rule per lesson, evidence in parentheses.
- Code: Rust for all CLI tooling (`cli/`, pure std + serde_json: own SHA-256/base64/WebSocket client for obs-websocket). Python only in the Hermes plugin.
- Theme: variable overrides first, QSS only where Yami has no variable.

## Leaderboard

We keep a **high-value commits leaderboard** (`docs/LEADERBOARD.md`): weighted by merged
PR value label, not raw commit count — so one solid fix beats ten typos. See the doc for
weights and refresh it with `obs-leaderboard --write` (built to
`cli/target/release/obs-leaderboard`; install it to `~/.local/bin/` alongside the other
Rust binaries).