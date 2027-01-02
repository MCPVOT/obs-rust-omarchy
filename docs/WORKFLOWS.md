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
   `setup` installs/patches five targets — `~/.config/obs-rust-omarchy/config.toml` (created
   only when absent, never overwritten), `~/.config/systemd/user/obs.slice`, the portal
   drop-in `~/.config/systemd/user/xdg-desktop-portal-hyprland.service.d/10-pipewire-partof.conf`,
   `~/.local/share/applications/obs-studio-hud.desktop` and the existing/created OBS
   `~/.config/obs-studio-rust/user.ini` `[Appearance] AutoReload=true` (patched in place,
   never duplicated — enables live theme reload for `obs-zoom`) — then runs
   `systemctl --user daemon-reload` best-effort and prints a compact JSON summary
   (`installed`, `skipped`, `portal_dropin_active`, `hud_binary_present`, `mcp_ready`).
4. Copy the OBS-side and desktop assets separately (OBS must be closed while editing its
   config):
   ```bash
   install -Dm644 themes/CyanHUD.ovt ~/.config/obs-studio-rust/themes/CyanHUD.ovt
   cp -r "profiles/HUD Game" ~/.config/obs-studio-rust/basic/profiles/
   cp hypr/obs.lua ~/.config/hypr/obs.lua   # require("obs") from hyprland.lua
   ```
   The shipped theme carries `--font_base_value: 13;` inside `@OBSThemeVars`; `obs-zoom`
   upserts that line and OBS reloads it live when `[Appearance] AutoReload=true`. The
   `FontScale` slider (and legacy `obs-zoom --restart`) only affects themes that use
   `obsFontScale`, so the theme override outranks it.
   The repo profile ships a `/home/user/Videos/OBS-Rust` placeholder because **OBS does not
   expand `$HOME`** in output paths — replace it with your real absolute path (or let
   `obs-rust apply-profile` write it from `videos_dir`). The repo `HUD Game` profile ships
   the **`x264-1080` gameplay default** (CPU x264 veryfast CRF 18 high, `obs_x264`, NV12,
   1920×1080 output from a 2560×1440 base — see the iGPU-starvation note in
   `notes/pitfalls.md`) and enables the replay buffer in both `[AdvOut]` and `[SimpleOutput]`
   (`RecRB=true`, `RecRBTime=60`, `RecRBSize=1024`, `RecRBPrefix=Replay`). Prefer a generated
   encoder preset over copying the profile? Run
   `obs-rust apply-profile --preset x264-1080` (or `x264-1440` for desktop/demo capture on
   a quiet machine, `vaapi-hevc` / `vaapi-h264` / `nvenc`)
   while OBS is closed — it writes `basic.ini` + `recordEncoder.json` into the active
   profile, backs up existing files to `*.bak-<unix_ts>` and refuses while OBS is running
   (`--dry-run` reports `obs_running` without writing; a profile that already matches the
   preset is a semantic no-op). `--replay-buffer <sec>` overrides the replay lookback
   (default 60 s with `x264-1080`).
5. `user.ini`: `FirstRun=false`, `[Basic] Profile=HUD Game`, `ProfileDir=HUD_Game`
   (must match the folder name under `basic/profiles/`; if they disagree OBS silently
   creates a fresh default profile — see G), `[Appearance]
   Theme=com.obsproject.Yami.CyanHUD`, `AutoReload=true` (required for live theme reload;
   `obs-rust setup` ensures it), `[BasicWindow] ConfirmOnExit=false`;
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
   `xdg-desktop-portal-hyprland` is stale after a PipeWire restart, GPU/encoders
   (`encoders.profile_dir`, `record_encoder`, `record_format`), `record_dir` /
   `record_dir_ok`, `dnd`, paths and disk. It never restarts a service or edits a file.
   Both `doctor`'s `capture_probe` and `obs-ws settings` redact secret input keys such as
   `RestoreToken` and list them under `redacted_settings_keys` (never assume a raw token
   is printed).
