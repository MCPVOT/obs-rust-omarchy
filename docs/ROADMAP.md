# Roadmap — leading OBS-Studio-Rust as an Omarchy-grade app

> **Hardware note**: the reference setup (Radeon 8060S / VAAPI HEVC) is only a reference. On
> other GPUs use the matching encoder in `profiles/` (NVENC for NVIDIA via `obs-nvenc`, VAAPI
> H.264/AV1 for AMD/Intel, or x264 as a last resort) — the theme, plugins, keybinds, Rust CLI,
> Studio HUD and docs are hardware-neutral.

## Done (verified live, 2026-12-31)

- Cyan HUD theme variant (`themes/CyanHUD.ovt`) — glass panel palette, mono font,
  cyan hairlines, status colours, no pink/white/purple.
- HUD Game profile: 1440p60 HEVC VAAPI 40 Mbps CBR MKV on the iGPU; Mic muted.
- `obs.slice` cap (150 % / weight 50 / 6 G) + Rust launcher in the slice; idempotent
  `obs-rust setup [--dry-run]` installer.
- obs-websocket enabled + **100% Rust CLI** (`obs-ws`, `obs-rec`, `obs-open`, `obs-close`,
  `obs-move`, `obs-zoom`, `obs-size`, `obs-clip`, `obs-leaderboard`, `obs-rust`), Hyprland
  keybinds, Omarchy menu row.
- `obs-ws doctor` (stale portal detection, redacted JSON) + `obs-ws repair` (restart stale
  portal, fit canvas, open picker, focus OBS) + permanent portal drop-in
  `PartOf=pipewire.service`.
- `obs-ws preview`, `scene`, `chapter`, `pause`, and the lean **2-tool Rust MCP server**
  (`obs-ws mcp`: `obs_ctl` + `obs_help`, ~110 schema tokens, persistent WS, `--full` opt-in).
- `obs-clip` pipeline: lossless remux, 1080p web MP4, 9:16 vertical, privacy blur, contact
  sheet, `autocut` RETAKE removal, `trim`, one-command `bundle` with rebased `chapters.md`,
  hardware-agnostic local whisper.cpp `captions`, thermal ceiling check.
- Floating window rules (no tiling, no `hyprbars:no_bar`); instant transform-aware
  `obs-size` S/M/L/FULL; `obs-move` left↔right.
- UI font zoom: `obs-zoom +/-/0` (FontScale 8–16, default 10) bound SUPER+ALT+= / - / 0.
- **Zero-server native Studio HUD**: standalone Tauri v2 app (`studio-app/` → `obs-studio-hud`,
  ~6 MB stripped ELF, zero Node/npm, zero listening ports, direct in-process IPC, Wayland AMD
  DMABUF guard), embedding `studio/index.html` with captions/open-folder/whisper pill/busy
  feedback/keyboard shortcuts.
- Quickshell Omarchy bar widget (`○ OBS` / `● REC`, left record / middle repair / right HUD)
  and Hermes plugin v0.3.0.
- Live portal capture verified with preview + verified 10 s recording; audio calm PipeWire
  quantum 2048 drop-in.
- Docs: `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/DIAGRAMS.md`, `docs/WORKFLOWS.md`,
  `docs/STUDIO-WORKFLOW.md`, `docs/AGENT-WORKFLOWS.md`, `notes/pitfalls.md`.

## Next (ordered, small steps)

1. **Seamless zoom**: avoid the ~10 s restart — patch OBS-Studio-Rust to apply FontScale live
   from the Appearance signal (upstream-friendly change) or add a View → UI Scale menu. Until
   then `obs-zoom` restarts the app cleanly.
2. **Omarchy plugin packaging**: keep the bar widget + launcher + keybinds as an `omarchy-*`
   plugin (REC dot from `obs-rec.state`; commands: start/stop record, repair portal, resize,
   zoom, launch native Studio HUD). Treat OBS as a first-class Omarchy app.
3. **Upstream `CyanHUD.ovt` PR** to `obs-rust/obs-studio` (a valid Yami variant — no code
   change) + PR for the VAAPI HEVC profile-id default bug (`profile` must be int 1; string
   names land as 0 → "No usable encoding profile found").
4. **HUD follow-ups**: clip-row progress/streaming feedback for very long bundles, inline
   chapters.md viewer, and keep the Tauri IPC schema in lockstep with `cli/` tests.
5. **Balance pass during recording**: compare `obs-ws req GetStats` + `ffprobe` before/after
   (preview off during gameplay, bitrate 30–40 M, keyint, VRR check); tune from data.
6. **Fork deep-dive**: build obs-rust locally under a CPU-capped scope (Qt6 + prebuilt libs
   from obs-studio-libs), start upstreaming UI/UX fixes (theme var validation for the
   toggle_border trap, portal app-id registration warning, memory-leaks=2 at exit).
