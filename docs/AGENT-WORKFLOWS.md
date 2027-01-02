# Agent & Computer-Use Workflows (Omarchy + OBS-Studio-Rust + Hermes)

This stack connects three layers into one human- and agent-friendly video studio:

```
  Omarchy OS (Hyprland + Quickshell bar + obs.slice + portal drop-in)
       ↕
  OBS-Studio-Rust + 100% Rust CLI (`obs-ws`, `obs-rec`, `obs-size`, `obs-clip`, `obs-ws mcp`)
  + optional native Tauri v2 Studio HUD (`obs-studio-hud`, in-process IPC, zero ports)
       ↕
  Hermes Agent (or any MCP / computer-use agent — model-agnostic)
```

## Model choice (agent-agnostic)

Every tool here speaks standard **JSON-RPC 2.0 MCP** (`obs-ws mcp`), CLI JSON (`obs-ws doctor`,
`obs-ws selftest`, `obs-clip`, …), or the optional Hermes standalone plugin (`hermes-plugin/`).
You can connect **any** model or agent:

- **Recommended fast / low-cost default:** **DeepSeek V4.1 Flash (`deepseek/deepseek-v4.1-flash-1214`)** — fast tool calling, low cost per demo/editing run, ideal for routine capture, chaptering, clipping, and CI checks.
- **Any other model works identically:** Gemini, Claude, GPT, or local Ollama / llama.cpp models — swap only your Hermes/MCP host model config; zero code changes here.

## Connecting Hermes or any MCP client

### Option A — Native Rust MCP Server (2 lean tools, zero Python, zero extra ports)

Add to your Hermes (`~/.hermes/config.yaml` `mcp_servers`) or any MCP client config:

```json
{
  "mcpServers": {
    "obs-rust": {
      "command": "obs-ws",
      "args": ["mcp"]
    }
  }
}
```

By default `obs-ws mcp` exposes **only 2 tools** (~110 schema tokens total) over a persistent
localhost obs-websocket session with single-line JSON responses:

- `obs_ctl` — unified dispatcher: `{op, arg?, args?}` where `op` is one of
  `status | audio | doctor | repair | record | pause | cover | stream | replay | scene | chapter | preview | window | clip | apply_profile`.
  - `status` — JSON snapshot (reachable, record, stats, scene, capture, audio, disk).
  - `audio [name]` — list audio inputs + mute states (omit `arg`), or mute/unmute the named
    input with `args {muted:true|false}` (omit `muted` to toggle).
  - `doctor` — **read-only** JSON health probe (OBS WS, capture dimensions, stale portal
    detection, GPU/encoders incl. `encoders.profile_dir`/`record_encoder`, `record_dir` /
    `record_dir_ok`, `dnd`, paths, disk; redacts secrets/tokens). It changes nothing.
  - `repair` — restarts a stale `xdg-desktop-portal-hyprland` (only when older than
    PipeWire), fits the capture source to canvas (`OBS_BOUNDS_SCALE_INNER`), opens the picker
    and focuses OBS. Offline, it still reconnects a stale portal before reporting OBS offline.
  - `record [start|stop|toggle]` (`args {demo:true}` arms notification DND with the
    recording via `omarchy-shell notifications setDnd on` → `makoctl` → `dunstctl`),
    `pause` (errors on non-Advanced/MKV profiles), `cover [on|off|toggle|status]`
    (`args {pause:true}` also pauses an active recording; `on` snapshots the program scene +
    every audio input's mute state to `<state_dir>/cover.state.json`, switches to the empty
    `Cover` scene and mutes all audio; `off` restores scene + exact mute states; recording
    keeps rolling while covered), `scene [name]`, `chapter <label>`, `preview [out.png]`.
  - `window` — `open | close | move | hud`, `size small|medium|large|full|+|-`,
    `zoom +|-|0|N` (live theme override — works while recording; only the legacy
    `--restart` fallback restarts OBS and is recording-guarded).
  - `clip <op> [path]` — `list | probe | remux | web | vertical | blur | sheet | autocut |
    trim | bundle | captions` with args `{op, path?, region?, boxes?, pick?, res?, start?,
    end?, web?, vertical?, burn?, model?}` (`boxes` = repeatable `x:y:w:h[@start-end]` blur
    boxes, `pick:true` = `slurp` region picker; `model` passes a `ggml-*.bin` path to
    `captions`).
  - `apply_profile [preset]` — write encoder preset `vaapi-hevc | vaapi-h264 | nvenc |
    x264-1080 | x264-1440` (default `x264-1080` = safe gameplay default on Strix Halo:
    `obs_x264` veryfast CRF 18 high, NV12, OutputCX/CY 1920/1080; `x264-1440` = same x264
    settings at OutputCX/CY 2560/1440 = base canvas for desktop/demo capture on a quiet
    machine, no rescale, no replay buffer; `vaapi-hevc` = no-game iGPU path)
    into the active OBS profile with `*.bak-<ts>` backups; args `{preset?, dry_run?}`;
    refuses while OBS is running; a matching profile is a semantic no-op.
