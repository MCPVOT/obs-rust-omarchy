# Workflows — operating OBS-Studio-Rust (Cyan HUD)

## A. First-time install (fresh Omarchy machine)

1. `~/Applications/OBS-Studio-Rust-1.1.3-beta.20261230.AppImage` (obs-rust/obs-studio release).
   Override the path with the `OBS_APPIMAGE` env var or `appimage = "~/..."` in
   `config.toml` (a leading `~/` is expanded via `$HOME`; the newest AppImage in
   `~/Applications` is the fallback).
2. Build and install the 100% Rust CLI (10 binaries, zero shell scripts):
   ```bash
   cargo build --release --manifest-path cli/Cargo.toml
   install -m755 cli/target/release/{obs-rust,obs-ws,obs-rec,obs-open,obs-close,obs-move,obs-size,obs-zoom,obs-clip,obs-leaderboard} ~/.local/bin/
   ```
3. Install the portable assets idempotently:
   ```bash
   obs-rust setup            # --dry-run prints the plan as JSON
   ```
   `setup` writes exactly four files — `~/.config/obs-rust-omarchy/config.toml` (created
   only when absent, never overwritten), `~/.config/systemd/user/obs.slice`, the portal
   drop-in `~/.config/systemd/user/xdg-desktop-portal-hyprland.service.d/10-pipewire-partof.conf`
   and `~/.local/share/applications/obs-studio-hud.desktop` — then runs
   `systemctl --user daemon-reload` best-effort and prints a compact JSON summary
   (`installed`, `skipped`, `portal_dropin_active`, `hud_binary_present`, `mcp_ready`).
4. Copy the OBS-side and desktop assets separately (OBS must be closed while editing its
   config):
   ```bash
   install -Dm644 themes/CyanHUD.ovt ~/.config/obs-studio-rust/themes/CyanHUD.ovt
   cp -r "profiles/HUD Game" ~/.config/obs-studio-rust/basic/profiles/
   cp hypr/obs.lua ~/.config/hypr/obs.lua   # require("obs") from hyprland.lua
   ```
   Prefer a generated encoder preset over copying the profile? Run
   `obs-rust apply-profile --preset vaapi-hevc` (or `vaapi-h264` / `nvenc`) while OBS is
   closed — it writes `basic.ini` + `recordEncoder.json` into the active profile, backs up
   existing files to `*.bak-<unix_ts>` and refuses while OBS is running (`--dry-run` reports
   `obs_running` without writing).
5. `user.ini`: `FirstRun=false`, `[Basic] Profile=HUD Game`,
   `[Appearance] Theme=com.obsproject.Yami.CyanHUD`, `[BasicWindow] ConfirmOnExit=false`;
   obs-websocket `server_enabled: true` (keep auth, loopback only).
6. Optional native Studio HUD (Tauri v2, zero Node/npm, requires `webkit2gtk-4.1`):
   ```bash
   cargo build --release --manifest-path studio-app/Cargo.toml
   install -m755 studio-app/target/release/obs-studio-hud ~/.local/bin/
   install -Dm644 desktop/obs-studio-hud.desktop ~/.local/share/applications/obs-studio-hud.desktop
   ```
7. Launch with `obs-open`; add the capture source once via portal (see B).
8. Verify: `obs-ws doctor` (read-only JSON), `obs-ws selftest` (JSON scorecard: setup dry-run,
   2-tool MCP, `obs-clip list`, disk, zero HUD sockets), `obs-ws list` → transform matches
   monitor, `ffprobe` a 10 s clip, `ss -tlnp` shows no companion listener.

## B. Capture / preview lost (black preview `0×0`)

1. `obs-ws doctor` — **read-only**: checks OBS reachability, capture dimensions, whether
   `xdg-desktop-portal-hyprland` is stale after a PipeWire restart, GPU/encoders, paths and
   disk. It never restarts a service or edits a file. Both `doctor`'s `capture_probe` and
   `obs-ws settings` redact secret input keys such as `RestoreToken` and list them under
   `redacted_settings_keys` (never assume a raw token is printed).