2. Quickest fix: `obs-ws repair` (or HUD `REPAIR PORTAL + PICK DISPLAY` / `FIX PREVIEW`,
   `obs_ctl {op:"repair"}`, or the bar widget's middle click) — restarts ONLY a stale portal
   (never touches audio/mic), fits the capture source to canvas (`OBS_BOUNDS_SCALE_INNER`),
   opens the Properties dialog and focuses OBS. If OBS is offline, `repair` still reconnects a
   stale portal before reporting OBS offline (`Portal reconnected; click LAUNCH OBS to pick
   your display`).
3. **Open Selector → picker → Outputs tab → click the display thumbnail → press Share
   (bottom-right) → OK.** (A single click only selects; Share confirms.)
4. Verify: `obs-ws doctor` shows non-zero capture dimensions; `obs-ws preview` saves a PNG;
   the native `obs-studio-hud` shows the live preview. Also confirm `record_dir_ok: true`
   and the expected `record_encoder` (`obs_x264` for the shipped `x264-1080` gameplay
   default, `hevc_ffmpeg_vaapi_tex` for `vaapi-hevc`) — if not, the profile was reset (see G).
5. Permanent fix after a PipeWire restart: install the portal drop-in from `systemd/`
   (`PartOf=pipewire.service`), already done by `obs-rust setup`.

## C. Record a game / demo stint

1. Start the game or demo scene (`obs-ws scene "Demo"`).
2. `F1` (global start — fires even while the game has focus) or `SUPER+ALT+O` (toggle); or Omarchy bar widget `○ OBS` → `● REC`, or native HUD `R`. Toast confirms.
   Every record start/stop path (`record_action_with`: `obs-rec`, `obs-ws`, MCP, HUD) writes
   `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rec.state` on success only, which
   the bar widget watches, so the widget stays in sync across surfaces (a failed start leaves
   the file unchanged — never flips to `rec`). Enable Demo DND with
   `obs-rec --demo`, `[demo] dnd_on_record = true`, or the HUD **DEMO DND** checkbox — the
   CLI uses `omarchy-shell notifications setDnd on` first, then `makoctl`, then `dunstctl`
   (on Omarchy 4.6 `makoctl` is not installed; Quickshell is the notification daemon), and
   the shared `demo-dnd.active` marker ensures stop restores DND only if demo armed it, so
   user-enabled DND is never clobbered. `StartRecord` is refused when `disk_low` is true
   (under 10 GiB free in `videos_dir`) unless explicitly forced (`--force` / `force: true`).
3. During the take: `obs-ws chapter "Intro"` / `obs-ws chapter "RETAKE — clean pass"` (HUD
   `+ CHAPTER` / `MARK RETAKE`), optional `obs-ws req GetStats` (FPS, render ms, skipped),
   and `obs-ws pause` to reset app state. **Pause only works on the tuned profile**
   (`Mode=Advanced`, `RecFormat2=mkv` — `x264-1080` or VAAPI HEVC): with a default
   Simple/hybrid profile `ToggleRecordPause` reports success but `GetRecordStatus` stays
   `outputPaused=false` and `outputBytes` keeps growing — Wave 12 `obs-ws pause` errors in
   that case. Verify with `obs-ws req GetRecordStatus`. Live markers accumulate in
   `<state_dir>/active-chapters.json`; on stop they are finalized to `<stem>.chapters.json`
   next to the recording. `obs-ws mute [input] [--on|--off]` (or the HUD Audio Mixer
   buttons) toggles an input mute live. For gameplay recording use the `x264-1080` profile:
   with a game running, the iGPU hits its 85 W cap and VAAPI HEVC 1440p60 CQP 20 dropped
   58.0 % of frames (4421/7628), while x264 veryfast 1080p60 CRF 18 is safe (5.4× realtime
   headroom, 0 skipped frames in a 6 s test).
4. Stop with `F2` (global stop) or `SUPER+ALT+O` (toggle). File: `~/Videos/OBS-Rust/<ts>.mkv` (+ `.chapters.json` sidecar).
   The stop receipt now carries a **post-stop Take-QA** block `qa: {duration_ms, skipped_frames,
   total_frames, render_lag_pct, tctl_c}` sampled from `GetRecordStatus` + `GetStats` + thermal
   immediately before `StopRecord` (missing OBS fields stay `null`); the HUD last-output banner,
   the HUD stop toast and the `obs-rec` stop toast show the same summary (`10.2s · 0/600 frames
   skipped · 0.00% render lag · Tctl 48°C`).
   If files land in `~` instead, the profile was reset (see G) — `doctor` shows
   `record_dir_ok: false`.
5. One-command publish: `obs-clip bundle <clip.mkv>` — drop RETAKE takes, export 1080p
   H.264 MP4 + contact sheet + rebased `chapters.md`. Add local subtitles with
   `obs-clip captions <clip.mkv>` (or `--burn`); `captions` is always thermally gated
   before local whisper starts, with or without `--burn`. Instant share exports:
   `obs-clip gif <clip.mkv> --fps 15 --width 960 --start S --end E` (2-pass
   palettegen/paletteuse → `<stem>.gif`), `obs-clip web <clip.mkv> --max-mb 8`
   (size-capped 1080p H.264 bitrate from ffprobe duration:
   `((8*8192*0.92)/secs) - 192` kbps), and `--copy` on `gif`/`web` (explicit
   `wl-copy -t text/uri-list` of the output path). In the HUD, the last-output bar offers
   **VIEW SHEET** (contact-sheet QA lightbox, `Esc` closes), **VIEW CHAPTERS** (inline
   monospace `chapters.md` panel loaded via `get_chapters_md` — also opens automatically when a
   bundle/autocut receipt carries `chapters_md`), **COPY FILE** (`copy_path` — confined
   `wl-copy -t text/uri-list`, explicit only; enabled whenever an output path exists, incl.
   the stopped recording), **OPEN OUTPUT** (`open_path`) and the post-stop Take-QA summary.
   While a long bundle/clip runs, its clip row shows `clipping… OP · Ns` with elapsed seconds
   instead of a silent list.

## C2. Replay buffer & stream control

- `obs-ws replay start|stop|toggle|save|state|last` (JSON; default `state`):
  `state` → `{outputActive}` via `GetReplayBufferStatus` (obs-websocket v5 has no
  `GetReplayBufferState` request and no `outputBytes` on this reply), `save` → `SaveReplayBuffer`
  then `GetLastReplayBufferReplay` and prints `saved_path` (a short bounded poll covers OBS's
  async finalize), `last` → the last saved path.
  Saving writes `Replay <timestamp>.mkv` (or OBS's container) into the recording dir
  (`~/Videos/OBS-Rust`) using `RecRBPrefix=Replay`.
- **F3 = global replay save**: `hypr/obs.lua` (and the live `~/.config/hypr/bindings.lua`) bind
  F3 next to F1/F2 — `o.bind("F3", "OBS Rust: save replay buffer (global)", "obs-ws replay save")`
  — so it fires with any window focused (games never see F3). On a successful save `obs-ws`
  pops a `notify-send` toast containing the **filename only** (never the full path).
- **Replay autostart**: `config.example.toml` ships `[replay] auto_start = true`; `obs-rust`
  appends `--startreplaybuffer` at launch only when the active profile has `RecRB=true` **and**
  `auto_start` is on (and the user didn't pass the flag). `obs-rust --print` shows the final args.
  OBS-Studio-Rust accepts `--startreplaybuffer` (confirmed via `--help`); check live with
  `obs-open` then `obs-ws replay state`.
- The replay buffer must be enabled in the profile (`RecRB=true`, `RecRBTime`, `RecRBSize`,
  `RecRBPrefix` in **both** `[AdvOut]` and `[SimpleOutput]`) and OBS must be restarted after
  the profile change; `obs-rust apply-profile --preset x264-1080` writes the 60 s / 1024 MB
  defaults while OBS is closed. On a profile with `RecRB=false`, `obs-ws replay start`
  fails — report the requestStatus and enable the profile keys first.
- **Instant share**: `obs-clip replay-quick [--last 20 --max-mb 8 --copy]` runs the whole
  pipeline — replay save → trim the last N seconds → size-capped 1080p H.264 MP4
  (`<stem>-quick.mp4`, bitrate from `((max_mb*8192*0.92)/secs) - 192` kbps) → optional
  `--copy` (`wl-copy -t text/uri-list`) — and prints the final path in its JSON receipt
  (`output`/`path`). Thermal-gated like every heavy export.
- HUD: 1-click **SAVE REPLAY** next to RECORD calls the replay save path; it is disabled
  with a hint (`Replay buffer is off — start it with obs-ws replay start`) unless
  `get_state.replay.outputActive` is true.
- `obs-ws stream start|stop|toggle|state` (JSON; default `state` → `outputActive`,
  `outputReconnecting`, `outputTimecode`, `outputDuration`, `outputCongestion`,
  `outputBytes`, `outputSkippedFrames`, `outputTotalFrames`; start/stop/toggle return a
  short receipt). `get_state` carries `stream` and `replay` responseData snapshots.

## C3. Record an app demo (Hermes / CRM / browser)

Preset by content:

| You are recording… | Preset |
|---|---|
| a game (iGPU busy) | `x264-1080` (default) — CPU x264, 1920×1080 output from the 2560×1440 base |
| a desktop walkthrough, browser / CRM demo, Hermes/agent session | `x264-1440` — CPU x264 CRF 18 veryfast high, NV12, 2560×1440 output = base canvas (no rescale), no replay buffer |
| a quiet-iGPU take at 1440p60 | `vaapi-hevc` — VAAPI HEVC Main10 (integer profile 2), CQP 20, P010 |
| anything on an NVIDIA GPU | `nvenc` — NVENC CQP 18 |

1. Pre-flight: `sensors | grep Tctl` (cool machine, no game for a 1440p x264 take),
   `obs-ws doctor` (`disk_low: false`, `record_dir_ok: true`, expected encoder), DND on
   (`obs-rec --demo`, `[demo] dnd_on_record = true`, HUD **DEMO DND**, or
   `omarchy-shell notifications setDnd on`).
2. Switch preset when OBS is closed: `obs-rust apply-profile --preset x264-1440 --dry-run`
   → run for real → reopen OBS (`obs-open`). A matching profile is a semantic no-op.
3. Privacy: never record a screen showing tokens, passwords, or customer data — use a test
   profile / demo account, close secret windows, or redact with `obs-clip blur <clip.mkv>
   x:y:w:h`; confirm with the owner before recording their screen.
4. Start with **F1** (or HUD `R` / `obs-rec`), label sections with `obs-ws chapter "Intro"`,
   stop with **F2**.
5. `obs-clip probe <clip.mkv>` → `obs-clip web <clip.mkv>` (publishing 1080p H.264 MP4) or
   `obs-clip bundle <clip.mkv>` (web MP4 + contact sheet + `chapters.md`; `--vertical`,
   `captions`). Full agent recipe: `docs/AGENT-WORKFLOWS.md` §7.

## D. Tune things (no rebuild)

| What | How |
|---|---|
| UI text size | `SUPER+ALT+=` / `-` / `0` (`obs-zoom`, live: upserts `--font_base_value` in `themes/CyanHUD.ovt` inside `@OBSThemeVars`; needs `[Appearance] AutoReload=true` — set by `obs-rust setup`; instant, works while recording; `--restart` or missing AutoReload falls back to `FontScale` + OBS restart) |
| Encoder preset | `obs-rust apply-profile --preset vaapi-hevc\|vaapi-h264\|nvenc\|x264-1080\|x264-1440` (`--preset` omitted → `x264-1080`; OBS closed; backs up; `--dry-run` first; `x264-1080` = 1080p CPU x264 CRF 18 gameplay-safe default with replay buffer on, `x264-1440` = desktop/demo 1440p CPU x264 at the base canvas (no rescale, no replay buffer), `vaapi-hevc` = no-game iGPU 1440p60 GPU Main10); `--replay-buffer <sec>` overrides `RecRBTime` (default 60) |
| Replay buffer | `obs-ws replay start\|stop\|toggle\|save\|state\|last` (JSON; `save` prints `saved_path`); HUD **SAVE REPLAY**; profile keys `RecRB`/`RecRBTime`/`RecRBSize`/`RecRBPrefix` in `[AdvOut]` + `[SimpleOutput]` |
| Stream control | `obs-ws stream start\|stop\|toggle\|state` (JSON; `state` has 8 stream fields; `get_state.stream`) |
| Recording dir / profile reset | `obs-ws doctor` → `encoders.profile_dir`, `record_dir`, `record_dir_ok`; repair per G |
| Demo DND backend | `omarchy-shell notifications setDnd on\|off` (Omarchy 4.6), fallback `makoctl` → `dunstctl`; HUD checkbox disabled if `dnd_supported:false` |
| OBS window size | `obs-size small\|medium\|large\|full\|+\|-` (instant, transform-aware) |
| Studio HUD size | preview `S / M / L / WIDE`, HUD zoom `+ / - / 0` |
| Recording bitrate | `obs-rust apply-profile --preset …` (semantic no-op if profile matches) or edit `profiles/HUD Game/recordEncoder.json` → restart OBS |
| Gameplay capture | use `x264-1080` while the game runs (iGPU 85 W cap starves VAAPI HEVC 1440p60: 58 % skipped); see `notes/pitfalls.md` |
| Desktop / app demo capture | use `x264-1440` on a quiet machine (2560×1440 x264 CRF 18 veryfast high, no rescale); see C3 / `docs/AGENT-WORKFLOWS.md` §7 |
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

## G. Profile reset / recordings landing in `~` (repair)

Symptom: `obs-ws doctor` shows `encoders.profile_dir` = `.../basic/profiles/HUD_Game` with
`record_encoder` not the expected preset encoder (`obs_x264` for `x264-1080`, or
`hevc_ffmpeg_vaapi_tex` for `vaapi-hevc`; often none/x264), `record_dir` = `/home/<user>`
(not `~/Videos/OBS-Rust`) and `record_dir_ok: false`. RECORD works, but clips land in `~` so
`obs-clip list` and the HUD clips list stay empty, and `obs-ws pause` stops working.

Cause: OBS resolves `[Basic] ProfileDir` to `basic/profiles/<ProfileDir>/`. If `user.ini` has
`Profile=HUD Game` + `ProfileDir=HUD_Game` while the tuned files live in `HUD Game/`, OBS
creates a fresh default `HUD_Game/` profile (1920×1080@30 / 1280×720 output, Simple mode,
`RecFilePath=/home/<user>`, x264/none). A profile containing `$HOME/...` in `FilePath` /
`RecFilePath` also fails — OBS does not expand `$HOME` and logs `Recording stopped because of
bad output path`.

Fix (OBS closed — `obs-close`):
1. `obs-rust apply-profile --preset x264-1080 --dry-run` (or `vaapi-hevc` / `x264-1440`;
   reports the target profile dir and `obs_running` without writing; a matching profile is
   a semantic no-op).
2. Run it for real: writes `basic.ini` (Advanced, MKV, absolute `RecFilePath` from
   `config.toml` `videos_dir`, `[Video] ColorFormat=NV12` and `OutputCX/OutputCY=1920/1080`
   for `x264-1080`, plus the replay buffer keys `RecRB=true`, `RecRBTime=60`,
   `RecRBSize=1024`, `RecRBPrefix=Replay` in both `[AdvOut]` and `[SimpleOutput]` — override
   the lookback with `--replay-buffer <sec>`; `x264-1440` = `OutputCX/OutputCY=2560/1440`
   (base canvas, no rescale) and no replay keys; or `ColorFormat=P010` + 1440p output +
   integer `"profile": 2` VAAPI HEVC Main10 CQP 20 2 s keyint for `vaapi-hevc`) into the
   **active** profile dir, backing up to `*.bak-<unix_ts>`.
3. Or copy `profiles/HUD Game/basic.ini` + `recordEncoder.json` into
   `basic/profiles/<ProfileDir>/`, replacing the `/home/user/...` placeholder with your real
   absolute path.
4. Reopen OBS (`obs-open` / `obs-studio-hud`) → `obs-ws doctor`: `profile_dir` points at the
   tuned dir, `record_dir` = `~/Videos/OBS-Rust`, `record_dir_ok: true`, encoder `obs_x264`
   (x264-1080) or `hevc_ffmpeg_vaapi_tex` (vaapi-hevc), format `mkv`.
5. Verify PAUSE: start a take → `obs-ws pause` → `obs-ws req GetRecordStatus` shows
   `outputPaused: true` and a frozen `outputBytes` → resume. (Only Advanced/MKV profiles can
   pause; the HUD shows an amber `REC DIR !` chip when `record_dir_ok` is false.)