- `obs_help` — terse `obs_ctl` usage and examples (lazy reference; no schema bloat).

`obs-ws mcp --full` opts into 8 separate tools (`obs_doctor`, `obs_repair`, `obs_status`,
`obs_record`, `obs_scene`, `obs_chapter`, `obs_window`, `obs_clip`) for clients that prefer
one tool per verb. `obs-ws selftest` (CLI) verifies the 2-tool schema stays under its byte
budget. Example 2-tool calls:

```json
{"name": "obs_ctl", "arguments": {"op": "doctor"}}
{"name": "obs_ctl", "arguments": {"op": "audio", "arg": "Mic/Aux", "args": {"muted": true}}}
{"name": "obs_ctl", "arguments": {"op": "window", "arg": "hud"}}
{"name": "obs_ctl", "arguments": {"op": "cover", "arg": "toggle"}}
{"name": "obs_ctl", "arguments": {"op": "cover", "arg": "status"}}
{"name": "obs_ctl", "arguments": {"op": "clip", "args": {"op": "blur", "path": "clip.mkv", "boxes": ["10:20:300:400", "500:60:200:120@2-5"]}}}
{"name": "obs_ctl", "arguments": {"op": "clip", "args": {"op": "bundle", "path": "clip.mkv", "vertical": true}}}
{"name": "obs_ctl", "arguments": {"op": "clip", "args": {"op": "captions", "path": "clip.mkv", "burn": true}}}
{"name": "obs_ctl", "arguments": {"op": "apply_profile", "args": {"preset": "vaapi-hevc", "dry_run": true}}}
```

### Option B — Hermes Plugin (catalog / standalone)

```bash
hermes plugins install MCPVOT/obs-rust-omarchy --subdir hermes-plugin --force --enable
```

Exposes thin Python shims over the Rust CLI: `obs_rust_status`, `obs_rust_record`,
`obs_rust_sources`, `obs_rust_studio` (`doctor` / `repair` / `chapter` / `scene`),
`obs_rust_window` (`open` / `close` / `move` / `size` / `zoom` / `hud`), and `obs_rust_clip`
(incl. `captions` with optional `model`). Install the repo assets with `obs-rust setup`
(config.toml, obs.slice, portal drop-in, HUD desktop entry; theme/profile/hypr are copied
separately) — see `docs/WORKFLOWS.md` A.

## One-command workflows to give your agent

### 1. Fix black preview & prepare display (CLI + Computer-Use handoff)
1. Agent runs `obs_ctl {op:"doctor"}` (or `obs-ws doctor`) — read-only JSON: it reports
   reachability, capture size, `portal_stale_after_pipewire_restart`, disk,
   `encoders.profile_dir`/`record_encoder`, `record_dir`/`record_dir_ok` and `dnd`, but
   changes nothing.
2. If `portal_stale_after_pipewire_restart: true` or capture is `0×0`, agent runs
   `obs_ctl {op:"repair"}` (or `obs-ws repair`) — reconnects `xdg-desktop-portal-hyprland`,
   fits source bounds to canvas, opens OBS Properties dialog and focuses OBS. (Offline, it
   still reconnects a stale portal first.)
