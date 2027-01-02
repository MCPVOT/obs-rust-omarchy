# Architecture — OBS-Studio-Rust on Omarchy/Hyprland

> **Hardware note**: the reference setup (Radeon 8060S iGPU; shipped `x264-1080` gameplay
> default, `--preset vaapi-hevc` for the no-game iGPU) is only a reference. On other GPUs use
> the matching encoder in `profiles/` (NVENC for NVIDIA via `obs-nvenc`, VAAPI H.264/AV1 for
> AMD/Intel, or x264 as a last resort) — the theme, plugins, keybinds, Rust CLI, Studio HUD
> and docs are hardware-neutral.

## Design invariant: zero hosted server, zero HTTP server, zero companion ports

The repo is 100% local and source-only — users clone it and build locally. There is no hosted
backend, no HTTP server, no companion daemon, and no Node/npm toolchain:

- `cli/` is 100% Rust (`serde_json` only, 10 binaries, 0 shell scripts) and talks to OBS over
  OBS's own loopback obs-websocket (`127.0.0.1:4455`, auth from `config.json`).
- `studio-app/` is a standalone **Tauri v2** native desktop app (`obs-studio-hud`) that embeds
  `studio/index.html` from disk (`frontendDist: "../studio"`, `withGlobalTauri: true`) and
  calls the CLI in-process through `window.__TAURI__.core.invoke` (`get_state`,
  `get_preview_data_url`, `get_image_data_url`, `get_chapters_md`, `get_clips`,
  `run_action`). It never opens a listening port.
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
- **Setup**: `obs-rust setup [--dry-run]` is the idempotent installer for the four portable
  files: `~/.config/obs-rust-omarchy/config.toml` (created only when absent — never
  overwritten), `~/.config/systemd/user/obs.slice`, the portal drop-in
  `~/.config/systemd/user/xdg-desktop-portal-hyprland.service.d/10-pipewire-partof.conf` and
  `~/.local/share/applications/obs-studio-hud.desktop`; it runs `systemctl --user
  daemon-reload` best-effort and prints a compact JSON summary. OBS-side assets are copied
  separately while OBS is closed: `themes/CyanHUD.ovt` → `~/.config/obs-studio-rust/themes/`,
  the `HUD Game` profile → `~/.config/obs-studio-rust/basic/profiles/`, `hypr/obs.lua` →
  `~/.config/hypr/obs.lua` (required from `hyprland.lua`).
- **Encoder presets**: `obs-rust apply-profile [--dry-run] [--preset vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440]`
  writes `basic.ini` + `recordEncoder.json` into the active OBS profile (from `user.ini`
  `ProfileDir`, else creates the default profile), backing up existing files to
  `*.bak-<unix_ts>` and writing atomically. It refuses while OBS is running; `--dry-run`
  reports `obs_running` without failing; a profile that already matches the preset
  (recording-relevant keys + semantic recordEncoder JSON) is a no-op. `--preset` defaults
  to `x264-1080`, the safe gameplay default on Strix Halo (obs_x264 veryfast CRF 18 high,
  NV12, OutputCX/CY 1920/1080 with BaseCX/CY untouched); `x264-1440` keeps the same x264
  settings at OutputCX/CY 2560/1440 = the base canvas for desktop/demo capture on a quiet
  machine (no rescale, no replay buffer); `vaapi-hevc` is the no-game iGPU path.
- **Capture**: OBS `pipewire-screen-capture-source` → portal `org.freedesktop.portal.ScreenCast`
  (`xdg-desktop-portal-hyprland`). Needs a one-time user monitor pick (**Open Selector →
  Outputs → monitor → Share → OK**); the `RestoreToken` makes later sessions automatic.
  Restarting PipeWire voids the token — `obs-ws doctor` (read-only) flags
  `portal_stale_after_pipewire_restart` and `obs-ws repair` restarts only the stale portal,
  fits the capture source to canvas (`OBS_BOUNDS_SCALE_INNER`), opens the picker and focuses
  OBS. If OBS is offline, `repair` still reconnects a stale portal before reporting OBS
  offline. The systemd drop-in `PartOf=pipewire.service` prevents the stale-portal 5 s
  timeout permanently.
- **Encoding**: reference profile `HUD Game` — Advanced output, shipped **`x264-1080`**
  gameplay default (`obs_x264` CPU x264 veryfast, CRF 18, profile high, NV12, 2 s keyint,
  1920×1080 `OutputCX/OutputCY` on the 2560×1440 base canvas, MKV → `~/Videos/OBS-Rust`;
  `recordEncoder.json`: `{"rate_control":"CRF","crf":18,"preset":"veryfast","profile":"high",
  "keyint_sec":2,"tune":""}`). `--preset x264-1440` is the desktop/demo variant on the
  same encoder settings (2560×1440 output = base, no rescale, no replay buffer).
  `--preset vaapi-hevc` switches to the no-game iGPU path:
  `hevc_ffmpeg_vaapi_tex` (VAAPI HEVC Main10 (profile 2), CQP 20 constant quality, 2 s
  keyint, P010, 1440p60; `"profile": 2` = HEVC Main10 integer id, rate_control CQP, qp 20,
  keyint_sec 2, bframes 0) → iGPU VCN. 10-bit needs `[Video] ColorFormat=P010`
  (`apply-profile` sets it); HEVC Main-10 playback requires a 10-bit-capable decoder;
  `obs-clip web` export re-encodes to H.264 8-bit for publishing. Audio: 48 kHz AAC 256k,
  `Mic/Aux` muted, Desktop Audio only. Other vendors pick NVENC or VAAPI H.264/AV1 in
  `docs/AI-CUSTOMIZATION.md` or via `obs-rust apply-profile`.
