# obs-rust — Hermes plugin (OBS-Studio-Rust)

Thin Hermes plugin for [obs-rust-omarchy](https://github.com/MCPVOT/obs-rust-omarchy):
controls a local **OBS-Studio-Rust** instance over obs-websocket v5 by delegating all
protocol, config and auth logic to the Rust `obs-ws` CLI. Built on the Hermes Python SDK
(`hermes_sdk`, `plugin = Plugin()`) — requires Hermes Agent **v1.1.0 or newer**.

## Tools

| Tool | What it does |
|---|---|
| `obs_rust_status` | Recording state (`recording`, `paused`, `duration_ms`, `bytes`) + live stats (`fps`, `render_ms`, `skipped`) |
| `obs_rust_record` | `action` = `start` / `stop` / `toggle` / `pause` a recording; `stream` = `start` / `stop` / `toggle` / `state`; `replay` = `save` (save replay) / `state` / `start` / `stop` / `toggle` / `last` |
| `obs_rust_sources` | Scenes/sources list and PipeWire screen-capture settings (auto-detected if `source` is omitted) |
| `obs_rust_studio` | `doctor` (read-only JSON diagnostics), `repair` (reconnect stale portal + fit canvas + open picker), `chapter` (live marker), `scene` (list/switch), `presets` (list encoder presets), `apply_profile` (apply preset via `obs-rust apply-profile`, optional `preset` and `dry_run`) |
| `obs_rust_window` | `open` / `close` / `move` / instant `size` (`small`/`medium`/`large`/`full`/`+`/`-`) / `zoom` (`+`/`-`/`0`) / `hud` (launch `obs-studio-hud` detached) |
| `obs_rust_clip` | `list` / `probe` / GPU VAAPI `remux`, `web` (1080p H.264), `vertical` (9:16), `blur` (`x:y:w:h`), `sheet` (contact sheet QA), `autocut` (RETAKE removal), `trim` (start/end), `bundle` (web + sheet + chapters.md), `captions` (whisper.cpp SRT, optional `burn` and `model`) |

Encoder presets accepted by `obs_rust_studio` `apply_profile`:
`vaapi-hevc`, `vaapi-h264`, `nvenc`, `x264-1080` (default), `x264-1440`
(desktop/demo 1440p capture). The profile is written only while OBS is stopped;
`dry_run` reports the plan without writing.

## Requirements

- Hermes Agent **v1.1.0+** (Python plugin SDK `hermes_sdk`).
- OBS-Studio-Rust with obs-websocket v5 enabled (auth stays on; localhost only).
- The Rust `obs-ws` binary in `~/.local/bin/obs-ws` (built from `cli/` in
  https://github.com/MCPVOT/obs-rust-omarchy), or set `OBS_WS_BIN`.
  The Rust CLI reads the websocket password from your local OBS plugin config; this plugin
  never sees, stores or logs it.
- The `obs-rust` launcher in `~/.local/bin/obs-rust` for `apply_profile` (or set
  `OBS_RUST_BIN`).
- Optional: `obs-studio-hud` in `~/.local/bin/` for `obs_rust_window` `hud` (or set
  `OBS_HUD_BIN`), and `obs-clip` for the clip tools (or set `OBS_CLIP_BIN`).
- Linux desktop session (`XDG_RUNTIME_DIR`, Wayland/Hyprland optional for window helpers).

## Install (from the catalog or a git URL)

    hermes plugins install obs-rust            # once listed in plugin-catalog
    hermes plugins install MCPVOT/obs-rust-omarchy --subdir hermes-plugin --force --enable

Validate locally with `hermes plugins validate hermes-plugin --require-sdk --install-deps`.
No self-updating code: the plugin is pinned by commit SHA in the Hermes plugin catalog.

## Disclosure

- **Local-only:** this plugin spawns local binaries (`obs-ws`, `obs-rust`, `obs-clip`,
  `obs-open`/`obs-close`/`obs-move`/`obs-size`/`obs-zoom`, `obs-studio-hud`).
- It talks only to the **localhost** obs-websocket (v5) through those CLIs.
- It **never reads, stores or transmits the obs-websocket password** (the Rust CLI reads it
  from the local OBS plugin config).
- **No network calls, no telemetry.** No data leaves the machine.
- `obs_rust_studio` `apply_profile` writes the active OBS profile (`basic.ini`,
  `recordEncoder.json`) with backups first, and refuses while OBS is running.

Licence: MIT — https://github.com/MCPVOT/obs-rust-omarchy (docs/theme: CC BY-SA 4.0).