3. **Human / computer-use consent step:** in the OBS Properties dialog click **Open Selector**
   → **Outputs** tab → click your display thumbnail → press **Share** (bottom-right) → click
   **OK**. (Wayland ScreenCast requires explicit picker confirmation.)
4. Agent re-runs `doctor` and verifies non-zero dimensions (e.g. `2560×1440`) and grabs a live
   preview via `obs_ctl {op:"preview"}` or the native zero-port Studio HUD (`obs-studio-hud`).
   If `record_dir_ok` is false or `encoders.profile_dir` ends in `HUD_Game`, run recipe 5
   (apply-profile repair) before recording.
5. Optional health proof: `obs-ws selftest` → JSON scorecard (`setup_dry_run`, `mcp_stdio`,
   `clip_list`, `disk_free`, `hud_port_free`).

### 2. Record a product / CRM showcase demo
> *"Call `obs_ctl doctor`, resize OBS to compact (`window` size `small`), switch to my Demo
> scene, start recording, drop chapter markers when I call out sections, pause when I ask,
> stop when I say done, then run `obs_ctl clip bundle` to export a clean 1080p VAAPI H.264
> MP4, contact sheet, and rebased `chapters.md`, plus `obs_ctl clip captions` for local
> subtitles."*

1. `obs_ctl doctor` → confirm `record_dir_ok: true`, the expected encoder (shipped
   `x264-1080` → `obs_x264`; `--preset vaapi-hevc` → `hevc_ffmpeg_vaapi_tex` for the
   no-game iGPU), `disk_low: false`.
2. `obs_ctl {op:"window", arg:"size", args:{size:"small"}}` (or `obs-size small`),
   `obs_ctl {op:"scene", arg:"Demo"}`.
3. `obs_ctl {op:"record", arg:"start"}` (or HUD `R`, `obs-rec --demo`). Demo DND arms
   `omarchy-shell` (then `makoctl`/`dunstctl`) when requested.
4. `obs_ctl {op:"chapter", arg:"..."}` markers; `obs_ctl {op:"pause"}` **only works on the
   tuned profile** (`Mode=Advanced`, MKV — `x264-1080` or VAAPI HEVC) — verify with
   `obs-ws req GetRecordStatus` (`outputPaused:true`, `outputBytes` frozen). On a default
   Simple/hybrid profile pause is a silent no-op; `obs-ws pause` / `obs_ctl pause` errors
   (Wave 12).
5. Stop → file lands in `~/Videos/OBS-Rust` (`obs-clip list`). If clips land in `~`, see
   recipe 5. Then `obs_ctl {op:"clip", args:{op:"bundle", path:"<clip.mkv>"}}`.

Live chapter markers accumulate in `<state_dir>/active-chapters.json` while recording and are
finalized to `<stem>.chapters.json` on stop. `obs-rec` and every record start/stop path
(`record_action_with`) writes `obs-rec.state` for the Omarchy bar widget.

### 3. Redact sensitive info & create social clips
> *"Blur the sidebar region (`obs_ctl clip` → `{op:'blur', path, region:'0:80:320:900'}`),
> export a 9:16 vertical clip (`{op:'vertical'}`), trim the intro (`{op:'trim', start:'00:05',
> end:'01:10'}`), and verify both outputs with `{op:'probe'}`."*

Mute a noisy input first if needed: `obs_ctl {op:"audio", arg:"Mic/Aux", args:{muted:true}}`.

### 4. Studio HUD (human-friendly native Tauri v2 cockpit — zero open ports)
Run `obs-studio-hud` (or `obs_ctl {op:"window", arg:"hud"}`, or the right side of the Omarchy
bar widget) to launch the native Rust Tauri v2 app (zero HTTP server, zero Node/npm, direct
in-process Rust IPC via `window.__TAURI__.core.invoke`) with:
- Live display preview with **S / M / L / WIDE** sizing right on the main page
- One-click **REPAIR PORTAL + PICK DISPLAY** (offline repair still reconnects a stale
  portal), **RECORD / PAUSE / CHAPTER / RETAKE**, **DEMO DND** (disabled when
  `dnd_supported` is false; always restored on stop), **SIZE S/M/L/FULL**, **CLOSE OBS**,
  and **CLIPS & GPU EXPORT**
