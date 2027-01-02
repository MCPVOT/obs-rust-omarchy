# Skill & automation ownership map

How the public **obs-rust-omarchy** skill and tooling compose with Omarchy and Hermes
without leaking machine-local config into git.

## Public vs. local boundary

| Layer | Lives in | Purpose |
|---|---|---|
| **Public repo** (`obs-rust-omarchy`) | Git (MIT / CC BY-SA 4.0) | Hardware-neutral Rust CLI (`cli/`), Cyan HUD theme, encoder presets, Omarchy bar widget (`omarchy-plugin/mcpvot.obs-rust/`), Hermes plugin & skill, AI customization guides |
| **User config** (`~/.config/obs-rust-omarchy/config.toml`) | Local only (untracked) | Machine monitors, preferred capture source, AppImage path, output directory, thermal cap (`thermal_guard_c`, enforced by `obs-clip`), whisper binary/model, custom studio presets |
| **Runtime state** (`${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/`) | Local only (untracked) | `obs-rec.state` (watched by the Omarchy bar widget; written on every successful record start/stop via `record_action_with` — `obs-rec`, `obs-ws`, HUD and MCP all sync it; failed starts never write `rec`), `active-chapters.json` (live markers while recording, finalized on stop), `obs-rust.log`, `obs-preview.png` |
| **OBS secrets** (`~/.config/obs-studio-rust/plugin_config/obs-websocket/config.json`) | Local only (0600) | Localhost obs-websocket password — read only by the local Rust CLI, never logged or printed (`doctor` reports `password_set` only; input settings redact secret keys) |

## Skill responsibilities

| Skill / surface | Owns |
|---|---|
| `skills/obs-rust-omarchy/SKILL.md` | Canonical public skill: install, `obs-ws doctor`, `obs-ws repair`, `obs-ws mute`, `obs-ws selftest`, `obs-rust apply-profile`, `config.toml` customization, Cyan HUD theme, GPU encoder selection (VAAPI/NVENC/QSV/x264), Wayland ScreenCast portal recovery, live chapter/demo studio workflows |
| `hermes-plugin/` (`obs-rust`) | Thin Hermes tool shim over the Rust CLI (`obs_rust_status`, `obs_rust_record`, `obs_rust_sources`, `obs_rust_studio`, `obs_rust_window` incl. `hud`, `obs_rust_clip` incl. captions `model`) |
| `studio-app/` + `studio/index.html` | Optional zero-Node, zero-server Tauri v2 native Studio HUD (`obs-studio-hud`, in-process IPC, zero listening ports): preview, Audio Mixer, Disk guard, profile/encoder badge + `profile_preset` + FIX ENCODER, inline TRIM/BLUR drawers, Contact-Sheet lightbox, OPEN OUTPUT, Demo DND, offline repair, live zoom while recording |
| `omarchy-plugin/mcpvot.obs-rust/` | Zero-timer Quickshell bar widget (`○ OBS` / `● REC`) watching `obs-rec.state` (packaged & installable via `omarchy plugin add`) |
| `docs/AI-CUSTOMIZATION.md` | Step-by-step instructions so any coding agent can tailor this setup to a user's GPU, monitors, and recording workflow |
| `docs/STUDIO-WORKFLOW.md` | Product/demo video showcase and VAAPI post-processing pipeline (chapters, privacy mode, remux, multi-format export, captions) |

## Cross-agent workflow pattern

For teams or multi-profile Hermes setups running a builder + reviewer split:

- **Builder agent** owns `cli/` (Rust code, tests, clippy, local binary install) and runs live probes.
- **Reviewer / hygiene agent** audits diffs for public-repo leaks (hardcoded usernames, paths, private project names, secrets), verifies `omarchy plugin validate` and CI gates, and checks recorded artifacts (`ffprobe` + keyframe contact sheets).
- Coordinate with explicit file-level ownership and commit with exact `git add <paths>` so agents sharing a checkout never collide.
