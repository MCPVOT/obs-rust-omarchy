# notes

- `--toggle_border` / `--toggle_handle` are SIZES in Yami.obt — assigning a colour logs
  `error: Math operand is not a size or number: toggle_border #... 0`. Do not override.
- Edit `~/.config/obs-studio-rust/user.ini` / profile only while OBS is closed (it rewrites
  user.ini on exit). Theme files are the exception: `themes/CyanHUD.ovt` reloads live (even
  while recording) when `user.ini` has `[Appearance] AutoReload=true` — without AutoReload the
  QFileSystemWatcher is off and a theme change needs an OBS restart. `obs-rust setup` ensures
  `AutoReload=true` (patched in place, never duplicated).
- Idle cost (8060S, 1.1.3-beta.20261230): ~8% CPU of one core, RSS ~220 MB, gpu_busy 6–7%
  with preview ON; PreviewEnabled=false in [BasicWindow] → CPU ~6.2%.
- Never restart OBS while the owner is clicking inside it.
- Never disable input devices (`hl.device enabled=false`) in demo/screenshot scripts — it
  locks the owner out; use the uinput FIFO pointer only, or re-enable in an EXIT trap.

## Verified live capture (2026-12-31 05:58)

- Portal pick succeeded via the Hyprland share picker (Windows | Outputs | Region): user clicked the
  DP-1 thumbnail -> Share. OBS then set the source `RestoreToken` (non-empty) and logged
  `[pipewire] Negotiated format: BGRA, Modifier 0x2000000186abb04, Size 2560x1440`,
  `Stream state: "streaming"`. Preview instantly showed DP-1 at 34% scale (Scale to Window);
  scene item transform = 2560x1440 @ 0,0, scale 1 (exact canvas fit, no crop).
- Live 10 s test clip: 50 008 064 B (~40 Mbps CBR), hevc Main 2560x1440 60/1 + aac LC, OBS CPU
  4.8 % of one core, Tctl 39 C, activeFps 60.00, averageFrameRenderTime 0.31 ms. Test clip deleted.
- `RemoveScene` deleted leftover "Scene 2". `ConfirmOnExit=false` in user.ini so closing OBS no
  longer raises a prompt.
- Installed `~/.local/share/applications/io.github.obs_rust.OBSStudioRust.desktop` + restarted
  xdg-desktop-portal, but `[portal] Registering the app id ... App info not found` still logs:
  harmless — screencast works; don't sink more time in it.
- OBS window floats via `~/.config/hypr/obs.lua` (required from hyprland.lua):
  `o.window({ class = "^io\\.github\\.obs_rust\\.OBSStudioRust$" }, { float = true })`.
  Move = SUPER + left-drag, resize = SUPER + right-drag (Omarchy default binds). Without it,
  Omarchy tiles OBS into a 682px full-height column next to Hermes -> "can't move the window".

## CLI / HUD pitfalls (Wave 7–10 audit)

- **Live zoom (root cause of the old restart):** `obs-zoom` upserts `--font_base_value: N;`
  inside `@OBSThemeVars` of the active theme (`themes/CyanHUD.ovt`, derived from `user.ini`
  `[Appearance] Theme`). OBS reloads the theme instantly **only when `[Appearance]
  AutoReload=true`** (`QFileSystemWatcher` → `SetTheme`); without it the watcher is off. Works
  while recording — no OBS close/relaunch and no recording guard on this path. `--get` reads
  the theme override first, then `[Appearance] FontScale` (default 10). The theme override
  outranks the `FontScale` slider; the slider only affects themes that use `obsFontScale`.
  Write the theme file in place (same inode) so the watcher keeps watching.
- **Fallback path still restarts OBS:** `obs-zoom --restart` (or auto-fallback when
  `AutoReload=true` is missing, with a hint to run `obs-rust setup`, or the active theme file
  is missing) uses the legacy `[Appearance] FontScale` write + OBS close/relaunch, which is
  recording-guarded. The HUD `A−/100%/A+` buttons call the live in-process path too (theme
  override, enabled whenever OBS is reachable, no recording guard/restart); only the
  `--restart` fallback keeps the guard. Never write `user.ini` before both the window and the
  `obs-studio-rust` process have exited (OBS flushes `user.ini` on exit and overwrites it).
