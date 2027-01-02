# Roadmap — leading OBS-Studio-Rust as an Omarchy-grade app

> **Hardware note**: the reference setup (Radeon 8060S iGPU; shipped `x264-1080` gameplay
> default, `--preset vaapi-hevc` for the no-game iGPU) is only a reference. On other GPUs use
> the matching encoder in `profiles/` (NVENC for NVIDIA via `obs-nvenc`, VAAPI H.264/AV1 for
> AMD/Intel, or x264 as a last resort) — the theme, plugins, keybinds, Rust CLI, Studio HUD
> and docs are hardware-neutral.

## Done (verified live, 2026-12-31)

- Cyan HUD theme variant (`themes/CyanHUD.ovt`) — glass panel palette, mono font,
  cyan hairlines, status colours, no pink/white/purple.
- **x264-1080 gameplay preset (Wave 16)**: `HUD Game` ships CPU x264 veryfast 1080p60
  CRF 18 (`profile: high`, `keyint_sec: 2`, `tune: ""`, `obs_x264`, NV12, 1920×1080 output
  from a 2560×1440 base — `[Video] OutputCX/OutputCY` only; `BaseCX/BaseCY` untouched).
  Live evidence on the Strix Halo reference: with the game running the iGPU hit its 85 W cap
  and VAAPI HEVC Main10 1440p60 CQP 20 dropped **4421/7628 frames** (58.0 % encoding lag,
  7.0 % render lag, 47 Mbps / 753 MB for 127 s); CPU x264 veryfast 1080p60 CRF 18 ran at
  **5.4× realtime idle with 0 skipped frames** in a 6 s test. `obs-rust apply-profile
  --preset x264-1080` is idempotent against the live profile (dry-run reports nothing to
  change); `x264-1080` is the default for `DEFAULT_PROFILE_PRESET` and the VAAPI
  HEVC Main10 (profile 2), CQP 20, P010 1440p60 preset remains available as the
  no-game iGPU path (`--preset vaapi-hevc`). 10-bit needs `[Video] ColorFormat=P010`
  (`apply-profile` sets it); HEVC Main-10 playback requires a 10-bit-capable decoder;
  `obs-clip web` export re-encodes to H.264 8-bit for publishing.
- **x264-1440 desktop/demo preset (Wave 20)**: `--preset x264-1440` writes `obs_x264`
  with the same `{"rate_control":"CRF","crf":18,"preset":"veryfast","profile":"high",
  "keyint_sec":2,"tune":""}` JSON and NV12, but `OutputCX/OutputCY=2560/1440` (the base
  canvas, no rescale) and no replay-buffer keys — for desktop / browser / CRM / Hermes
  demos on a quiet machine. `x264-1080` stays `DEFAULT_PROFILE_PRESET`.
- `obs.slice` cap (150 % / weight 50 / 6 G) + Rust launcher in the slice; idempotent
  `obs-rust setup [--dry-run]` installer (config.toml, obs.slice, portal drop-in, HUD desktop
  entry) and `obs-rust apply-profile [--dry-run] [--preset vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440]`
  (backups first, refuses while OBS runs; semantic no-op when the profile already matches).
- obs-websocket enabled + **100% Rust CLI** (`obs-ws`, `obs-rec`, `obs-open`, `obs-close`,
  `obs-move`, `obs-zoom`, `obs-size`, `obs-clip`, `obs-leaderboard`, `obs-rust`), Hyprland
  keybinds, Omarchy menu row.
- `obs-ws doctor` (read-only redacted JSON: stale portal detection, encoders, disk) +
  `obs-ws repair` (restart stale portal, fit canvas, open picker, focus OBS; reconnects a
  stale portal even when OBS is offline) + permanent portal drop-in
  `PartOf=pipewire.service`.