- **Automation**: obs-websocket v5 on loopback `127.0.0.1:4455` (auth required; password in
  plugin config). `obs-ws` is the CLI surface
  (`info|list|settings|props|toggle-record|start-record|stop-record|chapter|pause|scene|mute|req|doctor|selftest|repair|preview|mcp`),
  `obs-rec/obs-open/obs-close/obs-move/obs-zoom/obs-size` are the Hyprland keybind entry points
  (SUPER+ALT+O / K / SHIFT+O / M / = - 0, `obs-size` for instant S/M/L/FULL resize) plus the
  **global** F1 = `obs-ws start-record`, F2 = `obs-ws stop-record` binds that fire even when a
  fullscreen game has focus — OBS's own hotkeys only work while the OBS window is focused on
  Wayland.
  `obs-ws mute [input] [--on|--off]` lists audio inputs with mute states or mutes/unmutes one
  input; `obs-ws selftest` prints a JSON scorecard for the install, MCP byte budget, clip
  listing, disk space and zero HUD listening sockets.
- **Lean Rust MCP**: `obs-ws mcp` exposes 2 tools by default — `obs_ctl` (unified dispatcher:
  `status|audio|doctor|repair|record|pause|scene|chapter|preview|window|clip|apply_profile`)
  and `obs_help` — with persistent WS pooling and single-line JSON; `--full` exposes 8
  separate tools. `record start` accepts `args {demo:true}` for Demo DND; `window` supports
  `open|close|move|hud`, `size`, and `zoom`.
- **Native Studio HUD**: `studio-app/` (separate crate `obs-studio-hud`) embeds
  `studio/index.html` and exposes Tauri commands `get_state`, `get_preview_data_url`,
  `get_image_data_url` (`{path}` → `data:image/…;base64,…` for png/jpg/jpeg/webp files inside
  `videos_dir`, ≤ 12 MiB), `get_chapters_md` (`{path}` → UTF-8 text of a `.md` file inside
  `videos_dir`, ≤ 256 KiB, rendered with `textContent` in the inline monospace `<pre>`
  chapters panel), `get_clips`, and `run_action` (`record` incl. `mode`/`demo`,
  `pause`, `scene`, `chapter`, `mute` incl. `input`/`muted`, `repair`, `props`, `open`,
  `close`, `move`, `size`, `zoom` (live theme override — works while recording; legacy
  `--restart` fallback only is recording-guarded) — `clip`,
  `open_path` (confined to `videos_dir`), `apply_profile` (`preset`, `dry_run`), and
  `open_folder`). Clip `run_action` receipts carry `data` with `output`, `sheet_png`,
  `web_mp4`, `chapters_md`, `vertical_mp4` and `srt` so the HUD can offer VIEW SHEET /
  VIEW CHAPTERS / OPEN OUTPUT. `get_state` includes `disk_free_gb`/`disk_low`, `audio`,
  `whisper_ready`, `profile`/`encoder`/`profile_preset`, `portal_stale`, `tctl_c` and `clip_progress`
  (`{active, op, path, elapsed_s}` while `obs-clip` runs, driving the clip-row
  `clipping…` busy state even for MCP/Hermes-started clips). A persistent WS session and 5 s
  env cache keep 2 s polling cheap. On Wayland it sets `WEBKIT_DISABLE_DMABUF_RENDERER=1`
  before Tauri initialises unless already set (AMD Mesa blank-render guard). `studio-app`
  depends on `cli/`; `cli/` never depends on Tauri/GTK/WebKit.
- **Post-production**: `obs-clip` wraps FFmpeg/VAAPI (`list|probe|remux|web|vertical|blur|sheet|autocut|trim|bundle|captions`)
  with a CPU-package thermal gate (`thermal_guard_c` in `config.toml`, default 87 °C; refuses
  heavy transcodes within 2 °C — enforced for `web`, `vertical`, `blur`, `sheet`,
  `autocut --web`, `trim --web`, `bundle` and `captions --burn`), RETAKE chapter sidecars
  (`active-chapters.json` in the state dir while recording, finalized to
  `<stem>.chapters.json` next to the recording on stop), one-command `bundle` (clean web MP4 +
  contact sheet + rebased `chapters.md`), and hardware-agnostic local `whisper.cpp` captions.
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
   zero secrets printed (auth material is redacted to `password_set`/`redacted_settings_keys`).
2. `obs-ws selftest` → JSON scorecard: `setup_dry_run`, `mcp_stdio` (2 tools, `tools/list`
   byte budget), `clip_list`, `disk_free`, `hud_port_free` (zero listening HUD sockets).
3. `obs-ws req GetRecordStatus` → `outputActive` false / true expected.
4. `obs-ws list` → capture source transform matches monitor (e.g. 2560×1440 @ 0,0 scale 1).
5. `grep -iE "error|warning" ${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rust.log`
   → only known harmless lines (Fontconfig, libnvidia-encode probe, DeckLink, portal app-id
   registration).
6. Recording probe: 10 s clip → `ffprobe` = expected codec/resolution/fps + AAC 48 kHz stereo,
   expected bitrate; low CPU and Tctl under `thermal_guard_c`.
7. Zero-port check: `ss -tlnp` shows no listener for `obs-studio-hud` or the CLI helpers
   (only OBS's own loopback obs-websocket).