- **`obs-ws doctor` / `obs-ws settings` redaction** — `doctor` reports only
  `server_enabled`/`auth_required`/`server_port`/`password_set` for obs-websocket, and
  both `doctor`'s `capture_probe` and `obs-ws settings` drop secret-looking input keys
  (`RestoreToken`, `stream_key`, `auth_header`, …) and list them in
  `redacted_settings_keys`. Never assume a raw token will be printed; never paste secrets
  into issues. `doctor` is also read-only: it detects a stale portal but never restarts
  it — `obs-ws repair` is the action.
- **`obs-rec.state` is synced across surfaces** — `record_action_with` is the single write
  point for `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rec.state`, writing
  `rec`/`idle` on every successful record start/stop from the CLI (`obs-rec`,
  `obs-ws start-record`/`stop-record`), MCP and the HUD, and the Omarchy bar widget watches
  that file. Only `ok:true` writes (`sync_rec_state`), so a failed start never flips the
  widget to `rec` — the previous value is left untouched. Still query
  `obs-ws req GetRecordStatus` for live truth if a request may have raced.
- **Demo DND never clobbers user DND** — demo start arms DND and creates
  `<state_dir>/demo-dnd.active`; a stop pulls DND only when that marker exists, so a
  user-enabled do-not-disturb survives a non-demo recording stop. `obs-rec`, `obs-ws`/MCP
  and the HUD share the same marker state machine.
- **DND backend is Quickshell on Omarchy 4.6, not mako** — `makoctl` is NOT installed;
  notifications live in `omarchy-shell` (`omarchy-shell notifications isDnd` → on/off,
  `omarchy-shell notifications setDnd on|off`, `omarchy-toggle-notification-silencing` toggles).
  The CLI tries `omarchy-shell` first, then `makoctl`, then `dunstctl`; `get_state` exposes
  `dnd_supported` / `dnd_active`, `doctor` exposes `dnd`, and the HUD DEMO DND checkbox is
  disabled when unsupported.
- **Captions are always thermal-gated** — `obs-clip captions` checks `thermal_guard_c`
  (refuses within 2 °C) before spawning local whisper whether or not `--burn` is passed;
  only a `--burn` re-encode was gated in earlier waves.
- **`ws_host` / `ws_port` in `config.toml` are read** — address precedence is
  `OBS_WS_HOST`/`OBS_WS_PORT` env > `config.toml` `ws_host`/`ws_port` > OBS
  `config.json` `server_port` > `127.0.0.1:4455`.
- **`appimage` expands `~/`** — `OBS_APPIMAGE` env > `config.toml` `appimage` (leading
  `~/` expanded via `$HOME`) > newest `~/Applications/OBS-Studio-Rust-*.AppImage`.
- **Profile edits only while OBS is closed** — `obs-rust apply-profile` and the HUD's FIX
  ENCODER action refuse while `obs-studio-rust` is running (OBS rewrites `user.ini` and the
  profile files on exit). `apply-profile` backs existing files up to
  `*.bak-<unix_ts>` before atomic writes, and is a semantic no-op when the profile already
  matches the preset (`recordEncoder.json` compared as parsed JSON, so OBS/hand formatting is
  preserved). FIX ENCODER applies the default preset when the encoder is missing/none, and
  for `obs_x264` applies `x264-1080` only when the profile does not match `x264-1080`
  (hidden when it matches — `x264-1080` is intentional). VAAPI HEVC Main10 needs the integer
  `"profile": 2` in `recordEncoder.json` (strings parse to 0 →
  `No usable encoding profile found`). 10-bit needs `[Video] ColorFormat=P010`
  (`apply-profile` sets it); HEVC Main-10 playback requires a 10-bit-capable decoder;
  `obs-clip web` export re-encodes to H.264 8-bit for publishing.
- **Live chapters live in `active-chapters.json`** (state dir) while recording; they move to
  `<stem>.chapters.json` next to the recording on stop, and the active file is removed.
  `autocut`/`bundle` read the sidecar or embedded ffprobe chapters.
- **Disk guard** — `disk_free_gb`/`disk_low` come from the recordings directory
  (`videos_dir`); below 10 GiB (`DISK_LOW_GB`) `StartRecord` is refused unless explicitly
  forced (`--force` / `force: true`), and the HUD header chip turns red while REC warns.
  `obs-ws selftest` reports the same disk check plus zero HUD listening sockets.
