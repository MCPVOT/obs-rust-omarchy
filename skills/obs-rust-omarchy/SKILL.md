---
name: obs-rust-omarchy
description: Use when configuring, controlling, or customizing OBS-Studio-Rust on Omarchy/Linux.
version: 1.4.0
author: MCPVOT
license: MIT
platforms: [linux]
metadata:
  hermes:
    tags: [obs, obs-studio-rust, rust, recording, vaapi, nvenc, omarchy, hyprland, wayland, pipewire]
---

# obs-rust-omarchy — OBS-Studio-Rust as an agent-ready Linux/Omarchy app

Repo: https://github.com/MCPVOT/obs-rust-omarchy (public; MIT code, CC BY-SA 4.0 docs/theme).
Hardware-neutral companion for [obs-rust/obs-studio](https://github.com/obs-rust/obs-studio)
with a **Rust CLI** (`cli/`), Cyan HUD theme (`themes/CyanHUD.ovt`), hardware encoder presets,
capped systemd slice, Omarchy bar widget (`MCPVOT/omarchy-obs-rust`), Hermes plugin
(`hermes-plugin/`), and AI customization + product-demo studio guides.

## When to use

- Installing, tuning, or customizing OBS-Studio-Rust on Omarchy / Hyprland / Linux.
- Customizing themes (`CyanHUD.ovt`), encoder profiles (AMD/Intel VAAPI, NVIDIA NVENC, x264),
  keybinds, or local `~/.config/obs-rust-omarchy/config.toml` overrides.
- Recording demos or gameplay with live chapter markers, scene switching, audio mute control,
  and hardware-accelerated FFmpeg post-processing (remux, trim, privacy blur, 9:16 vertical export).
- Diagnosing black previews (Wayland ScreenCast portal) or encoder errors.

## Fast map

- **Diagnostics first:** run `obs-ws doctor` — a **read-only** JSON probe of OBS WS, capture
  source size, stale-portal detection, encoders/GPU (`encoders.profile_dir`,
  `encoders.record_encoder`, `encoders.record_format`), `record_dir` / `record_dir_ok`
  (the real output dir resolved from the active profile), `dnd` (notification backend state),
  Hyprland monitors, disk and resolved XDG paths (prints zero secrets). It never repairs; run
  `obs-ws repair` when it reports `0×0` or `portal_stale_after_pipewire_restart`, and fix the
  profile when `encoders.profile_dir` ends in `HUD_Game` (see Rules). `obs-ws selftest` is
  the second read-only probe: JSON scorecard for `obs-rust setup --dry-run`, the 2-tool MCP
  byte budget, `obs-clip list`, disk space and zero HUD listening sockets.
- **Local config (untracked):** `~/.config/obs-rust-omarchy/config.toml` (copy from
  `config.example.toml`; `thermal_guard_c` is enforced by `obs-clip` on heavy ops incl. `gif`
  and `replay-quick`, `[replay] auto_start = true` = pass `--startreplaybuffer` at launch when
  the profile has `RecRB=true`, optional `whisper_bin`/`whisper_model`). Never commit personal
  paths, usernames, or private presets.
- **Runtime state:** `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/`
  (`obs-rec.state` — written on every successful record start/stop via `record_action_with`
  from `obs-rec`, `obs-ws`, HUD and MCP; failed starts never write `rec`; `cover.state.json`
  — privacy-cover snapshot `{covered, done, saved_scene, cover_scene:"Cover", audio:[{name,muted}]}`
  written by `obs-ws cover on` and marked `{covered:false, done:true}` by `cover off`;
  `active-chapters.json` — live markers, finalized to `<stem>.chapters.json` on stop;
  `obs-rust.log`; `obs-preview.png`).
- **Rust CLI (`cli/`, 10 binaries, 0 listening ports):**
  - `obs-ws` (`info|list|settings|props|toggle-record|start-record|stop-record|chapter|pause|cover [on|off|toggle|status] [--pause]|stream [start|stop|toggle|state]|replay [start|stop|toggle|save|state|last]|scene|mute [input] [--on|--off]|req|doctor|selftest|repair|preview|mcp` — `cover` = privacy panic: snapshots program scene + every audio input's mute state to `<state_dir>/cover.state.json`, creates/switches to the empty black `Cover` scene (`CreateScene` if missing) and mutes all audio (recording keeps rolling; `--pause` also pauses an active take); `off` restores the saved scene + exact per-input mute states and marks the state file done; `status` → `{covered:true, scene:"Cover", muted:[...]}` or `{covered:false}`; `mute` lists audio inputs/mute states or toggles one; `stream` returns the 8-field `GetStreamStatus` JSON state or a short start/stop/toggle receipt; `replay` controls the replay buffer (`state` = `{outputActive}` from `GetReplayBufferStatus`, `save` returns `saved_path` and raises a filename-only `notify-send` toast, `last` = last saved path); `stop-record` receipts carry a post-stop Take-QA `qa: {duration_ms, skipped_frames, total_frames, render_lag_pct, tctl_c}` block; `doctor` is read-only; `repair` restarts a stale portal, fits canvas, opens the picker, and reconnects stale portals even offline)
  - `obs-size` (`small|medium|large|full|+|-`), `obs-clip` (`list|probe|remux|web|gif|vertical|blur|sheet|autocut|trim|bundle|captions|replay-quick` — `thermal_guard_c` gate on heavy ops incl. `gif`/`replay-quick`; `blur <file> [<x:y:w:h>] [--box x:y:w:h[@start-end]]... [--pick]` = repeatable multi-box + timed `enable='between(t,s,e)'` overlays in one `-filter_complex`, legacy positional kept, `--pick` = `slurp -f "%x:%y:%w:%h"` (clear error if slurp missing); `web --max-mb N` = size-capped VAAPI bitrate `((N*8192*0.92)/secs) - 192` kbps from ffprobe duration; `gif` = 2-pass palettegen/paletteuse `[--fps 15 --width 960 --start S --end E]`; `--copy` on gif/web/replay-quick = explicit `wl-copy -t text/uri-list` of the output path; `replay-quick [--last 20 --max-mb 8 --copy]` = replay save → trim last N s → size-capped MP4 → clipboard, prints the final path)
  - `obs-rec` (`SUPER+ALT+O` toggle; global Hyprland binds **F1** = `obs-ws start-record`, **F2** = `obs-ws stop-record`, **F3** = `obs-ws replay save`, **F4** = `obs-ws cover toggle` fire with any window focused — OBS's own F1/F2 hotkeys only work while OBS is focused on Wayland; F3 shows a filename-only toast; `--demo` DND, writes `obs-rec.state`, finalizes the chapter sidecar, stop toast appends the Take-QA summary), `obs-open` (`SUPER+ALT+K`), `obs-close` (`SUPER+ALT+SHIFT+O`), `obs-move` (`SUPER+ALT+M`), `obs-zoom +|-|0|--get` (`SUPER+ALT+=/-/0`; live theme override — upserts `--font_base_value` in `@OBSThemeVars` of the active theme, needs `[Appearance] AutoReload=true`, instant and works while recording; `--restart` falls back to `FontScale` + OBS restart), `obs-rust` (launcher + `setup [--dry-run]` for config.toml/obs.slice/portal drop-in/HUD desktop entry + `user.ini [Appearance] AutoReload=true` + `apply-profile [--dry-run] [--preset vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440] [--replay-buffer <sec>]` (`--preset` defaults to `x264-1080`, the safe gameplay default on Strix Halo; `vaapi-hevc` = no-game iGPU path; `x264-1440` = desktop/demo 1440p capture on a quiet machine (OutputCX/CY 2560×1440 = base, no rescale, no replay buffer); `--replay-buffer` sets `RecRBTime`, default 60 for `x264-1080`; launch appends `--startreplaybuffer` when the profile has `RecRB=true` and `[replay] auto_start` is on, `--print` shows the args)), `obs-leaderboard`.
- **Native Tauri v2 Studio HUD (`studio-app/` → `obs-studio-hud`):** zero-Node, zero-server,
  zero-port desktop app using direct in-process Rust IPC (`get_state`, `get_preview_data_url`,
  `get_image_data_url({path})`, `get_chapters_md({path})`, `get_clips`, `run_action`;
  `run_action` covers record/pause/cover/replay/scene/chapter/mute/repair/props/open/close/move/size/zoom/
  clip/open_path/copy_path/apply_profile/open_folder). Features: live preview S/M/L/WIDE, Audio Mixer
  mute buttons, Disk chip + low-disk REC guard, Profile/Encoder badge + `profile_preset`
  telemetry + 1-click **FIX ENCODER** (only enabled while OBS is closed; missing/none
  encoder → default preset (`x264-1080`), `obs_x264` → `x264-1080` only when the profile does not match),
  1-click **SAVE REPLAY** next to RECORD (replay save path; disabled with a clear hint when
  the replay buffer is off), **■ COVER** privacy toggle next to SAVE REPLAY (amber **■ COVER ON**
  while covered; `run_action {action:"cover", mode:"toggle"}`, `C` shortcut, `get_state.covered` +
  `get_state.cover` from `cover.state.json`), `get_state.stream` / `get_state.replay` state, amber **REC DIR !** chip when `record_dir_ok` is false,
  inline TRIM/BLUR drawers, Contact-Sheet QA lightbox (`VIEW SHEET` / `OPEN FILE` / `× CLOSE`,
  `Esc`), last-output bar with **VIEW CHAPTERS** (inline monospace `<pre>` from
  `get_chapters_md`, confined `.md` in `videos_dir`, ≤ 256 KiB, `textContent` only,
  auto-opened when a receipt carries `chapters_md`), **COPY FILE** (`copy_path` — confined
  `wl-copy -t text/uri-list`, explicit only, enabled when an output path exists), **OPEN OUTPUT**
  (`open_path`) and the post-stop **Take-QA** summary (`duration_ms · skipped/total · render
  lag · Tctl`) after a record stop, clip-row
  `clipping… OP · Ns` busy/progress state for long bundles (elapsed ticker + `clip_progress`
  from `get_state`), Demo DND checkbox (disabled when `dnd_supported` is false), offline
  repair, live OBS text-scale zoom while recording (theme override, no guard/restart),
  whisper readiness pill. Layout fits 1100×863: styled
  select/checkbox, 2 compact transport rows, PREVIEW S/M/L/WIDE tags and a shortcut hint
  (`R record · P pause · 1–4 window size · +/− zoom`). `get_state` also exposes `record_dir`,
  `record_dir_ok`, `dnd_supported`, `dnd_active`, `profile_preset`, `clip_progress`,
  `stream`, `replay`.
  Build: `cargo build --release --manifest-path studio-app/Cargo.toml`.
- **Lean Rust MCP server (`obs-ws mcp`):** 2 compact tools by default (`obs_ctl` + `obs_help`,
  persistent localhost WebSocket, compact JSON) for minimal token overhead across Hermes,
  DeepSeek V4.1 Flash 1214, Gemini, Claude, or local LLMs (`--full` for 8 separate tools).
  `obs_ctl` ops: `status | audio | doctor | repair | record | pause | cover | stream | replay |
  scene | chapter | preview | window (incl. hud) | clip | apply_profile`.
- **Hermes plugin:** `hermes-plugin/` v0.3.0 (`obs_rust_status`, `obs_rust_record`,
  `obs_rust_sources`, `obs_rust_studio`, `obs_rust_window` incl. `hud`, `obs_rust_clip` incl.
  captions `model`).
- **Omarchy widget (packaged):** `MCPVOT/omarchy-obs-rust` / `omarchy-plugin/mcpvot.obs-rust`
  (left: record, middle: `obs-ws repair`, right: Studio HUD), zero-timer `FileView` watching
  `obs-rec.state`.
- **Guides:** `AGENTS.md`, `docs/AGENT-WORKFLOWS.md`, `docs/AI-CUSTOMIZATION.md`,
  `docs/STUDIO-WORKFLOW.md`, `docs/ARCHITECTURE.md`, `docs/DIAGRAMS.md`, `notes/pitfalls.md`.

## Preset by content ("record anything")

| You are recording… | Preset |
|---|---|
| a game (iGPU busy) | `x264-1080` (default) — CPU x264, 1920×1080 output from the 2560×1440 base |
| a desktop walkthrough, browser / CRM demo, Hermes/agent session | `x264-1440` — CPU x264 CRF 18 veryfast high, NV12, 2560×1440 output = base canvas (no rescale), no replay buffer |
| a quiet-iGPU take at 1440p60 | `vaapi-hevc` — VAAPI HEVC Main10 (integer profile 2), CQP 20, P010 |
| anything on an NVIDIA GPU | `nvenc` — NVENC CQP 18 |

## Workflow recipes

- **Record an app demo (Hermes / CRM / browser):** pre-flight `sensors | grep Tctl` (cool
  machine, no game), `obs-ws doctor` (disk, `record_dir_ok`, encoder), DND on
  (`obs-rec --demo` / `dnd_on_record` / HUD DEMO DND); pick the preset by content (table
  above; `obs-rust apply-profile --preset x264-1440 --dry-run` then for real with OBS
  closed); **privacy: never record a screen showing tokens, passwords or customer data —
  use a test profile/demo account, close secret windows, hit F4 / `obs-ws cover toggle` if
  something sensitive appears live (Cover scene + all audio muted, recording keeps rolling;
  `cover off` restores exact scene + mute states; state in `<state_dir>/cover.state.json`),
  redact with `obs-clip blur` (repeatable `--box x:y:w:h[@start-end]` or `--pick` slurp),
  and confirm with the owner before recording their screen**. Start **F1** → `obs-ws chapter
  "Intro"` labels → stop **F2** → `obs-clip probe <clip.mkv>` → `obs-clip web <clip.mkv>`
  (or `obs-clip bundle`). Full recipe: `docs/AGENT-WORKFLOWS.md` §7.
- **Fix black preview:** `obs-ws doctor` (read-only) → if `0×0` or
  `portal_stale_after_pipewire_restart: true`, `obs-ws repair` → in the OBS Properties
  dialog click **Open Selector → Outputs → display thumbnail → Share → OK** (human click) →
  `obs-ws doctor` shows real dimensions → `obs-ws preview` or `obs-studio-hud` confirms live
  frames.
- **Record a demo end-to-end:** `obs-ws doctor` (check `record_dir_ok`, encoder, disk) →
  `obs-ws scene "Demo"` → `obs-studio-hud` (or `obs-rec --demo`) → `R`/`obs-ws toggle-record`
  → `obs-ws chapter "Intro"` markers → `obs-ws pause` (only works on the tuned
  Advanced/MKV profile) → stop → `obs-clip list` shows the file in `~/Videos/OBS-Rust` →
  `obs-clip bundle <clip.mkv>`.
- **Post-production bundle:** `obs-clip bundle <clip.mkv>` → 1080p `-web.mp4`,
  `-sheet.png` contact sheet, rebased `-chapters.md`, `--vertical` for 9:16; add
  `obs-clip captions <clip.mkv> [--burn]` for subtitles; verify with `obs-clip probe`.
- **Instant share:** `obs-clip gif <clip.mkv> --fps 15 --width 960 --start S --end E`
  (2-pass palettegen/paletteuse → `<stem>.gif`), `obs-clip web <clip.mkv> --max-mb 8`
  (size-capped 1080p H.264 bitrate from ffprobe duration), `obs-clip replay-quick
  [--last 20 --max-mb 8 --copy]` (replay save → trim → size-capped MP4 → clipboard, prints
  the final path); add `--copy` to any of them for explicit `wl-copy -t text/uri-list`.
- **Apply-profile repair:** when `doctor` shows the wrong profile dir/encoder or clips land
  in `~`: close OBS (`obs-close`) → `obs-rust apply-profile --preset x264-1080 --dry-run`
  (or `vaapi-hevc` / `x264-1440`; a matching profile is a semantic no-op) → run for real → confirm
  `profiles/<ProfileDir>/basic.ini` is `Mode=Advanced`, `RecFormat2=mkv`, an absolute
  `RecFilePath`, and for `x264-1080`: `[Video] ColorFormat=NV12`, `OutputCX/CY=1920/1080`
  (BaseCX/CY untouched) and `recordEncoder.json = {"rate_control":"CRF","crf":18,
  "preset":"veryfast","profile":"high","keyint_sec":2,"tune":""}`; for `x264-1440`:
  the same JSON and NV12 with `OutputCX/CY=2560/1440` (base canvas, no rescale, no replay
  keys); for `vaapi-hevc`:
  `ColorFormat=P010` + integer `"profile": 2` (VAAPI HEVC Main10, CQP 20, 2 s keyint) →
  reopen OBS → `obs-ws doctor` shows the tuned `profile_dir` and `record_dir_ok: true`.
- **HUD operator:** run `obs-studio-hud` (or `obs-ws mcp` → `obs_ctl {op:"window",
  arg:"hud"}`); shortcuts `R` record, `P` pause, `1–4` OBS window size, `+/−` HUD zoom,
  `Esc` closes lightbox; check the amber `REC DIR !` chip, FIX ENCODER (enabled only while
  OBS closed), Audio Mixer, DEMO DND (disabled when `dnd_supported` false), CLIPS & GPU EXPORT
  (`AUTO-CUT`, `BUNDLE`, `CAPTIONS`, `SHEET QA`, inline `TRIM`/`BLUR`, `OPEN OUTPUT`), and the
  `HERMES / MCP AGENTS` tab for a copy-ready `obs-ws mcp` config.

## Rules that bite

- **Profile silently reset to a fresh `HUD_Game` default** — OBS maps `[Basic] ProfileDir` to
  `basic/profiles/<ProfileDir>/`. If `user.ini` has `Profile=HUD Game` + `ProfileDir=HUD_Game`
  but only `HUD Game/` has the tuned files, OBS creates a fresh default `HUD_Game/`
  (1920×1080@30, Simple mode, `RecFilePath=/home/<user>`, x264/none). Symptoms: RECORD works
  but clips land in `~` (so `obs-clip list` / HUD clips stay empty) and PAUSE silently stops
  working. `obs-ws doctor` shows it: `encoders.profile_dir` ends in `HUD_Game` with
  `record_encoder` not the expected `obs_x264` (shipped `x264-1080`) or
  `hevc_ffmpeg_vaapi_tex` (`vaapi-hevc`), and `record_dir` not `~/Videos/OBS-Rust`. Fix while
  OBS is closed: copy `profiles/HUD Game/basic.ini` (with your absolute Videos path) +
  `recordEncoder.json` into the live `basic/profiles/<ProfileDir>/`, or run `obs-rust
  apply-profile --preset x264-1080 --dry-run` (or `vaapi-hevc`) then for real. Profile must
  be `Mode=Advanced` + `MKV` for pause to work.
- **PAUSE needs the tuned profile** (Advanced / MKV — `x264-1080` or VAAPI HEVC). With a Simple/hybrid
  profile `ToggleRecordPause` reports success but `GetRecordStatus` stays
  `outputPaused=false` and bytes keep growing (OBS limitation). Verify with
  `obs-ws req GetRecordStatus` (`outputPaused:true`, `outputBytes` frozen). `obs-ws pause`
  errors instead of lying in that case (Wave 12).
- **OBS does not expand `$HOME` in output paths** — a profile with
  `FilePath=$HOME/Videos/OBS-Rust` logs `Recording stopped because of bad output path` (or
  saves to the wrong place). Always write an absolute path; use `obs-rust apply-profile`
  which writes your real `videos_dir`. A profile from the repo ships a `/home/user/...`
  placeholder that must be replaced locally.
- **DND backend is Quickshell, not mako** — on Omarchy 4.6 `makoctl` is not installed.
  Notifications: `omarchy-shell notifications isDnd` → on/off, `omarchy-shell notifications
  setDnd on|off`, and `omarchy-toggle-notification-silencing` toggles. The CLI tries
  omarchy-shell first, then `makoctl`, then `dunstctl`; `get_state` exposes `dnd_supported` /
  `dnd_active`, `doctor` exposes `dnd`, and the HUD disables its DEMO DND checkbox when
  unsupported.
- **Open-folder lookup:** `open_folder` / `open_path` search `xdg-open` on `PATH`, then
  `/usr/bin`, `/usr/sbin`, `/bin`, then fall back to `gio`.
- **Strix Halo gameplay: use `x264-1080`, not VAAPI HEVC 1440p60** — with a game running the
  iGPU hits its 85 W cap and VAAPI HEVC Main10 1440p60 CQP 20 dropped 4421/7628 frames
  (58.0 % encoding lag, 7.0 % render lag, 47 Mbps / 753 MB for 127 s); CPU x264 veryfast
  1080p60 CRF 18 high did 5.4× realtime idle with 0 skipped frames in a 6 s test. The repo
  `HUD Game` profile ships `x264-1080`: `[AdvOut] Encoder=obs_x264, RecEncoder=obs_x264`,
  `[Video] ColorFormat=NV12`, `OutputCX/CY=1920/1080` (BaseCX/CY stays 2560×1440),
  `recordEncoder.json = {"rate_control":"CRF","crf":18,"preset":"veryfast","profile":"high",
  "keyint_sec":2,"tune":""}`. Keep VAAPI/NVENC for non-game scenes; `x264-1080` is the
  intentional CPU exception on this GPU-starved workflow. On a **quiet machine** (no
  game), `x264-1440` keeps those x264 settings at the full 2560×1440 base canvas (no
  rescale, no replay buffer) for desktop / browser / CRM / Hermes demos.
- **VAAPI HEVC needs an integer `"profile": 2` (Main10)** in `recordEncoder.json` — string
  names parse to `0` → `No usable encoding profile found`. Use `obs-rust apply-profile --preset
  vaapi-hevc` with OBS closed (backs up to `*.bak-<ts>`; refuses while OBS runs). Recording
  preset: VAAPI HEVC Main10 (profile 2), CQP 20 constant quality, 2 s keyint, MKV 1440p60.
  10-bit needs `[Video] ColorFormat=P010` (`apply-profile` sets it); HEVC Main-10 playback
  requires a 10-bit-capable decoder; `obs-clip web` export re-encodes to H.264 8-bit for
  publishing.
- **Portal picker needs Share:** clicking a monitor thumbnail only selects it — press **Share**
  then OK. If `obs-ws doctor` / `obs-ws list` shows `0x0` or `portal_stale_after_pipewire_restart`,
  run `obs-ws repair` (it reopens and focuses the dialog; `obs-ws props` only opens the
  Properties dialog and does not reconnect a stale portal). `doctor` is read-only — it
  reports, it never repairs.
- **Edit OBS configs only while closed** (OBS rewrites `user.ini` on exit). `apply-profile`
  and the HUD FIX ENCODER button enforce this; the HUD button is disabled while OBS runs.
  Theme files are different: `themes/CyanHUD.ovt` reloads live with `[Appearance]
  AutoReload=true`.
- **DND backend passes through omarchy-shell → makoctl → dunstctl** — on Omarchy 4.6 only
  `omarchy-shell` exists; the HUD DEMO DND checkbox disables itself when neither backend is
  available (`dnd_supported: false`).
- **`$HOME` is never expanded by OBS** — output paths in `basic.ini` must be absolute; write
  them via `obs-rust apply-profile`/config `videos_dir`, never hand-edit to `$HOME/...`.
- **Live zoom via theme override:** `obs-zoom` writes `--font_base_value` in
  `themes/CyanHUD.ovt` (inside `@OBSThemeVars`; needs `[Appearance] AutoReload=true`, set by
  `obs-rust setup`), instant, works while recording — no OBS restart/recording guard. `--get`
  reads the theme override else `[Appearance] FontScale` (default 10). The `FontScale` slider
  only affects themes that use `obsFontScale`; the theme override outranks it. `--restart`, or
  missing AutoReload / active theme file, falls back to legacy `FontScale` + OBS restart, which
  is recording-guarded. HUD `A−/100%/A+` buttons call the same live in-process theme override
  path (enabled whenever OBS is reachable, no guard/restart); only an explicit `--restart`
  fallback is guarded. OBS rewrites `user.ini` on exit, so edit it only while closed.
- **OutputCX/CY vs BaseCX/BaseCY:** `BaseCX/BaseCY` (2560×1440) is the capture canvas;
  `OutputCX/OutputCY` is the recording output — `1920×1080` for `x264-1080` (scaled) and
  `2560×1440` for `x264-1440` (equals Base, no rescale). Only the two x264 presets write
  `OutputCX/CY`; other presets leave it untouched and `BaseCX/CY` is never changed by any
  preset.
- **Replay buffer needs both `[AdvOut]` and `[SimpleOutput]` keys in the active profile** —
  `RecRB=true`, `RecRBTime=60`, `RecRBSize=1024`, `RecRBPrefix=Replay` (written by the
  `x264-1080` preset and `obs-rust apply-profile`; `--replay-buffer <sec>` overrides the
  lookback). A profile with `RecRB=false` fails `obs-ws replay start`; saving writes
  `Replay <timestamp>.*` into the recording dir. `obs-ws replay state` returns
  `{outputActive}` from `GetReplayBufferStatus` (obs-websocket v5 has no
  `GetReplayBufferState` request and no `outputBytes` on this reply), `replay save` prints
  `saved_path`, and the HUD **SAVE REPLAY** button is disabled with a hint while the replay
  buffer is off (`get_state.replay.outputActive` is false). Matching a
  `x264-1080` profile now requires those replay keys, so an old `RecRB=false` profile is
  rewritten by `obs-rust apply-profile --preset x264-1080` (OBS closed).
- **Replay ergonomics:** global **F3** in `hypr/obs.lua` + live `~/.config/hypr/bindings.lua` =
  `obs-ws replay save` (fires with any window focused; `notify-send` toast body is the filename
  only). `[replay] auto_start = true` in `config.toml` makes `obs-rust` launch OBS with
  `--startreplaybuffer` when the active profile has `RecRB=true` (OBS-Studio-Rust accepts the
  flag; `obs-rust --print` shows it; `obs-ws replay state` confirms `outputActive`). `SaveReplayBuffer`
  is async: `replay_action_with` polls `GetLastReplayBufferReplay` up to 8×150 ms when
  `saved_path` is initially missing.
- **`wl-copy` + pipes deadlock:** `wl-copy -t text/uri-list` forks a clipboard-serving child
  that inherits open pipes, so `wait_with_output()` with piped stderr never returns. Keep
  stdout/stderr null and `wait()` only the parent (`copy_to_clipboard` in the lib); `--copy` is
  explicit only, and the HUD COPY FILE button uses the same confined helper (`copy_path`).
- **Post-stop Take-QA:** `record_action_with(..., "stop")` samples `GetRecordStatus` +
  `GetStats` + `tctl_c()` right before `StopRecord` and adds `qa: {duration_ms,
  skipped_frames, total_frames, render_lag_pct, tctl_c}` (missing fields `null`;
  `render_lag_pct = renderSkippedFrames/renderTotalFrames*100`). Shown in the HUD
  last-output banner and the HUD/`obs-rec` stop toasts (`qa_summary`).
- **Disk low guard:** `disk_low` surfaces in `doctor`/`selftest`, the HUD header chip turns
  red, and the HUD warns/blocks REC when `disk_low` is true — free space before a long take.
- **`obs-rec.state` sync:** every record surface writes it through `record_action_with`
  (`obs-rec`, `obs-ws start-record`/`stop-record`, HUD, MCP) so the Omarchy bar widget
  follows HUD/MCP toggles; only successful starts/stops write (`rec`/`idle`) — a failed start
  leaves the file unchanged. Live chapters live in `active-chapters.json` and move to
  `<stem>.chapters.json` on stop.
- **PipeWire restarts drop ScreenCast sessions** — re-pick the monitor in the portal dialog.
- **Never set `hyprbars:no_bar` on OBS** — under Wayland it strips window controls.
- **Theme safety:** never override `--toggle_border` or `--toggle_handle` (they are sizes in
  Yami, not colours); avoid pure `#ffffff` and pink/purple.
- **High-value contributions only:** `cargo fmt --check`, `cargo clippy -- -D warnings`,
  `cargo test`, and live evidence required; no spam commits.