- `obs-ws preview`, `scene`, `chapter`, `pause`, `mute [input] [--on|--off]` (audio input
  list + mute toggle), `selftest` (JSON scorecard: setup dry-run, 2-tool MCP byte budget,
  clip list, disk, zero HUD sockets), and the lean **2-tool Rust MCP server** (`obs-ws mcp`:
  `obs_ctl` + `obs_help`, ~110 schema tokens, persistent WS, `--full` opt-in; `obs_ctl` ops
  incl. `audio`, `apply_profile`, `window hud`).
- `obs-clip` pipeline: lossless remux, 1080p web MP4, 9:16 vertical, privacy blur, contact
  sheet, `autocut` RETAKE removal, `trim`, one-command `bundle` with rebased `chapters.md`,
  hardware-agnostic local whisper.cpp `captions`, thermal ceiling check (`thermal_guard_c`
  on web/vertical/blur/sheet/autocut --web/trim --web/bundle/captions --burn).
- Live chapter sidecar `active-chapters.json` in the state dir, finalized to
  `<stem>.chapters.json` next to the recording on stop.
- Floating window rules (no tiling, no `hyprbars:no_bar`); instant transform-aware
  `obs-size` S/M/L/FULL; `obs-move` left↔right.
- UI font zoom: `obs-zoom +/-/0` (clamps 8–16 for +/-, 6–20 for N, default 10) bound
  SUPER+ALT+= / - / 0 — **live theme override** (`--font_base_value` inside `@OBSThemeVars`
  of the active theme), instant and works while recording.
