# Architecture — OBS-Studio-Rust on Omarchy/Hyprland

> **Hardware note**: the reference setup (Radeon 8060S / VAAPI HEVC) is only a reference. On
> other GPUs use the matching encoder in `profiles/` (NVENC for NVIDIA via `obs-nvenc`, VAAPI
> H.264/AV1 for AMD/Intel, or x264 as a last resort) — the theme, plugins, keybinds, Rust CLI,
> Studio HUD and docs are hardware-neutral.

## Design invariant: zero hosted server, zero HTTP server, zero companion ports

The repo is 100% local and source-only — users clone it and build locally. There is no hosted
backend, no HTTP server, no companion daemon, and no Node/npm toolchain:

- `cli/` is 100% Rust (`serde_json` only, 10 binaries, 0 shell scripts) and talks to OBS over
  OBS's own loopback obs-websocket (`127.0.0.1:4455`, auth from `config.json`).
- `studio-app/` is a standalone **Tauri v2** native desktop app (`obs-studio-hud`) that embeds
  `studio/index.html` from disk (`frontendDist: "../studio"`, `withGlobalTauri: true`) and
  calls the CLI in-process through `window.__TAURI__.core.invoke` (`get_state`,
  `get_preview_data_url`, `get_clips`, `run_action`). It never opens a listening port.
- `obs-ws mcp` is a stdio MCP server with a persistent obs-websocket session — no sockets of
  its own beyond the outbound loopback websocket connection to OBS.
- Verify: `ss -tlnp` shows no listener owned by `obs-studio-hud`, `obs-ws`, or any helper.

## System map

```
  monitor (ScreenCast portal) ──► xdg-desktop-portal-hyprland ──► PipeWire stream
       │                                                              │
       │  (stale portal after PipeWire restart → 5 s timeout;         ▼
       │   PartOf=pipewire.service drop-in fixes it permanently)  OBS-Studio-Rust
       │                                                              │  OpenGL EGL render
       ▼                                                              │  GPU encode (VAAPI/NVENC/x264 fallback)
  PipeWire audio (Desktop Audio, Mic/Aux muted) ──────────────────────┤
                                                                      ▼
                                                            MKV → ~/Videos/OBS-Rust
                                                                      ▲
  Hyprland keybinds ──► obs-open / obs-rec / obs-close / obs-move /  │  (obs-websocket v5
                        obs-zoom / obs-size                          │   loopback :4455)
  Omarchy bar widget ──► obs-ws repair / obs-studio-hud              │
  Hermes plugin ──────► Rust CLI (obs-ws / obs-clip / obs-size / …) ─┘
  obs-ws mcp (2 tools) ──► persistent WS ─────────────────────────────┘
  obs-studio-hud (Tauri v2) ── in-process IPC ──► obs-rust-cli library ──► OBS / FFmpeg / whisper.cpp
```

## Runtime wiring

- **Launcher**: `obs-rust` resolves the newest `~/Applications/OBS-Studio-Rust-*.AppImage`
  (or `OBS_APPIMAGE` / `config.toml: appimage`) and runs it via
  `systemd-run --user --scope --slice=obs.slice --unit=obs-rust-app …`, forwarding the live
  Wayland/X session env and logging to `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rust.log`.
  `obs.slice` caps OBS (`CPUQuota=150%`, `CPUWeight=50`, `MemoryHigh=4G`, `MemoryMax=6G`,
  `IOWeight=50`) so the game and agent keep headroom.
- **Setup**: `obs-rust setup [--dry-run]` is the idempotent installer for repo assets — theme,
  `HUD Game` profile, `obs.slice`, the portal drop-in, the Hyprland float rule, the desktop
  entry and the `config.toml` template. `--dry-run` prints the plan as JSON.
- **Capture**: OBS `pipewire-screen-capture-source` → portal `org.freedesktop.portal.ScreenCast`
  (`xdg-desktop-portal-hyprland`). Needs a one-time user monitor pick (**Open Selector →
  Outputs → monitor → Share → OK**); the `RestoreToken` makes later sessions automatic.
  Restarting PipeWire voids the token — `obs-ws doctor` flags `portal_stale_after_pipewire_restart`
  and `obs-ws repair` restarts only the stale portal, fits the capture source to canvas
  (`OBS_BOUNDS_SCALE_INNER`), opens the picker and focuses OBS. The systemd drop-in
  `PartOf=pipewire.service` prevents the stale-portal 5 s timeout permanently.
