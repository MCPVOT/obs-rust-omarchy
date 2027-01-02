# Plugin catalog entry — `obs-rust` (draft for NousResearch/hermes-agent)

This is the exact entry we will submit as `plugin-catalog/obs-rust.yaml` in
[`NousResearch/hermes-agent`](https://github.com/NousResearch/hermes-agent). No upstream PR is
opened from this repo — this file is the reviewed source of truth for that PR.

## `plugin-catalog/obs-rust.yaml`

```yaml
name: obs-rust
repo: https://github.com/MCPVOT/obs-rust-omarchy
sha: 7acc14f6cb6b14ac5de0704c53cff410adf16804
subdir: hermes-plugin
title: OBS Studio Rust
description: >-
  Control OBS-Studio-Rust on Omarchy/Hyprland through a local Rust CLI (obs-ws, obs-rust,
  obs-size, obs-clip, obs-studio-hud): recording status, start/stop/toggle/pause, live stats,
  stream and replay-buffer control (save replay), scenes & PipeWire capture repair, live
  chapter markers, instant window resize/move/close, encoder preset list/apply-profile, and
  GPU VAAPI clip post-processing (remux, trim, blur, contact sheet, autocut, bundle,
  captions). Local only: talks to the loopback obs-websocket (127.0.0.1:4455) and invokes
  the local obs-* binaries; the plugin opens no listening ports and makes no network calls.
  Disclosure — controls the local OBS recording/replay outputs (writes video files under
  the configured recordings folder), runs the user's installed obs-clip/ffmpeg/whisper
  binaries for post-production, and reads/writes OBS profile files under
  ~/.config/obs-studio-rust when applying an encoder preset (OBS must be closed).
maintainer: MCPVOT
tier: community
category: tools
version: "0.4.0"
requires_hermes: ">=1.1.0"
docs_url: https://github.com/MCPVOT/obs-rust-omarchy#readme
screenshots:
  - https://raw.githubusercontent.com/MCPVOT/obs-rust-omarchy/7acc14f6cb6b14ac5de0704c53cff410adf16804/assets/shots/hud.png
  - https://raw.githubusercontent.com/MCPVOT/obs-rust-omarchy/7acc14f6cb6b14ac5de0704c53cff410adf16804/assets/shots/obs-cyanhud.png
platforms:
  - linux
capabilities:
  provides_tools:
    - obs_rust_clip
    - obs_rust_record
    - obs_rust_sources
    - obs_rust_status
    - obs_rust_studio
    - obs_rust_window
  provides_hooks: []
  provides_middleware: []
  requires_env: []
```

## Pin notes

- `sha: 7acc14f6cb6b14ac5de0704c53cff410adf16804` is the pushed head that ships
  `hermes-plugin/` v0.4.0 (Hermes Python SDK, `plugin = Plugin()`) **and** the two screenshots
  under `assets/shots/`. Both `screenshots` URLs are raw.githubusercontent.com URLs at that
  same sha (verified `200`). If `hermes-plugin/` or the shots change, bump `sha` and both
  URLs together — never point a screenshot at a different commit than the pin.
- `subdir: hermes-plugin` — the admission CI joins `subdir` onto the pinned clone;
  `hermes-plugin/plugin.yaml` declares `name: obs-rust`, `version: 0.4.0`,
  `requires_hermes: ">=1.1.0"`, `kind: standalone`, the six `provides_tools` above.
- `screenshots` feed the Marketplace page (`/marketplace/obs-rust`): https URLs on
  `raw.githubusercontent.com` / `github.com` only, at most 6 (we ship 2).
- `platforms: [linux]` — Omarchy/Hyprland/Wayland box; the CLI is std + `serde_json` only
  and the plugin itself opens zero listening ports.
- `title` is the optional cosmetic label; the entry name (`obs-rust`) must match the file
  name `obs-rust.yaml`.

## Checks run on this entry

- `hermes plugins validate hermes-plugin --require-sdk --install-deps` → all manifest,
  requires_hermes, capability probe, declared tools/hooks/middleware, Python SDK, collisions,
  security-scan and no-core-override checks pass → **Validation passed.**
- `python3 scripts/validate_plugin_catalog.py obs-rust.yaml --json` (the hermes-agent
  `plugin-catalog` validator, run against the exact YAML above) → `{"ok": true, "errors": [],
  "warnings": []}`.
- Both `screenshots` URLs return HTTP 200 at the pinned sha.
- `obs-ws mcp` still exposes 2 tools with `tools/list` under the 900-byte CI budget.