- **Live UI zoom (ROADMAP #1 done)**: `obs-zoom` upserts `--font_base_value: N;` inside
  `@OBSThemeVars` of the active theme (`themes/CyanHUD.ovt`, ships override 13; resolved from
  `user.ini [Appearance] Theme`). OBS's theme watcher reloads it instantly when
  `[Appearance] AutoReload=true` — no OBS close/relaunch and no recording guard on this path.
  `--get` reads the theme override first, then `FontScale` (default 10); `--restart`, missing
  AutoReload or a missing theme file falls back to legacy `FontScale` + OBS restart (with a
  one-line `obs-rust setup` hint on auto-fallback). `obs-rust setup` patches
  `[Appearance] AutoReload=true` into `user.ini` (created if absent, never duplicated,
  other sections untouched). Theme override outranks the `FontScale` slider (the slider only
  affects themes that use `obsFontScale`).
- **Zero-server native Studio HUD**: standalone Tauri v2 app (`studio-app/` → `obs-studio-hud`,
  ~6 MB stripped ELF, zero Node/npm, zero listening ports, direct in-process IPC, Wayland AMD
  DMABUF guard), embedding `studio/index.html` with live preview + S/M/L/WIDE, Audio Mixer
  mute buttons, Disk chip + low-disk guard, Profile/Encoder badge + `profile_preset`
  telemetry + 1-click **FIX ENCODER** (missing/none → default preset; `obs_x264` →
  `x264-1080` only when the profile does not match; enabled only while OBS is closed),
  inline TRIM/BLUR drawers, Contact-Sheet QA lightbox (`VIEW SHEET` / `OPEN FILE` / `Esc`),
  last-output bar with `OPEN OUTPUT` (`open_path`), Demo DND cleanup, offline repair,
  **live OBS text-scale zoom while recording** (HUD A−/100%/A+ buttons call the theme
  override path — no recording guard, no restart; only the `--restart` fallback is guarded),
  whisper pill, busy feedback and keyboard shortcuts.
- **HUD inline chapters.md viewer + clip-row progress**: clip/bundle receipts carrying
  `chapters_md` load the file's text through the `get_chapters_md` Tauri IPC command
  (confined `.md` inside `videos_dir`, ≤ 256 KiB, UTF-8) into an inline monospace `<pre>`
  panel with `VIEW CHAPTERS` / `RELOAD` / `× HIDE`; content is set with `textContent`
  only (never `innerHTML`). Long `obs-clip` bundles show a busy `clipping… OP · Ns` status
  in the matching clip row (elapsed ticker on click plus backend `clip_progress` from
  `get_state`, so MCP/Hermes-started clips also show progress); unit-tested without OBS.
- **Replay buffer + stream control (Wave 19)**: `obs-ws stream [start|stop|toggle|state]`
  (JSON; `state` projects the 8 `GetStreamStatus` fields; start/stop/toggle short receipt)
  and `obs-ws replay [start|stop|toggle|save|state|last]` (`state` = `{outputActive}` from
  `GetReplayBufferStatus`; `save` calls `SaveReplayBuffer` then `GetLastReplayBufferReplay` and prints
  `saved_path`; `last` returns the last saved path); both wired through the 2-tool MCP
  `obs_ctl` (`stream`, `replay`) with `obs_help`, `get_state.stream`/`get_state.replay`
  snapshots, and unit tests from mocked WS replies. `x264-1080` preset and
  `profiles/HUD Game/basic.ini` enable the replay buffer (`RecRB=true`, `RecRBTime=60`,
  `RecRBSize=1024`, `RecRBPrefix=Replay` in both `[AdvOut]` and `[SimpleOutput]`);
  `obs-rust apply-profile --replay-buffer <sec>` overrides `RecRBTime`. HUD adds a 1-click
  **SAVE REPLAY** control next to RECORD (disabled with a hint when the replay buffer is
  off) with node-tested `replaySaveDecision`.
- **Replay ergonomics + instant share + Take-QA (Wave 23)**: global Hyprland **F3** =
  `obs-ws replay save` in `hypr/obs.lua` and the live `~/.config/hypr/bindings.lua` (verified
  with `hyprctl binds -j`: `F3 — OBS Rust: save replay buffer (global)`), with a
  filename-only `notify-send` toast on save. `[replay] auto_start = true` in
  `config.example.toml` + parsing; `obs-rust` appends `--startreplaybuffer` (accepted by
  OBS-Studio-Rust, confirmed via `--help`) only when the active profile has `RecRB=true`
  and `auto_start` is on — verified live: `obs-rust --print` args
  `["--startreplaybuffer"]`, launched process carried the flag, `obs-ws replay state` →
  `{"outputActive":true}`. `obs-clip gif <file> [--fps --width --start --end]` (2-pass
  palettegen/paletteuse, thermal-gated), `web --max-mb <N>` (bitrate
  `((N*8192*0.92)/secs) - 192` kbps from ffprobe duration), explicit `--copy`
  (`wl-copy -t text/uri-list`) and `replay-quick [--last --max-mb --copy]` (replay save →
  trim last N s → size-capped MP4 → clipboard, prints final path). Verified live:
  gif 125 922 B (640 px / 10 fps / 0–3 s), `web --max-mb 1` 765 401 B (`video_kbps: 536`),
  `replay-quick --last 5 --max-mb 2 --copy` 1 577 783 B (`video_kbps: 2822`, clipboard
  `file:///…/Replay…-quick.mp4`). Post-stop **Take-QA** block
  `qa: {duration_ms, skipped_frames, total_frames, render_lag_pct, tctl_c}` sampled from
  `GetRecordStatus` + `GetStats` + thermal right before `StopRecord`, surfaced in the JSON
  receipt, HUD last-output banner and HUD/`obs-rec` stop toasts — verified live on a 10 s
  x264-1080 take (`duration_ms: 9449`, `0/793` skipped, `0.0%` render lag, Tctl 41.375 °C;
  all GetStats fields present). HUD last-output bar adds **COPY FILE** (`copy_path`, confined
  `wl-copy` text/uri-list, explicit only). Tests: 178 cli / 36 studio-app.
- **Privacy Cover Panic + timed multi-box blur (Wave 24)**: `obs-ws cover [on|off|toggle|status]`
  (+ `--pause`) snapshots the current program scene and every audio input's mute state into
  `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/cover.state.json` (no secrets), creates
  the empty **`Cover`** scene when missing (`CreateScene`), switches to it and mutes all
  audio inputs; `off` restores the saved scene + exact per-input mute states and marks the
  state file `{covered:false, done:true}`. Recording keeps rolling while covered (documented;
  `--pause` optionally pauses an active take). Wired through the 2-tool MCP `obs_ctl` (`cover`
  op; `tools/list` 661 bytes < 900) and the HUD (**■ COVER** button showing amber **■ COVER ON**,
  `C` shortcut, `get_state.covered`/`get_state.cover`, `run_action {action:"cover"}`). Global
  Hyprland **F4** = `obs-ws cover toggle` in `hypr/obs.lua` + live `~/.config/hypr/bindings.lua`
  (verified with `hyprctl binds -j`). `obs-clip blur` upgraded: repeatable `--box
  x:y:w:h[@start-end]` compiled into one `-filter_complex` (chained `overlay` +
  `enable='between(t,s,e)'`), legacy positional form kept, `--pick` = `slurp -f "%x:%y:%w:%h"`
  (clear error when missing); thermal gate unchanged. Live check: OBS baseline scene `Scene`,
  Desktop Audio unmuted / Mic/Aux muted → `cover on` (created `Cover`, scene `Cover`, both
  muted, state JSON written) → `cover off` (scene `Scene`, Desktop Audio unmuted, Mic/Aux
  muted, state `{covered:false, done:true}`) → toggle on/off same; OBS closed after. Live blur
  on synthetic 3 s 640×360 clip with 2 boxes (one `@1-2`) → 585 809 B h264+aac MP4, positional
  form → 584 820 B; outputs/clips deleted. Tests: 189 cli / 38 studio-app.
- **Bar widget state sync on every record surface**: `record_action_with` is the single
  `obs-rec.state` write point for `obs-rec`, `obs-ws start-record`/`stop-record`, the HUD
  `record` toggle and MCP `obs_ctl record` (CLI/MCP/HUD all sync the Omarchy indicator);
  only a successful `StartRecord`/`StopRecord` writes (`rec`/`idle`), so a failed start
  leaves the file unchanged (unit-tested).
- **Omarchy plugin packaged**: `omarchy-plugin/mcpvot.obs-rust/` (and the standalone
  `MCPVOT/omarchy-obs-rust` repo) — Quickshell bar widget (`○ OBS` / `● REC`; left record,
  middle `obs-ws repair`, right Studio HUD; zero timers; watches `obs-rec.state` via
  `Quickshell.env`), validated with `omarchy plugin validate` and `omarchy agent look plugin`.
- Hermes plugin v0.3.0 (`obs_rust_status`, `obs_rust_record`, `obs_rust_sources`,
  `obs_rust_studio`, `obs_rust_window` incl. `hud`, `obs_rust_clip` incl. captions `model`).
- Live portal capture verified with preview + verified 10 s recording; audio calm PipeWire
  quantum 2048 drop-in.
- Docs: `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/DIAGRAMS.md`, `docs/WORKFLOWS.md`,
  `docs/STUDIO-WORKFLOW.md`, `docs/AGENT-WORKFLOWS.md`, `notes/pitfalls.md`.

## Next (ordered, small steps)

1. **Upstream `CyanHUD.ovt` PR** to `obs-rust/obs-studio` (a valid Yami variant — no code
   change) + PR for the VAAPI HEVC profile-id default bug (`profile` must be an integer; string
   names land as 0 → "No usable encoding profile found").
2. **Gameplay capture verification (x264-1080)**: run a longer gameplay take with the game
   active and confirm 0 skipped frames, Tctl, CPU % and x264 veryfast headroom (`GetStats` +
   `ffprobe`: 1920×1080 60 fps h264 High CRF 18, 2560×1440 base scaled to 1920×1080 output);
   revisit VAAPI HEVC 1440p60 only if the iGPU budget allows (preview off, bitrate/keyint
   tuning, VRR check) — tune from data.
3. **Fork deep-dive**: build obs-rust locally under a CPU-capped scope (Qt6 + prebuilt libs
   from obs-studio-libs), start upstreaming UI/UX fixes (theme var validation for the
   toggle_border trap, portal app-id registration warning, memory-leaks=2 at exit).
