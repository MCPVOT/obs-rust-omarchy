# obs-rust-omarchy

**OBS-Studio-Rust, tuned for Omarchy/Hyprland — for humans and coding agents.**

A companion project for [obs-rust/obs-studio](https://github.com/obs-rust/obs-studio) (the
Rust OBS fork): a HUD theme variant, hardware-neutral encoder profiles (VAAPI AMD/Intel,
NVENC NVIDIA, x264 fallback), a capped systemd slice, a **100% Rust CLI** around
obs-websocket, a **zero-server Tauri v2 Studio HUD**, a **lean 2-tool Rust MCP server**, a
**Hermes plugin + skill** and an **Omarchy bar widget** — plus engineering maps, agent task
templates and a high-value contributor leaderboard.

Everything is **local and source-only**: clone the public repo and build yourself. There is
zero hosted backend, zero HTTP server, and the companion tools open zero listening TCP ports
(`obs-studio-hud` talks to `cli/` through in-process Tauri v2 IPC; OBS itself keeps its own
loopback obs-websocket on `127.0.0.1:4455`).

Reference setup: Omarchy 4.6 / Hyprland on a Ryzen AI MAX+ / Radeon 8060S machine (VAAPI
HEVC, 2560×1440@60). Nothing is tied to it: swap the encoder/device in `profiles/` and the
paths in `config.toml` — theme, keybinds, plugins, CLI, Studio HUD and docs stay the same.

```mermaid
flowchart LR
  M[Monitor] -->|ScreenCast portal| P[PipeWire stream]
  P --> OBS[OBS-Studio-Rust]
  OBS -->|OpenGL EGL| R[GPU render]
  R -->|VAAPI / NVENC| E[Encoder]
  E --> F[(MKV recordings)]
  AU[PipeWire audio] --> OBS
  WS[obs-websocket 127.0.0.1:4455] -.-> OBS
  K[Hyprland keybinds] --> CLI[Rust CLI<br/>obs-ws / obs-rec / obs-open / obs-size / obs-clip]
  CLI --> WS
  MCP[obs-ws mcp · obs_ctl + obs_help] --> WS
  HUD[obs-studio-hud · Tauri v2<br/>in-process IPC · zero ports] --> CLI
  H[Hermes plugin obs-rust] --> CLI
  O[Omarchy bar widget] --> CLI
```

## Quick start

```bash
git clone https://github.com/MCPVOT/obs-rust-omarchy && cd obs-rust-omarchy
# 1. 100% Rust CLI (10 binaries, 0 shell scripts, 0 listening companion ports — std + serde_json only)
cargo build --release --manifest-path cli/Cargo.toml
install -m755 cli/target/release/{obs-rust,obs-ws,obs-rec,obs-open,obs-close,obs-move,obs-size,obs-zoom,obs-clip,obs-leaderboard} ~/.local/bin/
# 2. install repo assets idempotently (theme, profile, slice, portal drop-in, hypr float rule, config template)
obs-rust setup              # add --dry-run to print the plan as JSON
systemctl --user daemon-reload
# 3. Optional: native zero-port Tauri v2 Studio HUD desktop app (zero Node/npm, zero HTTP server — requires webkit2gtk-4.1)
cargo build --release --manifest-path studio-app/Cargo.toml
install -m755 studio-app/target/release/obs-studio-hud ~/.local/bin/
install -Dm644 desktop/obs-studio-hud.desktop ~/.local/share/applications/obs-studio-hud.desktop
# 4. launch OBS and run diagnostics (or launch native `obs-studio-hud`):
obs-open && obs-ws doctor
```

- `user.ini`: `[Basic] Profile=HUD Game` · `[Appearance] Theme=com.obsproject.Yami.CyanHUD`
  · `[General] FirstRun=false` · `[BasicWindow] ConfirmOnExit=false`.
- obs-websocket: enable in OBS (`server_enabled: true`, keep auth, loopback only — port
  auto-read from `config.json`).
- Capture: `obs-ws repair` (or `obs-ws props`) → **Open Selector → Outputs → monitor → Share → OK**.
- Encoder: **VAAPI HEVC needs `"profile": 1` (integer) in `recordEncoder.json`** — string
  names parse to 0 → `No usable encoding profile found`.
- Stale portal fix: `systemd/xdg-desktop-portal-hyprland.partof-pipewire.conf`
  (`PartOf=pipewire.service`) permanently prevents the 5 s black-preview timeout after a
  PipeWire restart; `obs-ws repair` recovers live without touching audio/mic.
- Personalization: edit `~/.config/obs-rust-omarchy/config.toml` (monitors, capture source,
  AppImage path, thermal limit, whisper model) — or ask an AI agent to run `obs-ws doctor`
  and follow `docs/AI-CUSTOMIZATION.md`.

## Keybinds (Hyprland)