- **Audio Mixer** mute buttons, a **Disk** chip with a low-disk REC guard, an amber
  **`REC DIR !`** chip when `record_dir_ok` is false (wrong/reset profile output path), and
  an active **Profile · Encoder** badge with a 1-click amber **FIX ENCODER** button (enabled
  only while OBS is closed; missing/none → default preset, `obs_x264` → `x264-1080` only if
  the profile does not match; `profile_preset` in `get_state` tells the HUD when it matches)
  and live zoom buttons that work while recording (no guard/restart)
- Clip rows with `AUTO-CUT`, `BUNDLE`, `CAPTIONS`, `REMUX MP4`, `WEB 1080P`, `9:16 VERTICAL`,
  `SHEET QA`, plus inline **TRIM** and **BLUR** drawers inside the card (no `window.prompt`),
  busy/disabled feedback while long GPU actions run (the active row shows `clipping… OP · Ns`
  with elapsed seconds; `get_state.clip_progress` also drives it for MCP-started clips), an
  `OPEN FOLDER` button and a subtle `WHISPER READY / MISSING` pill from `d.whisper_ready`
- A last-output bar after `SHEET QA` / `BUNDLE` (or any clip export) with **VIEW SHEET**
  (opens the Contact-Sheet QA lightbox via `get_image_data_url`; filename label, `OPEN FILE`,
  `× CLOSE`, `Esc` closes), **VIEW CHAPTERS** (inline monospace `<pre>` loaded via
  `get_chapters_md`, also auto-opened when the receipt carries `chapters_md`, `textContent`
  only) and **OPEN OUTPUT** (`open_path` via `xdg-open`, confined to the
  recordings folder); `.png` clips in the list open straight into the lightbox
- Keyboard shortcuts when not typing in an input: `R` record, `P` pause, `1/2/3/4` OBS window
  Small/Medium/Large/Full, `+`/`-`/`0` HUD zoom, `Esc` closes the lightbox (shown as the hint
  `R record · P pause · 1–4 window size · +/− zoom`). Font-zoom buttons use the live theme
  override (enabled whenever OBS is reachable — works while recording, no guard/restart).
- Compact layout fits 1100×863: styled select/checkbox, 2 compact transport rows, PREVIEW
  S/M/L/WIDE tags, `get_state` exposes `record_dir`, `record_dir_ok`, `dnd_supported`,
  `dnd_active`.
- The `HERMES / MCP AGENTS` tab with a copy-ready `obs-ws mcp` config and demo prompt

### 5. Apply-profile repair (profile reset / clips landing in `~`)
Symptom: `obs-ws doctor` shows `encoders.profile_dir` ending in `HUD_Game` with an
unexpected `record_encoder` / `record_dir` = `/home/<user>`, recording saves to `~`
(`obs-clip list` stays empty), and pause silently stops working. OBS created a fresh
default profile because `user.ini` `ProfileDir=HUD_Game` did not match the tuned
`HUD Game/` folder. Fix:
1. `obs-close` (OBS rewrites `user.ini`/profile on exit; `apply-profile` refuses while OBS
   runs).
2. `obs-rust apply-profile --preset x264-1080 --dry-run` (or `vaapi-hevc` / `x264-1440`)
   → then run for real (backups to `*.bak-<ts>`; a matching profile is a semantic no-op).
   It writes `basic.ini` (Advanced, MKV, absolute `RecFilePath` from `videos_dir`) +
   `recordEncoder.json` for the chosen preset: `x264-1080` = `obs_x264` CRF 18 veryfast
   high, NV12, OutputCX/CY 1920/1080 (BaseCX/CY untouched); `x264-1440` = same x264
   settings at OutputCX/CY 2560/1440 = base canvas (no rescale, no replay buffer);
   `vaapi-hevc` = VAAPI HEVC Main10 integer profile 2, CQP 20, P010, 2 s keyint, 1440p.