2. Quickest fix: `obs-ws repair` (or HUD `REPAIR PORTAL + PICK DISPLAY` / `FIX PREVIEW`,
   `obs_ctl {op:"repair"}`, or the bar widget's middle click) — restarts ONLY a stale portal
   (never touches audio/mic), fits the capture source to canvas (`OBS_BOUNDS_SCALE_INNER`),
   opens the Properties dialog and focuses OBS. If OBS is offline, `repair` still reconnects a
   stale portal before reporting OBS offline (`Portal reconnected; click LAUNCH OBS to pick
   your display`).
3. **Open Selector → picker → Outputs tab → click the display thumbnail → press Share
   (bottom-right) → OK.** (A single click only selects; Share confirms.)
4. Verify: `obs-ws doctor` shows non-zero capture dimensions; `obs-ws preview` saves a PNG;
   the native `obs-studio-hud` shows the live preview.
5. Permanent fix after a PipeWire restart: install the portal drop-in from `systemd/`
   (`PartOf=pipewire.service`), already done by `obs-rust setup`.

## C. Record a game / demo stint

1. Start the game or demo scene (`obs-ws scene "Demo"`).
2. `SUPER+ALT+O` (or Omarchy bar widget `○ OBS` → `● REC`, or native HUD `R`). Toast confirms.
   Every record start/stop path (`record_action_with`: `obs-rec`, `obs-ws`, MCP, HUD) writes
   `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rec.state`, which the bar widget
   watches, so the widget stays in sync across surfaces. Enable Demo DND with
   `obs-rec --demo`, `[demo] dnd_on_record = true`, or the HUD **DEMO DND** checkbox — the
   shared `demo-dnd.active` marker ensures stop restores DND only if demo armed it, so
   user-enabled DND is never clobbered. `StartRecord` is refused when `disk_low` is true
   (under 10 GiB free in `videos_dir`) unless explicitly forced (`--force` / `force: true`).
3. During the take: `obs-ws chapter "Intro"` / `obs-ws chapter "RETAKE — clean pass"` (HUD
   `+ CHAPTER` / `MARK RETAKE`), optional `obs-ws req GetStats` (FPS, render ms, skipped).
   Live markers accumulate in `<state_dir>/active-chapters.json`; on stop they are finalized
   to `<stem>.chapters.json` next to the recording. `obs-ws mute [input] [--on|--off]` (or the
   HUD Audio Mixer buttons) toggles an input mute live.
4. Stop with `SUPER+ALT+O`. File: `~/Videos/OBS-Rust/<ts>.mkv` (+ `.chapters.json` sidecar).
5. One-command publish: `obs-clip bundle <clip.mkv>` — drop RETAKE takes, export 1080p
   H.264 MP4 + contact sheet + rebased `chapters.md`. Add local subtitles with
   `obs-clip captions <clip.mkv>` (or `--burn`); `captions` is always thermally gated
   before local whisper starts, with or without `--burn`. In the HUD, the last-output bar offers
   **VIEW SHEET** (contact-sheet QA lightbox, `Esc` closes) and **OPEN OUTPUT** (`open_path`).

## D. Tune things (no rebuild)

| What | How |
|---|---|
| UI text size | `SUPER+ALT+=` / `-` / `0` (`obs-zoom`, restarts OBS ≈10 s; blocked while recording) |
| Encoder preset | `obs-rust apply-profile --preset vaapi-hevc\|vaapi-h264\|nvenc` (OBS closed; backs up; `--dry-run` first) |
| OBS window size | `obs-size small\|medium\|large\|full\|+\|-` (instant, transform-aware) |
| Studio HUD size | preview `S / M / L / WIDE`, HUD zoom `+ / - / 0` |
| Recording bitrate | `obs-rust apply-profile` or edit `profiles/HUD Game/recordEncoder.json` → restart OBS |
| Audio mute | `obs-ws mute` (list) / `obs-ws mute Mic/Aux --on` (or HUD Audio Mixer) |
| Move OBS screen | `SUPER+ALT+M` (`obs-move`, left↔right, centred) |
| Close / focus / launch | `SUPER+ALT+SHIFT+O` / `SUPER+ALT+K` / `obs-open` |
| Privacy redaction | `obs-clip blur <clip.mkv> x:y:w:h` (or HUD `BLUR` drawer) |
| 9:16 social clip | `obs-clip vertical <clip.mkv>` |
| Subtitles | `obs-clip captions <clip.mkv> [--burn]` (local whisper.cpp; always thermal-gated before whisper) |
| Auto-stop guard | optional `max_minutes` on record (HUD **AUTO-STOP** `Off / 15m / 30m / 60m`) |
| Disk guard | `< 10 GiB` free on `videos_dir` sets `disk_low` and refuses `StartRecord` unless `--force` |
| WebSocket addr | `OBS_WS_HOST` / `OBS_WS_PORT` env > `config.toml` `ws_host` / `ws_port` > OBS `config.json` `server_port` > `127.0.0.1:4455` |
| AppImage path | `OBS_APPIMAGE` env > `appimage = "~/..."` in `config.toml` (`~/` expanded via `$HOME`) > newest in `~/Applications` |
| Audio crackle | PipeWire quantum 2048 drop-in → restart PipeWire, then re-pick the display (B) |

## E. Agent workflows

Use `docs/AGENT-WORKFLOWS.md` for MCP/computer-use flows and `docs/AGENT_TEMPLATES.md` for
paste-ready tasks. Every PR must attach evidence; the leaderboard
(`obs-leaderboard --write`) scores by value, spam scores 0.

## F. Publish / update

- Repo: `git push origin main` (MCPVOT identity `mcpvot@users.noreply.github.com`).
- Skill: after editing `skills/obs-rust-omarchy/SKILL.md`, sync it to your Hermes profile
  skills directories.
- Hermes plugin: `hermes-plugin/` → `~/.hermes/plugins/obs-rust/` (or per-profile
  `plugins/obs-rust/`).
- Omarchy plugin: `omarchy-plugin/mcpvot.obs-rust/` → `~/.config/omarchy/plugins/`;
  `omarchy plugin validate …`, `omarchy agent look plugin …`,
  `omarchy bar put mcpvot.obs-rust --section right`.
- Upstream PRs (high-value only): `CyanHUD.ovt` theme variant; VAAPI `profile` int bug;
  live FontScale apply — see `docs/ROADMAP.md`.