- **`obs-ws mcp` stays 2 tools** — `tools/list` must stay under the 900-byte schema budget
  (`obs-ws selftest` enforces it); add ops to `obs_ctl` and document them in `obs_help`
  rather than adding tools.
- **Wave 11 HUD fields are optional** — `get_state` may add `sources` and
  `auto_stop_remaining_s`; `run_action` may add `source_toggle` and `max_minutes` on
  `record`. The HUD must ignore absent fields and older backends must ignore extra keys.

## Live pitfalls (Wave 12 diagnostics, 2026-12-31 evening)

- **Profile silently reset to a fresh `HUD_Game` default** — OBS resolves `[Basic]
  ProfileDir` to `basic/profiles/<ProfileDir>/`, not `Profile`. `user.ini` had
  `Profile=HUD Game` + `ProfileDir=HUD_Game` while the tuned files sat in `HUD Game/`, so
  OBS created a fresh default `HUD_Game/` (1920×1080@30, 1280×720 output, Simple mode,
  `RecFilePath=/home/<user>`, encoder none/x264). Symptom: RECORD works but clips land in
  `~` (HUD clips list empty) and PAUSE silently stops working. Detect via `obs-ws doctor`:
  `encoders.profile_dir` ends in `HUD_Game`, `record_encoder` is not the expected `obs_x264`
  (shipped `x264-1080`) or `hevc_ffmpeg_vaapi_tex` (`vaapi-hevc`), `record_dir` is not
  `~/Videos/OBS-Rust`, `record_dir_ok: false`. Fix with OBS closed: copy
  `profiles/HUD Game/basic.ini` (with the user's absolute Videos path) +
  `recordEncoder.json` into the live `basic/profiles/<ProfileDir>/`, or run `obs-rust
  apply-profile --preset x264-1080 --dry-run` (or `vaapi-hevc`) then for real.
- **OBS does not expand `$HOME` in output paths** — a profile with
  `FilePath=$HOME/Videos/OBS-Rust` logs `Recording stopped because of bad output path`
  (or saves to the wrong place). Repo `profiles/HUD Game/basic.ini` now carries a
  `/home/user/...` placeholder; users must write their real absolute path (via `obs-rust
  apply-profile`, which writes `videos_dir`).
- **PAUSE works only on the tuned profile** (Advanced / MKV — `x264-1080` or VAAPI HEVC). Verified:
  `outputPaused:true` and `outputBytes` frozen. With a default Simple/hybrid profile
  `ToggleRecordPause` reports success but `GetRecordStatus` stays `outputPaused=false` and
  bytes keep growing (OBS limitation). Wave 12 `obs-ws pause` returns an error in that case.
- **New diagnostics fields (Wave 12)** — `get_state` adds `record_dir` (actual OBS recording
  path) and `record_dir_ok` (bool; HUD shows amber `REC DIR !` chip when false), plus
  `dnd_supported` / `dnd_active`; `doctor` adds `record_dir`, `record_dir_ok`, `dnd`.
- **Open-folder executable lookup** — `open_folder` / `open_path` search `xdg-open` on `PATH`,
  then `/usr/bin`, `/usr/sbin`, `/bin`, then `gio`.
- **HUD UX overhaul (parallel Wave 12)** — layout fits 1100×863, styled select/checkbox,
  2 compact transport rows with labels, shortcut hint `R record · P pause · 1–4 window size
  · +/− zoom`, PREVIEW S/M/L/WIDE tags, and a disabled DEMO DND checkbox when
  `dnd_supported` is false.

- **iGPU-saturated game capture starves VAAPI HEVC 1440p60** — with a game running, the
  Strix Halo Radeon 8060S hits its 85 W cap; VAAPI HEVC Main10 1440p60 CQP 20 dropped
  **4421/7628 frames** (58.0 % encoding lag, 7.0 % render lag, 47 Mbps / 753 MB for 127 s).
  CPU x264 veryfast 1080p60 CRF 18 high ran at **5.4× realtime idle with 0 skipped frames**
  in a 6 s test. Safe gameplay default on Strix Halo: preset `x264-1080` →
  `[AdvOut] Encoder=obs_x264, RecEncoder=obs_x264`, `[Video] ColorFormat=NV12`,
  `recordEncoder.json = {"rate_control":"CRF","crf":18,"preset":"veryfast","profile":"high",
  "keyint_sec":2,"tune":""}`. Keep VAAPI HEVC 1440p60 for non-game scenes or when the iGPU
  budget allows (preview off, bitrate/keyint tuning).
- **OutputCX/OutputCY vs BaseCX/BaseCY** — `BaseCX/BaseCY` (2560×1440) is the capture canvas;
  `OutputCX/OutputCY` is the recording output OBS encodes and records: `1920×1080` for
  `x264-1080` (scaled) and `2560×1440` for `x264-1440` (equals Base, no rescale).
  `apply-profile --preset x264-1080` / `x264-1440` set only `OutputCX/OutputCY` and leave
  `BaseCX/BaseCY` untouched; the VAAPI/NVENC presets leave `OutputCX/OutputCY` as they are.
  Do not shrink BaseCX/BaseCY to get 1080p — that changes the canvas and the capture transform.
- **x264-1440 desktop/demo preset (Wave 20)** — same `obs_x264` JSON as `x264-1080`
  (`CRF 18 veryfast high`, NV12, 2 s keyint) but `OutputCX/OutputCY=2560/1440` (base, no
  rescale) and **no replay-buffer keys** — use it for desktop / browser / CRM / Hermes
  demos on a quiet machine (no game on the iGPU); `x264-1080` remains the gameplay default
  and `DEFAULT_PROFILE_PRESET`.
- **Global record keys F1/F2 must be Hyprland binds, not OBS hotkeys** — on Wayland OBS's own
  hotkeys (`[Hotkeys] OBSBasic.StartRecording/StopRecording` in `basic.ini`) only fire while
  the OBS window has keyboard focus, so pressing F1/F2 during a game does nothing. Add
  compositor-level binds in `~/.config/hypr/bindings.lua`:
  `o.bind("F1", "OBS Rust: start recording (global)", "/home/<user>/.local/bin/obs-ws start-record")`
  and F2 -> `obs-ws stop-record`, then `hyprctl reload` and confirm with `hyprctl binds -j`.
  Hyprland consumes F1/F2 for every app (games never see them).


## Replay buffer notes (Wave 19 live check, corrected Wave 22, 2027-01-02)

- **`RecRB=false` makes the replay buffer unavailable** — with the profile at that time
  (`HUD_Game/basic.ini` had `RecRB=false` in `[AdvOut]` and `[SimpleOutput]`),
  `StartReplayBuffer` / `StopReplayBuffer` / `ToggleReplayBuffer` / `SaveReplayBuffer` /
  `GetLastReplayBufferReplay` all return `code 604 "Replay buffer is not available."`.
  `obs-ws replay start` exits 1 with `{"ok":false,...,"requestStatus":{"code":604,...}}`.
- **There is no `GetReplayBufferState` in obs-websocket v5** — the state request is
  `GetReplayBufferStatus` (added v5.0.0) and its response has exactly **one** field,
  `outputActive` (bool); there is no `outputBytes`. Calling `GetReplayBufferState` returns
  `code 204 "Your request type is not valid."` whether or not the buffer is active (that
  was the Wave 22 bug: `replay start`/`save`/`stop` worked but `replay state` always
  failed). Events `ReplayBufferStateChanged` and `ReplayBufferSaved` exist.
  `obs-ws replay state` now returns `{"outputActive": bool}` from
  `GetReplayBufferStatus`; `get_state.replay` and the HUD **SAVE REPLAY** gate use that
  bool only.
- **Starting a recording does NOT create/activate the replay buffer** — in the live check a
  20.7 s `obs-ws start-record` take (`~3.2 MB`, `~/Videos/OBS-Rust/2027-01-02 11-52-01.mkv`)
  ran with `GetRecordStatus.outputActive: true`; during it `replay start`, `replay state`,
  `replay save` and `replay last` still returned the same 604/204 responses and no `Replay*`
  file was written. Enable the replay keys in the active profile (OBS closed) first:
  `RecRB=true`, `RecRBTime=60`, `RecRBSize=1024`, `RecRBPrefix=Replay` in **both**
  `[AdvOut]` and `[SimpleOutput]` — `obs-rust apply-profile --preset x264-1080` writes them
  (override lookback with `--replay-buffer <sec>`), then restart OBS.
- **Saving on an enabled profile** — `obs-ws replay save` calls `SaveReplayBuffer` then
  `GetLastReplayBufferReplay` and prints `saved_path` (null when the follow-up is
  unavailable); saved clips use `RecRBPrefix=Replay` in the recording dir
  (`~/Videos/OBS-Rust`). `obs-ws replay state` returns only `{"outputActive": bool}`
  (`GetReplayBufferStatus` — no byte counter).
- `obs-ws stream state` works while idle (`outputActive:false`, all counters 0) and returns
  the 8-field `GetStreamStatus` projection; streaming itself was not tested (no stream
  service configured).

## Wave 23 notes (replay ergonomics, instant share, Take-QA, 2027-01-02 live check)

- **F3 global replay save** — `hypr/obs.lua` + live `~/.config/hypr/bindings.lua` bind
  `o.bind("F3", "OBS Rust: save replay buffer (global)", "obs-ws replay save")` next to
  F1/F2; `hyprctl reload` + `hyprctl binds -j` shows the F3 entry. On success `obs-ws`
  runs `notify-send -a "OBS Studio Rust" "Replay saved" <basename>` — the body is the
  filename only, never a path (`replay_saved_toast_body` unit-tested); a missing
  `notify-send` is ignored. `SaveReplayBuffer` finalizes asynchronously: `replay_action_with`
  polls `GetLastReplayBufferReplay` up to 8 × 150 ms when the first reply has no
  `savedReplayPath` (live save printed `saved_path: .../Replay 2027-01-02 13-29-37.mkv`).
- **Replay autostart** — `config.example.toml` `[replay] auto_start = true`. The tiny
  `parse_toml_kv` reader is flat (ignores section headers), so it reads `auto_start` like
  `[demo] dnd_on_record`; keep section keys unique. `obs-rust` appends
  `--startreplaybuffer` only when the active profile's `[AdvOut]`/`[SimpleOutput]` `RecRB=true`
  (mode-aware: Advanced→AdvOut, Simple→SimpleOutput) AND `auto_start` is truthy AND the
  user didn't already pass the flag. `obs-rust --print` shows the final args; launched
  process: `obs-studio-rust-gui --startreplaybuffer`; `obs-ws replay state` immediately
  reported `{"outputActive":true}`. OBS-Studio-Rust `--help` lists `--startreplaybuffer`.
  `obs-open` goes through `obs-rust-app` (symlink to `obs-rust`), so it inherits the flag.
- **`wl-copy` blocks forever if stderr is piped** — `wl-copy -t text/uri-list` forks a
  background clipboard-serving child that inherits open pipes. `Command::wait_with_output()`
  with `stderr(Stdio::piped())` never sees EOF (first live `replay-quick --copy` hung until
  timeout even though the MP4 was already written). `copy_to_clipboard` now uses
  `stdout/stderr = null`, writes stdin then drops it, and `wait()`s only the parent; `--copy`
  returns immediately and `wl-paste -t text/uri-list` shows
  `file:///…/Replay%202027-01-02%2013-36-39-quick.mp4` (spaces `%20`-encoded).
- **`GetStats` on OBS-Studio-Rust (1.1.3-beta.20261230)** returns
  `outputSkippedFrames`, `outputTotalFrames`, `renderSkippedFrames`, `renderTotalFrames`,
  `activeFps`, `averageFrameRenderTime`, `cpuUsage`, `memoryUsage`, `availableDiskSpace`
  (plus a large `gpuAcceleration` object); `GetRecordStatus` returns `outputDuration` (ms)
  and `outputTimecode`. Take-QA reads both + `tctl_c()` right before `StopRecord`:
  `qa: {duration_ms, skipped_frames, total_frames, render_lag_pct, tctl_c}` — missing fields
  stay JSON `null`, `render_lag_pct = renderSkippedFrames/renderTotalFrames*100` (null when
  total is 0). Live 10 s x264-1080 take: `duration_ms: 9449`, `skipped_frames: 0`,
  `total_frames: 793`, `render_lag_pct: 0.0`, `tctl_c: 41.375` (pre-stop GetStats was
  `0/780` output frames, `0/794` render frames). `qa_summary` renders
  `10.2s · 0/615 frames skipped · 0.00% render lag · Tctl 48.6°C` for the HUD last-output
  banner and HUD/`obs-rec` stop toasts.
- **Instant share exports live sizes** — `obs-clip gif <10 s x264-1080 mkv> --fps 10
  --width 640 --start 0 --end 3` → 125 922 B (0.34 s wall); `obs-clip web <clip> --max-mb 1`
  → 765 401 B (`video_kbps: 536`, duration 10.35 s, formula
  `(1*8192*0.92/10.35)-192 = 536` kbps floor; audio AAC 192k); `obs-clip replay-quick
  --last 5 --max-mb 2 --copy` on a live replay saved `Replay … 13-36-39.mkv`, trimmed
  `start_s: 3.884`, `trimmed_s: 5.0`, `video_kbps: 2822` → 1 577 783 B quick MP4 and
  `copied: true`. `gif` and `replay-quick` call `heavy_gate_named(..., true)` like
  web/blur/sheet; `--copy` is explicit only (never implicit on gif/web/replay-quick).
- **HUD COPY FILE + QA banner** — last-output bar adds `COPY FILE` (`copy_path`, confined to
  `videos_dir` with `OPEN_PATH_EXTS` incl. `gif`, calls `copy_to_clipboard`); a successful
  stop receipt with `qa` populates the banner with filename + QA summary and sets `output`
  to the stopped recording so COPY FILE / OPEN OUTPUT work on it. `studio/index.html` passes
  node `--check` and the CI forbidden-token guards.
- Do NOT use the old `wait_with_output` pattern for `wl-copy`, and never disable input
  devices in demo/test scripts (use the uinput FIFO pointer or none).

## Wave 24 notes (privacy Cover Panic + timed multi-box blur, 2027-01-02 live check)

- **Cover panic state lives in `<state_dir>/cover.state.json`** — `obs-ws cover on` writes
  `{version, covered:true, done:false, cover_scene:"Cover", saved_scene, audio:[{name,muted}]}`
  BEFORE `CreateScene`/`SetCurrentProgramScene`/`SetInputMute`; `off` rewrites it
  `{covered:false, done:true, restored_scene, restored_audio}` (not deleted). `status`/`toggle`
  read only the file (no OBS query), so a stale `covered:true` after a crash still lets
  `cover off` restore the saved scene + mutes. Calling `cover on` while already covered is
  idempotent and never overwrites `saved_scene` with `"Cover"`. Empty `Cover` scene renders
  black; `CreateScene` is only called when `GetSceneList` lacks it (live second ON reports
  `created_scene:false`). Live baseline `Scene` + Desktop Audio unmuted/Mic/Aux muted restored
  exactly; `--pause` only pauses when `GetRecordStatus.outputActive` is true (idle → `paused:false`).
- **F4 global cover bind** — `hypr/obs.lua` + live `~/.config/hypr/bindings.lua` bind
  `o.bind("F4", "OBS Rust: privacy cover toggle (global)", "obs-ws cover toggle")` next to
  F1–F3; `hyprctl reload` + `hyprctl binds -j` shows F4. Remember `HYPRLAND_INSTANCE_SIGNATURE`
  is not exported in unattended shells: set it from `/run/user/1000/hypr/*` before `hyprctl`.
- **MCP budget stays small** — adding `cover` to `obs_ctl`'s enum + description brings
  `tools/list` to 661 bytes (budget < 900; 2 tools, enum len 15 — update the test when ops change).
- **Blur filtergraph labels** — single untimed box keeps the exact legacy string
  `[0:v]split=2[base][tmp];...overlay=x:y,format=nv12,hwupload[v]`; multiple/timed boxes use
  `[0:v]split=N+1[base][t0]..[tN];[t0]crop...,boxblur=16:2[b0];...[base][b0]overlay=x:y[v0];[v0][b1]overlay=x:y:enable='between(t,s,e)'[v1];...;[vN]format=nv12,hwupload[v]`.
  FFmpeg `enable` needs the single-quoted expression as one argv item (`-filter_complex` arg),
  which `Command` passes literally; keep `@start-end` start < end (reject equals/negative).
  `--pick` shells `slurp -f "%x:%y:%w:%h"`; missing binary → `slurp not found at ...`; cancelled
  pick → `slurp cancelled or failed: no region selected`. Live synthetic 3 s 640×360 clip:
  2 boxes (one timed) 585 809 B; positional form 584 820 B; both h264+aac 3.0 s; deleted after.
- **HUD COVER** — `studio/index.html` has `#btnCover` (amber `warn active` + `■ COVER ON` when
  `get_state.covered` is true), `toggleCover()` sends `{action:"cover", mode:"toggle"}`, and
  `C` toggles when not typing. `get_state` attaches `covered` + `cover` from the state file
  even when OBS is offline. Do not add `#fff`/pink/purple or `fetch(` to the HUD — CI guards.
