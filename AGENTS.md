# AGENTS.md — obs-rust-omarchy

> **Hardware note**: the reference bench (Radeon 8060S iGPU; recording default `x264-1080`
> for gameplay, `x264-1440` for desktop/demo capture, VAAPI HEVC via `--preset vaapi-hevc`
> when no game is on the iGPU) described here is the
> reference. On other GPUs use the matching encoder in `profiles/` (NVENC for NVIDIA via
> `obs-nvenc`, VAAPI H.264/AV1 for AMD/Intel, or x264 fallback) — the theme, plugins,
> keybinds and docs are hardware-neutral.

Fork-customisation layer for **OBS-Studio-Rust** (`obs-rust/obs-studio` 1.1.3-beta.20261230,
based on OBS 33.0.0-beta.6) on the reference bench (Omarchy 4.6 / Hyprland, Radeon 8060S / gfx1151). Goal: make the Rust OBS feel like a first-class **Omarchy app** (Cyan HUD
theme, capped slice, encoder presets, keybinds, obs-websocket automation) and eventually
lead the fork upstream.

## Ground rules for agents working here

- **Hardware safety first.** No heavy build on this machine without a CPU-capped wrapper
  (`evox2-build-run`; CPUQuota 50 %, CARGO_BUILD_JOBS=1). Check `sensors | grep Tctl` before/after; 87 °C is
  the guard. OBS renders on the iGPU (OpenGL EGL); the gameplay recording profile is
  x264-1080 (CPU x264 veryfast, 1080p60, CRF 18), desktop/demo capture is `x264-1440` (same
  encoder settings, Output at Base 2560×1440), because VAAPI HEVC 1440p60 starves when a
  game saturates the iGPU (58 % skipped frames with a game running) — `--preset vaapi-hevc` keeps
  the iGPU VAAPI path for capture without a game.
- **Never restart OBS while the owner is clicking in it.** Use `obs-close` (graceful) then
  `obs-open`. `ConfirmOnExit=false` makes that clean.
- **Config is edited only while OBS is closed** (it rewrites `user.ini` on exit).
  Config dir is `~/.config/obs-studio-rust` (NOT `obs-studio`).
- **Everything is reversible** and each change lives in this repo: copy files, don't fork
  configs ad hoc. A change is done when it is verified live (screenshot / websocket probe
  / ffprobe) and recorded in `notes/pitfalls.md` + the `obs-recording` skill.
- Secrets: `obs-websocket` password lives in
  `~/.config/obs-studio-rust/plugin_config/obs-websocket/config.json` — never print it.
- **Privacy cover (F4):** `obs-ws cover on|off|toggle|status [--pause]` snapshots the current
  program scene + every audio input mute state to `<state_dir>/cover.state.json` (no secrets),
  switches to a black `Cover` scene (created on demand) and mutes all audio; `off` restores
  the scene and exact mutes. Recording keeps rolling while covered. For post-hoc redaction
  `obs-clip blur <file> --box x:y:w:h[@start-end]` (repeatable) and `--pick` (slurp).
  Never disable input devices (`hl.device enabled=false`) in demo/screenshot scripts.
