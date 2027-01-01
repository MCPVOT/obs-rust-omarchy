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

It returns compact JSON covering:
- OBS-Studio-Rust obs-websocket connectivity, version, and recording state
- Captured scenes and PipeWire capture source dimensions (`0×0` means the portal needs a Share pick)
- Stale-portal detection (`portal_stale_after_pipewire_restart`) and OBS window state
- Detected Hyprland monitors (names, sizes, transforms, active workspaces)
- Resolved config and XDG state paths (zero secrets printed)

Pair it with a quick GPU probe if configuring encoders for the first time:

```bash
lspci | grep -iE 'vga|3d|display'
vainfo 2>/dev/null | grep -iE 'VAProfile(HEVC|H264|AV1)' | head -12
```

## Step 2 — Generate `~/.config/obs-rust-omarchy/config.toml` + encoder profile

1. Copy `config.example.toml` to `~/.config/obs-rust-omarchy/config.toml` and fill only the
   overrides you want (everything else auto-detects).
2. Choose the encoder preset that matches your GPU:

| GPU vendor | OBS `RecEncoder` | Key `recordEncoder.json` settings |
|---|---|---|
| **AMD** (RDNA/VCN, VAAPI) | `hevc_ffmpeg_vaapi_tex` (or `ffmpeg_vaapi_tex`) | **`"profile": 1` (integer — HEVC Main)**, `rate_control: "CBR"`, `bitrate: 30000–40000`, `keyint_sec: 2`, `bframes: 0` |
| **Intel** (QSV / VAAPI) | `hevc_ffmpeg_vaapi_tex` or `ffmpeg_vaapi_tex` | Check `vainfo`; verify profile id with a 5 s clip |
| **NVIDIA** (NVENC) | `jim_nvenc` / `obs_nvenc_hevc_tex` | `rate_control: "CBR"`, preset `p5`, 2 s keyint |
| **No HW encoder** | `obs_x264` (last resort) | Lower resolution/fps to stay thermally safe |

3. Copy `themes/CyanHUD.ovt` into `~/.config/obs-studio-rust/themes/` (or ask your agent to
   derive a new `.ovt` variant using another accent colour — never override `--toggle_border`
   or `--toggle_handle`, and avoid pure `#ffffff`).
4. Build the 100% Rust CLI (`cargo build --release --manifest-path cli/Cargo.toml`, install
   the 10 binaries to `~/.local/bin/`), then run `obs-rust setup` (idempotent; `--dry-run`
   prints the plan as JSON) to install the theme, profile, `obs.slice`, portal drop-in
   (`PartOf=pipewire.service`), Hyprland float rule, desktop entry and config template.
   `systemctl --user daemon-reload` afterwards.
5. Optional: install the Omarchy bar widget (`omarchy-plugin/mcpvot.obs-rust/`) and Hermes
   plugin (`hermes-plugin/`), and build the native Studio HUD (Tauri v2, zero Node/npm, needs
   `webkit2gtk-4.1`):
   ```bash
   cargo build --release --manifest-path studio-app/Cargo.toml
   install -m755 studio-app/target/release/obs-studio-hud ~/.local/bin/
   ```
6. Optional local captions: install `whisper.cpp` and a `ggml-*.bin` model, then set
   `whisper_bin` / `whisper_model` in `config.toml` (or `OBS_WHISPER_BIN` / `OBS_WHISPER_MODEL`);
   the Studio HUD shows a `WHISPER READY` pill when both resolve.

## Step 3 — Verify with real evidence

Never trust a blind config write. Ask the agent to verify all six:

1. `obs-ws doctor` → OBS reachable, capture source non-zero (e.g. `2560x1440` or `1920x1080`),
   portal not stale. If `0×0`, run `obs-ws repair` and click **Open Selector → Outputs →
   monitor → Share → OK**.
2. Record a 5-second test clip (`obs-rec`, wait 5 s, `obs-rec`), then run:
   ```bash
   ffprobe -v error -show_entries format=duration,size,bit_rate:stream=codec_name,width,height,avg_frame_rate,profile -of default=nw=1 <clip.mkv>
   ```
3. `obs-ws req GetStats` → check `activeFps` matches target and `skippedFrames` is low.
4. Post-production smoke test: `obs-clip probe <clip.mkv>` and `obs-clip bundle <clip.mkv>` →
   confirm the web MP4, contact sheet and `chapters.md` are emitted (thermal check may
   refuse if the package is near `thermal_guard_c`).
5. `ss -tlnp` → no listener owned by `obs-studio-hud` or the CLI helpers (only OBS's own
   loopback obs-websocket on `127.0.0.1:4455`).
6. `omarchy plugin validate ~/.config/omarchy/plugins/mcpvot.obs-rust` (on Omarchy).

## Example prompts to give your agent

- *"Run `obs-ws doctor`, detect my GPU and monitors, write `~/.config/obs-rust-omarchy/config.toml`, pick the right hardware encoder preset, run `obs-rust setup --dry-run` then `obs-rust setup`, and verify with a 5 s clip."*
- *"Create an amber-gold variant of `themes/CyanHUD.ovt` called `AmberHUD.ovt`, apply it while OBS is closed, check the OBS log for theme errors, and screenshot the window."*
- *"Set up a clean product-demo recording workflow with two OBS scenes (`Demo-Full` and `Demo-Zoom`), live chapter markers, and `obs-clip bundle` + local whisper.cpp `captions` for the final export."*
- *"Connect `obs-ws mcp` (2 tools: `obs_ctl`, `obs_help`) to my agent and prove the full loop: doctor → repair → record → chapters → bundle."*
