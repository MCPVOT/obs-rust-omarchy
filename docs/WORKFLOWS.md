# Workflows — operating OBS-Studio-Rust (Cyan HUD)

## A. First-time install (fresh Omarchy machine)

1. `~/Applications/OBS-Studio-Rust-1.1.3-beta.20261230.AppImage` (obs-rust/obs-studio release).
2. Build and install the 100% Rust CLI (10 binaries, zero shell scripts):
   ```bash
   cargo build --release --manifest-path cli/Cargo.toml
   install -m755 cli/target/release/{obs-rust,obs-ws,obs-rec,obs-open,obs-close,obs-move,obs-size,obs-zoom,obs-clip,obs-leaderboard} ~/.local/bin/
   ```
3. Install repo assets idempotently (theme, `HUD Game` profile, `obs.slice`, portal drop-in,
   Hyprland float rule, config template):
   ```bash
   obs-rust setup            # --dry-run prints the plan as JSON
   systemctl --user daemon-reload
   ```
4. `user.ini`: `FirstRun=false`, `[Basic] Profile=HUD Game`,
   `[Appearance] Theme=com.obsproject.Yami.CyanHUD`, `[BasicWindow] ConfirmOnExit=false`;
   obs-websocket `server_enabled: true` (keep auth, loopback only).
5. Optional native Studio HUD (Tauri v2, zero Node/npm, requires `webkit2gtk-4.1`):
   ```bash
   cargo build --release --manifest-path studio-app/Cargo.toml
   install -m755 studio-app/target/release/obs-studio-hud ~/.local/bin/
   install -Dm644 desktop/obs-studio-hud.desktop ~/.local/share/applications/obs-studio-hud.desktop
   ```
6. Launch with `obs-open`; add the capture source once via portal (see B).
7. Verify: `obs-ws doctor`, `obs-ws list` → transform matches monitor, `ffprobe` a 10 s clip,
   `ss -tlnp` shows no companion listener.

## B. Capture / preview lost (black preview `0×0`)

1. `obs-ws doctor` → checks OBS reachability, capture dimensions and whether
   `xdg-desktop-portal-hyprland` is stale after a PipeWire restart.
2. Quickest fix: `obs-ws repair` — restarts ONLY a stale portal (never touches audio/mic),
   fits the capture source to canvas (`OBS_BOUNDS_SCALE_INNER`), opens the Properties dialog
   and focuses OBS.
3. **Open Selector → picker → Outputs tab → click the display thumbnail → press Share
   (bottom-right) → OK.** (A single click only selects; Share confirms.)
4. Verify: `obs-ws doctor` shows non-zero capture dimensions; `obs-ws preview` saves a PNG;
   the native `obs-studio-hud` shows the live preview.
5. Permanent fix after a PipeWire restart: install the portal drop-in from `systemd/`
   (`PartOf=pipewire.service`), already done by `obs-rust setup`.

## C. Record a game / demo stint

1. Start the game or demo scene (`obs-ws scene "Demo"`).
2. `SUPER+ALT+O` (or Omarchy bar widget `○ OBS` → `● REC`, or native HUD `R`). Toast confirms.
3. During the take: `obs-ws chapter "Intro"` / `obs-ws chapter "RETAKE — clean pass"` (HUD
   `+ CHAPTER` / `MARK RETAKE`), optional `obs-ws req GetStats` (FPS, render ms, skipped).
4. Stop with `SUPER+ALT+O`. File: `~/Videos/OBS-Rust/<ts>.mkv` (+ `.chapters.json` sidecar).
5. One-command publish: `obs-clip bundle <clip.mkv>` — drop RETAKE takes, export 1080p
   H.264 MP4 + contact sheet + rebased `chapters.md`. Add local subtitles with
   `obs-clip captions <clip.mkv>` (or `--burn`).

## D. Tune things (no rebuild)

| What | How |
|---|---|
| UI text size | `SUPER+ALT+=` / `-` / `0` (`obs-zoom`, restarts OBS ≈10 s) |
| OBS window size | `obs-size small\|medium\|large\|full\|+\|-` (instant, transform-aware) |
| Studio HUD size | preview `S / M / L / WIDE`, HUD zoom `+ / - / 0` |
| Recording bitrate | edit `profiles/HUD Game/recordEncoder.json` → restart OBS |
| Move OBS screen | `SUPER+ALT+M` (`obs-move`, left↔right, centred) |
| Close / focus / launch | `SUPER+ALT+SHIFT+O` / `SUPER+ALT+K` / `obs-open` |
| Privacy redaction | `obs-clip blur <clip.mkv> x:y:w:h` |
| 9:16 social clip | `obs-clip vertical <clip.mkv>` |
| Subtitles | `obs-clip captions <clip.mkv> [--burn]` (local whisper.cpp) |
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