- **Encoding**: reference profile `HUD Game` — Advanced output, `hevc_ffmpeg_vaapi_tex`
  (`recordEncoder.json`: `"profile": 1` = HEVC Main integer id, bitrate 40000, CBR,
  keyint_sec 2, bframes 0) → iGPU VCN. Audio: 48 kHz AAC 256k, `Mic/Aux` muted, Desktop
  Audio only. Other vendors pick NVENC or VAAPI H.264/AV1 in `docs/AI-CUSTOMIZATION.md`.
- **Automation**: obs-websocket v5 on loopback `127.0.0.1:4455` (auth required; password in
  plugin config). `obs-ws` is the CLI surface (`info|list|settings|props|doctor|repair|preview|scene|chapter|pause|mcp|req`),
  `obs-rec/obs-open/obs-close/obs-move/obs-zoom/obs-size` are the Hyprland keybind entry points
  (SUPER+ALT+O / K / SHIFT+O / M / = - 0, `obs-size` for instant S/M/L/FULL resize).
- **Lean Rust MCP**: `obs-ws mcp` exposes 2 tools by default — `obs_ctl` (unified dispatcher:
  `status|doctor|repair|record|pause|scene|chapter|preview|window|clip`) and `obs_help` —
  with persistent WS pooling and single-line JSON; `--full` exposes 8 separate tools.
- **Native Studio HUD**: `studio-app/` (separate crate `obs-studio-hud`) embeds
  `studio/index.html` and exposes Tauri commands `get_state`, `get_preview_data_url`,
  `get_clips`, `run_action` (record/pause/scene/chapter/repair/props/open/close/move/size/zoom/
  clip incl. `open_folder`), with a persistent WS session and 5 s env cache. On Wayland it sets
  `WEBKIT_DISABLE_DMABUF_RENDERER=1` before Tauri initialises unless already set (AMD Mesa
  blank-render guard). `studio-app` depends on `cli/`; `cli/` never depends on Tauri/GTK/WebKit.
- **Post-production**: `obs-clip` wraps FFmpeg/VAAPI (`list|probe|remux|web|vertical|blur|sheet|autocut|trim|bundle|captions`)
  with a CPU-package thermal gate (`thermal_guard_c`, default 87 °C; refuses heavy transcodes
  within 2 °C), RETAKE chapter sidecars, one-command `bundle` (clean web MP4 + contact sheet +
  rebased `chapters.md`), and hardware-agnostic local `whisper.cpp` captions.
- **Theme**: `CyanHUD.ovt` extends `Yami` — navy glass ramp, cyan/teal accents, green/amber/
  red status, pink+purple remapped, ink text (no `#fff`), mono font (JetBrainsMono NF),
  1px cyan hairlines, cyan tab underline/selected rows, HUD sliders & progress bars.
- **Window**: `hypr/obs.lua` floats OBS; `obs-size` resizes the floating window instantly
  via Hyprland (transform-aware, no restart). Never set `hyprbars:no_bar`
  (frameless → no close/move).
- **Audio tuning** (optional): a PipeWire drop-in with quantum 2048 / rate 48000 keeps game +
  music + OBS monitor from xrunning.

## Health checks

1. `obs-ws doctor` → `reachable: true`, capture source non-zero dimensions, portal not stale,
   zero secrets printed.
2. `obs-ws req GetRecordStatus` → `outputActive` false / true expected.
3. `obs-ws list` → capture source transform matches monitor (e.g. 2560×1440 @ 0,0 scale 1).
4. `grep -iE "error|warning" ${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rust.log`
   → only known harmless lines (Fontconfig, libnvidia-encode probe, DeckLink, portal app-id
   registration).
5. Recording probe: 10 s clip → `ffprobe` = expected codec/resolution/fps + AAC 48 kHz stereo,
   expected bitrate; low CPU and Tctl under `thermal_guard_c`.
6. Zero-port check: `ss -tlnp` shows no listener for `obs-studio-hud` or the CLI helpers
   (only OBS's own loopback obs-websocket).