| Keys | Action |
|---|---|
| SUPER+ALT+O | start/stop recording (`obs-rec`) |
| SUPER+ALT+K | focus or launch OBS (`obs-open`) |
| SUPER+ALT+M | move window left ↔ right screen, re-centred (`obs-move`) |
| SUPER+ALT+SHIFT+O | close OBS cleanly (`obs-close`) |
| SUPER+ALT+= / - / 0 | bigger / smaller / reset UI text (`obs-zoom`) |
| SUPER + drag | move (left) / resize (right) the floating window |

Studio HUD keyboard shortcuts (when not typing in an input): `R` record, `P` pause,
`1/2/3/4` OBS window Small/Medium/Large/Full, `+`/`-`/`0` HUD zoom.

## What's inside

- `themes/CyanHUD.ovt` — OBS theme variant extending `com.obsproject.Yami`: navy glass
  `#04080c`, cyan `#38e8f2` linework, green `#a7f25a` OK, amber `#f6c453` warn, red
  `#ff6157` crit, ink `#e6f3f8` (never `#fff`), no pink/purple, mono font, cyan hairlines.
- `profiles/HUD Game/` — Advanced output, `hevc_ffmpeg_vaapi_tex` 40 Mbps CBR, 2 s
  keyint, 0 B-frames, MKV → `~/Videos/OBS-Rust`, 2560×1440@60 NV12/BT.709, 48 kHz AAC 256k.
- `systemd/` — `obs.slice` (CPUQuota 150 %, CPUWeight 50, MemoryHigh 4G, MemoryMax 6G) and
  `xdg-desktop-portal-hyprland.partof-pipewire.conf` (portal restart ordering fix).
- `cli/` — **100% Rust** crate `obs-rust-cli` (`serde_json` only — 10 binaries, 0 shell
  scripts, 0 listening ports):
  - `obs-rust` — AppImage launcher in `obs.slice` + idempotent `obs-rust setup [--dry-run]` installer
  - `obs-ws` — WebSocket v5 client: `info|list|settings|props|doctor|repair|preview|scene|chapter|pause|mcp|req`
    (`doctor` detects stale portal after PipeWire restart; `repair` restarts stale portal,
    fits canvas `OBS_BOUNDS_SCALE_INNER`, opens picker + focuses OBS; `obs-ws mcp` is an
    ultra-lean **2-tool** persistent-WS stdio MCP server: `obs_ctl` + `obs_help`, ~110
    schema tokens, `--full` optional)
  - `obs-size` — instant transform-aware Hyprland floating window resize
    (`small|medium|large|full|+|-`, zero restart)
  - `obs-clip` — `list|probe|remux|web|vertical|blur|sheet|autocut|trim|bundle|captions`:
    VAAPI GPU encoding with thermal ceiling check, automatic RETAKE removal, one-command
    `bundle` with rebased `chapters.md`, hardware-agnostic local whisper.cpp captions
  - `obs-rec` (`--demo` DND mode via `makoctl`, chapter sidecar finalizer), `obs-open`,
    `obs-close`, `obs-move`, `obs-zoom`, `obs-leaderboard`
- `studio-app/` + `studio/index.html` — **zero-Node, zero-server Tauri v2 native desktop app**
  (`obs-studio-hud`, ~6.1 MB stripped ELF, **zero listening TCP ports** — direct in-process
  Rust IPC via `window.__TAURI__.core.invoke`): live preview with S/M/L/WIDE sizing,
  1-click portal repair + display picker, instant window sizing, close OBS, Demo DND mode,
  chapters/retakes, GPU clip exports with `AUTO-CUT`/`BUNDLE`/`CAPTIONS`/`TRIM`, `OPEN FOLDER`,
  whisper readiness pill and keyboard shortcuts. Build locally yourself
  (`cargo build --release --manifest-path studio-app/Cargo.toml` once `webkit2gtk-4.1` is
  installed; Wayland AMD DMABUF guard built in).
- `config.example.toml` — local `~/.config/obs-rust-omarchy/config.toml` template so personal
  monitors, capture sources, whisper paths, and presets never touch git.
- `hermes-plugin/` — thin Hermes shim v0.3.0: `obs_rust_status`, `obs_rust_record`,
  `obs_rust_sources`, `obs_rust_studio`, `obs_rust_window`, `obs_rust_clip`.
- `omarchy-plugin/mcpvot.obs-rust/` — Omarchy bar widget (`○ OBS` / `● REC`: left record,
  middle `obs-ws repair`, right native Studio HUD; XDG-clean).
- `skills/obs-rust-omarchy/` — Hermes skill; `docs/`, `notes/`, `AGENTS.md` — AI customization,
  agent/MCP/computer-use workflows (`docs/AGENT-WORKFLOWS.md`), studio demo pipeline, and maps.

## Omarchy integration

