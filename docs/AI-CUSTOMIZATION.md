# Customizing obs-rust-omarchy with an AI agent

This repository is intentionally **hardware-neutral and public**. Personal monitor names,
home paths, thermal limits, whisper paths, and private demo presets live locally in
`~/.config/obs-rust-omarchy/config.toml` — never in git. Everything is built and run locally:
no hosted server, no HTTP server, no listening companion ports.

Any coding agent (Hermes, Claude Code, Codex, OpenCode — any model works; DeepSeek V4.1 Flash
1214 is a fast, low-cost default) can tailor this setup to your machine in three
deterministic steps.

## Step 1 — Probe the host (read-only)

Run the Rust diagnostic command:

```bash
obs-ws doctor
```

`doctor` is strictly **read-only** — it never restarts a service or edits a file. It returns
compact JSON covering:
- OBS-Studio-Rust obs-websocket connectivity, version, and recording state
- Captured scenes and PipeWire capture source dimensions (`0×0` means the portal needs a Share pick)
- Stale-portal detection (`portal_stale_after_pipewire_restart`) and OBS window state
- Encoder readiness (GPU/VA-API/available encoders) and `disk_free_gb` / `disk_low`
- Detected Hyprland monitors (names, sizes, transforms, active workspaces)
- Resolved config and XDG state paths (zero secrets printed; auth config is reduced to
  `server_enabled`/`auth_required`/`password_set` and input settings redact secret keys)

Pair it with a quick GPU probe if configuring encoders for the first time:

```bash
lspci | grep -iE 'vga|3d|display'
vainfo 2>/dev/null | grep -iE 'VAProfile(HEVC|H264|AV1)' | head -12
```

`obs-ws selftest` (CLI) is the second read-only probe: a JSON scorecard for
`obs-rust setup --dry-run`, the 2-tool MCP byte budget, `obs-clip list`, disk space and zero
HUD listening sockets.

## Step 2 — Generate `~/.config/obs-rust-omarchy/config.toml` + encoder profile

1. Copy `config.example.toml` to `~/.config/obs-rust-omarchy/config.toml` and fill only the
   overrides you want (everything else auto-detects). Optional keys include `left_monitor` /
   `right_monitor`, `capture_source`, `appimage`, `videos_dir`, `thermal_guard_c`
   (enforced by `obs-clip` before heavy VAAPI encodes), and `whisper_bin` / `whisper_model`.
2. Choose the encoder preset that matches your GPU:

| GPU vendor | OBS `RecEncoder` | Key `recordEncoder.json` settings |
|---|---|---|
| **AMD** (RDNA/VCN, VAAPI) | `hevc_ffmpeg_vaapi_tex` (or `ffmpeg_vaapi_tex`) | **`"profile": 2` (integer — HEVC Main10)**, `rate_control: "CQP"`, `qp: 20`, `keyint_sec: 2`, `bframes: 0`; `[Video] ColorFormat=P010` (`apply-profile` sets it); HEVC Main-10 playback requires a 10-bit-capable decoder; `obs-clip web` export re-encodes to H.264 8-bit for publishing |
| **Intel** (QSV / VAAPI) | `hevc_ffmpeg_vaapi_tex` or `ffmpeg_vaapi_tex` | Check `vainfo`; verify profile id with a 5 s clip |
| **NVIDIA** (NVENC) | `jim_nvenc` / `obs_nvenc_hevc_tex` | `rate_control: "CBR"`, preset `p5`, 2 s keyint |
| **No HW encoder** | `obs_x264` (last resort) | Lower resolution/fps to stay thermally safe |

3. Copy `themes/CyanHUD.ovt` into `~/.config/obs-studio-rust/themes/` (or ask your agent to
   derive a new `.ovt` variant using another accent colour — never override `--toggle_border`
   or `--toggle_handle`, and avoid pure `#ffffff`). Copy the profile with
   `cp -r "profiles/HUD Game" ~/.config/obs-studio-rust/basic/profiles/`, or let Rust write a
   preset while OBS is closed:
   ```bash
   obs-rust apply-profile --preset x264-1080     # gameplay-safe default; or x264-1440 (desktop/demo), vaapi-hevc/vaapi-h264/nvenc; add --dry-run first
   ```
   `apply-profile` updates `basic.ini` + `recordEncoder.json` in the active profile (from
   `user.ini` `ProfileDir`), backs up existing files to `*.bak-<unix_ts>`, writes atomically,
   and refuses while OBS is running (`--dry-run` reports `obs_running` without failing).