3. Or copy `profiles/HUD Game/basic.ini` + `recordEncoder.json` into the live
   `basic/profiles/<ProfileDir>/`, replacing the `/home/user/...` placeholder with your
   absolute path.
4. Reopen OBS (`obs-open`/`obs-studio-hud`) → `obs-ws doctor`: `profile_dir` correct,
   `record_dir` = `~/Videos/OBS-Rust`, `record_dir_ok: true`, encoder `obs_x264`
   (`x264-1080`) or `hevc_ffmpeg_vaapi_tex` (`vaapi-hevc`).
5. Verify pause: start a take, `obs-ws pause`, `obs-ws req GetRecordStatus` →
   `outputPaused:true` and `outputBytes` frozen.

### 6. HUD operator quick reference
`obs-studio-hud` is the native zero-port Tauri v2 cockpit (`obs_ctl {op:"window", arg:"hud"}`
launches it). Operator loop: check REC DIR/Profile/Encoder/Disk chips → Repair if preview is
black → pick scene + `R` to record → `P` to pause (tuned profile only) → `+ CHAPTER` /
`MARK RETAKE` → stop → `AUTO-CUT` / `BUNDLE` / `CAPTIONS` / `SHEET QA` → `OPEN OUTPUT` (via
`open_path`, which looks up `xdg-open` on `PATH`, `/usr/bin`, `/usr/sbin`, `/bin`, then
`gio`). Demo DND checkbox is greyed out when no notification backend is present
(`dnd_supported: false`; on Omarchy 4.6 notifications are Quickshell: `omarchy-shell
notifications setDnd on|off`).

### 7. Record an app demo (Hermes / CRM / browser)

Which preset for what:

| You are recording… | Preset | Notes |
|---|---|---|
| a game (iGPU busy) | `x264-1080` (default) | CPU x264, 1920×1080 output from the 2560×1440 base |
| a desktop walkthrough, browser / CRM demo, Hermes/agent session | `x264-1440` | quiet machine: CPU x264 CRF 18 veryfast high, NV12, OutputCX/CY 2560×1440 = base canvas (no rescale), no replay buffer |
| a quiet-iGPU take at 1440p60 | `vaapi-hevc` | VAAPI HEVC Main10 (integer profile 2), CQP 20, P010 |
| anything on an NVIDIA GPU | `nvenc` | NVENC CQP 18 |

Pre-flight (agent, read-only):
1. **Thermals:** `sensors | grep Tctl` — start on a cool machine (no game running for a
   1440p x264 take); keep well under `thermal_guard_c` (default 87 °C) and stop the take if
   the host heats up.
2. **Disk:** `obs_ctl {op:"doctor"}` (or `obs-ws doctor`) → `disk_low: false`,
   `record_dir_ok: true`, and the encoder matches the preset you intend to use. Under
   10 GiB free `StartRecord` is refused unless forced.
3. **DND on:** `obs-rec --demo`, `[demo] dnd_on_record = true` in `config.toml`, or the HUD
   **DEMO DND** checkbox (CLI: `omarchy-shell notifications setDnd on`, fallbacks `makoctl`
   → `dunstctl`); stop restores DND only if demo armed it.
4. **Pick the preset by content** (table above). To switch: close OBS (`obs-close`) →
   `obs-rust apply-profile --preset x264-1440 --dry-run` → run for real → reopen OBS
   (`obs-open`). A matching profile is a semantic no-op; never run `apply-profile` while
   OBS is running.
5. **Privacy rule (non-negotiable):** never record a screen showing tokens, passwords, API
   keys, or customer data. Use a test profile / demo account, close secret windows and
   tabs, or redact afterwards with `obs-clip blur <clip.mkv> x:y:w:h` / repeatable `--box
   x:y:w:h[@start-end]` (HUD `BLUR` drawer). If something sensitive pops up live, hit **F4**
   (or `obs-ws cover toggle`, HUD **■ COVER**, `obs_ctl {op:"cover", arg:"toggle"}`) — see
   §8. **Confirm with the owner before recording their screen** — if you cannot confirm, do
   not record.