- **Public-repo hygiene:** never commit usernames (`/home/<user>`), hardcoded UIDs (`/run/user/$UID`), private project/profile names, or secrets. Machine-specific overrides live in local `~/.config/obs-rust-omarchy/config.toml` (copy from `config.example.toml`) and state in `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/`.
- **Zero-server invariant:** zero hosted backend, zero HTTP server, zero listening TCP ports (`ss -tlnp` shows no `obs-studio` sockets). Users clone the public code and build locally.
- **100% Rust CLI (`cli/`, 10 binaries):** crate `obs-rust-cli` (`serde_json`-only) provides `obs-ws` (`info|list|settings|props|doctor|repair|preview|scene|chapter|pause|mcp|req`), `obs-size`, `obs-clip` (`list|probe|remux|web|vertical|blur|sheet|autocut|trim|bundle|captions|gif|replay-quick`; `web --max-mb` size cap, `--copy` wl-copy, `gif --fps/--width/--start/--end`), `obs-rec` (`--demo` DND + chapter sidecar), `obs-open`, `obs-close`, `obs-move`, `obs-zoom`, `obs-rust` (launcher + `setup [--dry-run]`), `obs-leaderboard`. Every PR touching `cli/` must pass `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.
- **Native Tauri v2 HUD (`studio-app/` → `obs-studio-hud`):** optional standalone crate (zero Node/npm, zero HTTP server, direct async `spawn_blocking` Rust IPC, Wayland `WEBKIT_DISABLE_DMABUF_RENDERER=1` guard). Keep Tauri/GTK dependencies strictly out of `cli/Cargo.toml`.
- **Lean Rust MCP (`obs-ws mcp`):** 2 compact tools by default (`obs_ctl` + `obs_help`, persistent localhost WS, compact JSON; `--full` optional).
- **Builder ↔ Reviewer agent flow:** split work by directory (`cli/**`, `studio-app/**` for the Rust builder; `docs/`, `studio/index.html`, `themes/`, `omarchy-plugin/`, `hermes-plugin/`, `.github/` for reviewer/docs), stage with exact `git add <paths>`, and hand off one structured receipt (`SHA`, checks run, live probe output).
- **AI onboarding entry point:** run `obs-rust setup --dry-run` + `obs-ws doctor` first (JSON diagnostics, zero secrets), then follow `docs/AI-CUSTOMIZATION.md`, `docs/AGENT-WORKFLOWS.md`, or `docs/STUDIO-WORKFLOW.md`.

## Layout

- `cli/` → `~/.local/bin/`: 10 Rust binaries (`obs-rust`, `obs-ws`, `obs-rec`, `obs-open`,
  `obs-close`, `obs-move`, `obs-size`, `obs-zoom`, `obs-clip`, `obs-leaderboard`).
- `studio-app/` + `studio/index.html` → `~/.local/bin/obs-studio-hud` (native zero-port Tauri v2 HUD).
- `themes/CyanHUD.ovt` → `~/.config/obs-studio-rust/themes/` (OBS theme variant; extend
  `com.obsproject.Yami` via `@OBSThemeMeta` / `@OBSThemeVars` + appended QSS).
- `profiles/HUD Game/` → `~/.config/obs-studio-rust/basic/profiles/HUD Game/`
  (`basic.ini` + `recordEncoder.json`; ships **x264-1080** — `obs_x264`, CRF 18, veryfast,
  high, `ColorFormat=NV12`, `[Video] OutputCX/CY=1920/1080` with Base 2560×1440, MKV →
  `~/Videos/OBS-Rust`). `--preset vaapi-hevc` is the iGPU VAAPI HEVC Main10 path (integer
  `profile: 2`, CQP 20, `ColorFormat=P010`, 1440p60) — use it only with no game on the iGPU.
  `x264-1080` also enables the replay buffer (`RecRB=true`, `RecRBTime=60`, `RecRBSize=1024`,
  `RecRBPrefix=Replay` in both `[AdvOut]` and `[SimpleOutput]`; `apply-profile
  --replay-buffer <sec>` overrides the seconds; matching a x264-1080 profile requires those keys).
- `systemd/` → `~/.config/systemd/user/`: `obs.slice` (`CPUQuota=150%`, `MemoryHigh=4G`,
  `MemoryMax=6G`) and `xdg-desktop-portal-hyprland.partof-pipewire.conf` (`PartOf=pipewire.service`
  prevents 5 s Wayland black-preview timeouts after PipeWire restarts).
- `desktop/obs-studio-hud.desktop` → `~/.local/share/applications/obs-studio-hud.desktop`.
- `hypr/obs.lua` → `~/.config/hypr/` (float rule + global record keys F1/F2/F3/F4; required from `hyprland.lua`).
- `omarchy-plugin/mcpvot.obs-rust/` & `hermes-plugin/` (v0.4.0, Hermes SDK) & `skills/obs-rust-omarchy/`.
- `notes/pitfalls.md` — every trap learned (read it before touching anything).

## Commands

| Task | Command |
|---|---|
| idempotent local setup | `obs-rust setup` (`--dry-run` to preview) |
| launch native Studio HUD | `obs-studio-hud` (0 listening ports) |
| launch / focus OBS | `obs-open` (SUPER+ALT+K) |
| close OBS | `obs-close` (SUPER+ALT+SHIFT+O) |
| record toggle / Demo DND | `obs-rec` (SUPER+ALT+O) / `obs-rec --demo` |
| global record keys | Hyprland binds F1 = `obs-ws start-record`, F2 = `obs-ws stop-record`, F3 = `obs-ws replay save`, F4 = `obs-ws cover toggle` (fire with any window focused) |
| diagnostics & portal repair | `obs-ws doctor` / `obs-ws repair` |
| stream / replay control | `obs-ws stream start\|stop\|toggle\|state` · `obs-ws replay start\|stop\|toggle\|save\|state\|last` (JSON; replay save writes `Replay <date>.mkv`; HUD SAVE REPLAY needs `outputActive`; `obs-rust` passes `--startreplaybuffer` when `[replay] auto_start = true` in config.toml and the profile has RecRB=true) |
| lean 2-tool Rust MCP server | `obs-ws mcp` (`--full` for 8 tools) |
| instant window size / move | `obs-size small\|medium\|large\|full\|+\|-` / `obs-move` |
| bigger/smaller UI text | `obs-zoom +` / `-` / `0` (SUPER+ALT+= / - / 0) — live: upserts `--font_base_value` inside `@OBSThemeVars` of `themes/CyanHUD.ovt` (needs `[Appearance] AutoReload=true`, set by `obs-rust setup`), instant, works while recording; `--restart` falls back to FontScale + OBS restart |
| showcase post-production | `obs-clip bundle\|autocut\|trim\|web\|vertical\|blur\|captions\|sheet\|gif\|replay-quick` (`web --max-mb` size cap, `--copy` → `wl-copy`); stopping a recording returns a Take-QA block (`duration_ms`, `skipped_frames`, `total_frames`, `render_lag_pct`, `tctl_c`) |

See `docs/ARCHITECTURE.md` (system map + capture/encode flowgraph) and `docs/ROADMAP.md`
(how this becomes an Omarchy plugin / upstream contribution).