4. Build the 100% Rust CLI (`cargo build --release --manifest-path cli/Cargo.toml`, install
   the 10 binaries to `~/.local/bin/`), then run `obs-rust setup` (idempotent; `--dry-run`
   prints the plan as JSON). `setup` manages five targets: `config.toml` (only when
   absent), `~/.config/systemd/user/obs.slice`, the portal drop-in
   `~/.config/systemd/user/xdg-desktop-portal-hyprland.service.d/10-pipewire-partof.conf`,
   `~/.local/share/applications/obs-studio-hud.desktop`, and `user.ini` `[Appearance]
   AutoReload=true` (patched in place, never duplicated, so theme edits apply live), then
   runs `systemctl --user daemon-reload` best-effort. Theme, profile and `hypr/obs.lua` are
   copied separately while OBS is closed.
5. Optional: install the Omarchy bar widget (`omarchy-plugin/mcpvot.obs-rust/`, or
   `omarchy plugin add https://github.com/MCPVOT/omarchy-obs-rust.git`) and Hermes plugin
   (`hermes-plugin/`), and build the native Studio HUD (Tauri v2, zero Node/npm, needs
   `webkit2gtk-4.1`):
   ```bash
   cargo build --release --manifest-path studio-app/Cargo.toml
   install -m755 studio-app/target/release/obs-studio-hud ~/.local/bin/
   ```
6. Optional local captions: install `whisper.cpp` and a `ggml-*.bin` model, then set
   `whisper_bin` / `whisper_model` in `config.toml` (or `OBS_WHISPER_BIN` / `OBS_WHISPER_MODEL`);
   the Studio HUD shows a `WHISPER READY` pill when both resolve.

## Step 3 — Verify with real evidence

Never trust a blind config write. Ask the agent to verify all seven:

1. `obs-ws doctor` → OBS reachable, capture source non-zero (e.g. `2560x1440` or `1920x1080`),
   portal not stale. If `0×0` or stale, run `obs-ws repair` (doctor itself never repairs) and
   click **Open Selector → Outputs → monitor → Share → OK**.
2. `obs-ws selftest` → JSON scorecard all `ok` (setup dry-run, 2-tool MCP, clip list, disk,
   zero HUD listening sockets).
3. Record a 5-second test clip (`obs-rec`, wait 5 s, `obs-rec`), then run:
   ```bash
   ffprobe -v error -show_entries format=duration,size,bit_rate:stream=codec_name,width,height,avg_frame_rate,profile -of default=nw=1 <clip.mkv>
   ```
4. `obs-ws req GetStats` → check `activeFps` matches target and `skippedFrames` is low.
5. Post-production smoke test: `obs-clip probe <clip.mkv>` and `obs-clip bundle <clip.mkv>` →
   confirm the web MP4, contact sheet and `chapters.md` are emitted (thermal check may
   refuse if the package is near `thermal_guard_c`; the HUD's VIEW SHEET lightbox previews
   the sheet and OPEN OUTPUT opens the file via `open_path`).
6. `ss -tlnp` → no listener owned by `obs-studio-hud` or the CLI helpers (only OBS's own
   loopback obs-websocket on `127.0.0.1:4455`).
7. `omarchy plugin validate ~/.config/omarchy/plugins/mcpvot.obs-rust` (on Omarchy).

## Example prompts to give your agent

- *"Run `obs-ws doctor` (read-only) and `obs-ws selftest`, detect my GPU and monitors, write `~/.config/obs-rust-omarchy/config.toml`, pick the right encoder preset (`x264-1080` gameplay default, `x264-1440` desktop/demo on a quiet machine, or `vaapi-hevc` for a free iGPU), run `obs-rust apply-profile --dry-run` then `obs-rust apply-profile --preset x264-1080` with OBS closed, then `obs-rust setup --dry-run` and `obs-rust setup`, and verify with a 5 s clip."*
- *"Create an amber-gold variant of `themes/CyanHUD.ovt` called `AmberHUD.ovt`, apply it while OBS is closed, check the OBS log for theme errors, and screenshot the window."*
- *"Set up a clean product-demo recording workflow with two OBS scenes (`Demo-Full` and `Demo-Zoom`), live chapter markers (stored in `active-chapters.json` and finalized to `<stem>.chapters.json`), and `obs-clip bundle` + local whisper.cpp `captions` for the final export."*
- *"Connect `obs-ws mcp` (2 tools: `obs_ctl`, `obs_help`) to my agent and prove the full loop: doctor → repair → mute check (`audio`) → record → chapters → bundle."*