Record → chapters → stop → probe → export:
6. Optional scene/size: `obs_ctl {op:"scene", arg:"Demo"}`, `obs-size medium`.
7. Start: **F1** (global Hyprland bind, fires with any window focused) or `obs-rec`, HUD
   `R`, or `obs_ctl {op:"record", arg:"start"}`.
8. Label sections live: `obs_ctl {op:"chapter", arg:"Intro"}` / `obs-ws chapter "Feature
   walkthrough"`; mark mistakes `RETAKE — …` (autocut/bundle drops them automatically).
9. Stop: **F2** or `obs_ctl {op:"record", arg:"stop"}`. The file lands in
   `~/Videos/OBS-Rust` with its `<stem>.chapters.json` sidecar.
10. Probe: `obs-clip probe <clip.mkv>` (or `obs_ctl {op:"clip", args:{op:"probe", path}}`)
    → confirm 2560×1440/60 H.264, fps, duration and audio before publishing.
11. Export web: `obs-clip web <clip.mkv>` → 1080p H.264 MP4 for publishing, or
    `obs-clip bundle <clip.mkv>` → web MP4 + contact sheet + rebased `chapters.md`
    (`--vertical` for 9:16, `obs-clip captions <clip.mkv> [--burn]` for subtitles).

### 8. Privacy cover panic (F4) + multi-box / timed blur

Cover panic — hide the screen and audio instantly, then resume exactly where you were:
1. **Trigger:** **F4** (global Hyprland bind → `obs-ws cover toggle`), HUD **■ COVER**
   (amber **■ COVER ON** while active, shortcut `C`), `obs-ws cover toggle`, or
   `obs_ctl {op:"cover", arg:"toggle"}`.
2. **What ON does:** snapshots the current program scene + every audio input's mute state
   into `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/cover.state.json` (no secrets:
   scene name + input names/mute booleans only), ensures the **`Cover`** scene exists
   (`CreateScene` when missing; empty scene = black), switches the program scene to `Cover`
   and mutes every audio input. Recording **keeps rolling** — the sensitive moment is
   black/silent in the clip; add `--pause` (`args {pause:true}`) only if you want the take
   paused too.
3. **Status:** `obs-ws cover status` / `obs_ctl {op:"cover", arg:"status"}` →
   `{covered:true, scene:"Cover", muted:[...]}` or `{covered:false}`.
4. **Trigger again / OFF:** restores the saved program scene and each input's **exact**
   prior mute state (`GetCurrentProgramScene`/`SetCurrentProgramScene`,
   `GetInputMute`/`SetInputMute`), then marks the state file `{covered:false, done:true}`.
5. **Never** disable physical input devices (no `hl.device enabled=false` on mouse/keyboard)
   in cover/test scripts — that locks the owner out.

Post-hoc blur — multiple boxes and time windows:
- `obs-clip blur <file> <x:y:w:h>` — legacy single positional box (still supported).
- `obs-clip blur <file> --box 10:20:300:400 --box 500:60:200:120@2-5` — repeatable
  `--box`; `@start-end` (seconds) adds `enable='between(t,start,end)'` to that overlay so
  the blur only appears in that time window; boxes are compiled into one FFmpeg
  `-filter_complex` (`split` → `crop`+`boxblur=16:2` per box → chained `overlay` →
  `format=nv12,hwupload`). Thermal gate (`thermal_guard_c`) still applies.
- `obs-clip blur <file> --pick` — runs `slurp -f "%x:%y:%w:%h"` on Hyprland to draw the box
  interactively (clear error when `slurp` is missing or the pick is cancelled); can be
  combined with `--box` flags.
- MCP: `obs_ctl {op:"clip", args:{op:"blur", path, boxes:["x:y:w:h", "x:y:w:h@2-5"], pick:false}}`.