- **Bar widget** — [`MCPVOT/omarchy-obs-rust`](https://github.com/MCPVOT/omarchy-obs-rust):
  `omarchy plugin add https://github.com/MCPVOT/omarchy-obs-rust.git --enable --yes`
  (or copy `omarchy-plugin/mcpvot.obs-rust/` to `~/.config/omarchy/plugins/`).
- **Slice cap** — recording never starves the game or the agent (`obs.slice`).
- **Hyprland rule** — `hypr/obs.lua`: float + slight transparency; never strip the Omarchy
  titlebar (`hyprbars:no_bar` removes the close/move buttons under Wayland).
- **Menu** — optional root row “OBS Studio Rust” → `obs-open` in
  `~/.config/omarchy/extensions/omarchy-menu.jsonc`.

## Hermes integration — fine-tuned for agentic work

| Surface | Where |
|---|---|
| Plugin | `hermes-plugin/` → `hermes plugins install obs-rust` (catalog) or `hermes plugins install MCPVOT/obs-rust-omarchy --subdir hermes-plugin --force --enable` |
| MCP | `{"mcpServers":{"obs-rust":{"command":"obs-ws","args":["mcp"]}}}` — 2 lean tools (`obs_ctl`, `obs_help`) |
| Skill | `skills/obs-rust-omarchy/SKILL.md` (also in `NousResearch/hermes-agent` optional-skills PR) |
| Agent templates | `docs/AGENT_TEMPLATES.md` — 6 paste-ready tasks (theme, encoder tune, plugin/keybind, upstream PR, bug report, flowgraph) |
| Agent guide | `AGENTS.md` — ground rules, layout, commands, hardware safety |
| Automation | every action is a CLI call with fixed JSON output: `obs-ws doctor|repair|list|settings|props|req`, `obs-clip …`, `obs-size …`; recording toggle by keybind, bar widget or HUD |

## Engineering maps & docs

- `docs/AI-CUSTOMIZATION.md` — 3-step AI onboarding (`obs-ws doctor` → `config.toml` + GPU encoder preset → `ffprobe` verify)
- `docs/STUDIO-WORKFLOW.md` — product/demo video showcasing: chapters, privacy blur, `obs-clip` bundle/autocut/trim/captions, local whisper.cpp subtitles
- `docs/ARCHITECTURE.md` — zero-server system map, runtime wiring, health checks
- `docs/DIAGRAMS.md` — Mermaid: system map, capture sequence, recording lifecycle, post-production pipeline, tuning lanes
- `docs/WORKFLOWS.md` — install (`obs-rust setup`), preview recovery (the Share step), recording stint, tuning, publish
- `docs/ROADMAP.md` — live FontScale patch, Omarchy plugin packaging, upstream PRs, fork build
- `docs/SKILL-AUDIT.md` — public/local boundary & cross-agent builder/reviewer pattern
- `notes/pitfalls.md` — traps learned the hard way (VAAPI profile id, PipeWire restart side
  effects, `hyprbars:no_bar`, theme var sizes)
- `docs/LEADERBOARD.md` — contributor ranking

## Contributing & leaderboard

High-value only: **no filler commits** (typo/wip/merge/whitespace/format score 0 and are
rejected). One PR = one real problem/feature with evidence (screenshot, `ffprobe` output,
`obs-ws`/`sensors`/`pw-metadata` logs) and a value label. See `CONTRIBUTING.md`,
`.github/PULL_REQUEST_TEMPLATE.md`, `.github/ISSUE_TEMPLATE/agent_task.md`.

Leaderboard weights: fix/feat 4 · theme/tune 3 · docs/test 2 · misc 1 (refreshed with
`obs-leaderboard --write`):

<!-- LEADERBOARD:START -->
_Updated 2026-12-31 09:24 by `obs-leaderboard --write`_

| # | Contributor | Value score | Valued commits | Highlights |
|---|---|---|---|---|
| 1 | `MCPVOT <mcpvot@users.noreply.github.com>` | **49** | 20 | feat(cli): portal staleness + repair, preview, MCP server, obs-size, obs-clip, Studio HUD Tauri app; ci: fix grep -P flag combination in path guard; fix(cli): obs-zoom reads user.ini; utf8-safe output; rust launcher; env-dr |
<!-- LEADERBOARD:END -->

## Target

OBS-Studio-Rust 1.1.3-beta (AppImage, based on OBS 33.0.0-beta.6), obs-websocket 5.7.5,
PipeWire 1.6, Hyprland 0.57 / Omarchy 4.6; theme tested on Qt 6.11; Tauri v2 + webkit2gtk-4.1
for the optional native Studio HUD.

## Licences

MIT for code/tooling (`LICENSE`); **CC BY-SA 4.0** for docs and the theme (`LICENSE-DOCS.md`).
Contributions are accepted under these licences.
