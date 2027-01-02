# Studio workflow — product demos, showcases & post-processing

Turn **OBS-Studio-Rust + Rust CLI (`obs-ws`/`obs-clip`) + GPU FFmpeg (VAAPI/NVENC) + the
native Tauri v2 Studio HUD + local whisper.cpp** into a fast, repeatable workflow for
recording software demos, tutorials, and feature showcases without heavy NLE overhead.
Everything is local: zero hosted server, zero HTTP server, zero listening companion ports.

## 1. Pre-flight (before hitting record)

1. Run `obs-ws doctor` — a **read-only** JSON probe: confirm OBS is running, capture
   dimensions are non-zero (not `0×0`), the portal is not stale, the audio input state
   matches the take, `record_dir_ok` is true (actual OBS recording dir == `videos_dir`),
   `disk_free_gb` is healthy, and `dnd` reports the notification backend. `doctor` never
   repairs anything; if it reports `portal_stale_after_pipewire_restart` or `0×0`, run
   `obs-ws repair` and complete the picker (see `docs/WORKFLOWS.md` B). If
   `record_dir_ok` is false or `encoders.profile_dir` ends in `HUD_Game`, OBS reset your
   profile — see step 2b / `docs/WORKFLOWS.md` G.
2. Confirm the encoder is intentional: `obs-ws doctor` reports the configured encoder. On
   Strix Halo the safe gameplay default is `x264-1080` (`obs_x264`, veryfast CRF 18 1080p60);
   with a game running the iGPU hits its 85 W cap and VAAPI HEVC 1440p60 drops ~58 % of
   frames. For desk/demo capture on a quiet machine (no game), `--preset x264-1440` keeps
   x264 at the 2560×1440 base canvas (no rescale, no replay buffer). If the encoder is
   missing/`none`, close OBS and run
   `obs-rust apply-profile --preset x264-1080` (gameplay default; or `--preset x264-1440`
   for desktop/demo capture, `vaapi-hevc` for the no-game iGPU / `vaapi-h264` / `nvenc`;
   backs up the active profile files, refuses while OBS runs; a matching profile is a
   no-op).
   The HUD shows the active profile/encoder badge with a 1-click **FIX ENCODER** button
   (missing/none → default preset; `obs_x264` → `x264-1080` only when the profile does not
   match; hidden when it already matches; disabled while OBS runs). The profile must be
   `Mode=Advanced` + MKV for **PAUSE** to work (see §2) — `x264-1080` qualifies.
2b. If `doctor` showed the wrong profile dir (`.../profiles/HUD_Game`) or `record_dir_ok:
   false`, run the apply-profile repair *before* recording: close OBS → `obs-rust
   apply-profile --preset x264-1080 --dry-run` (or `vaapi-hevc`) → run for real → reopen →
   `doctor` shows `record_dir` = `~/Videos/OBS-Rust`, `record_dir_ok: true`. Never write
   `$HOME/...` into `basic.ini` — OBS does not expand it.
3. `obs-ws selftest` proves the stack end to end: `obs-rust setup --dry-run`, the 2-tool MCP
   byte budget, `obs-clip list`, disk space and zero HUD listening sockets.
4. Switch to your clean showcase scene:
   ```bash
   obs-ws scene "Demo-Clean"
   ```
5. Optional: size OBS instantly with `obs-size medium` (no restart), and launch
   `obs-studio-hud` for the live preview, telemetry and clip export dashboard.
6. Enable Demo DND / close private tabs and notifications so nothing leaks into the recording.
   `obs-rec --demo` (or the HUD **DEMO DND** toggle) arms do-not-disturb on start through
   `omarchy-shell notifications setDnd on` (falling back to `makoctl`, then `dunstctl`), writes
   the shared `demo-dnd.active` marker, and pulls DND on stop only when that marker exists —
   user-enabled DND is never clobbered. On Omarchy 4.6 only `omarchy-shell` is present
   (`makoctl` is not installed); the HUD disables the checkbox when `dnd_supported` is false.
   Mute microphone/other inputs live with `obs-ws mute` (list), `obs-ws mute Mic/Aux --on`, or
   the HUD **Audio Mixer** buttons.

## 2. Live recording with chapter markers

Start recording via keybind (`F1` = global start, works with any window focused;
`SUPER+ALT+O` toggles), the Omarchy bar widget (`○ OBS` → `● REC`), the native HUD (`R`),
or an agent (`obs_ctl {op:"record", arg:"start"}`).

While recording, drop markers live instead of hunting through timelines later:

```bash
obs-ws chapter "Intro — dashboard overview"
obs-ws chapter "Feature walkthrough"
obs-ws chapter "RETAKE — clean pass"
obs-ws chapter "RETAKE — bad take"     # removed automatically by autocut/bundle

# Pause/resume mid-take if you need to reset app state
obs-ws pause
```

PAUSE works **only** on the tuned profile (`Mode=Advanced`, `RecFormat2=mkv` — `x264-1080`,
`x264-1440` or VAAPI HEVC). With a default Simple/hybrid profile `ToggleRecordPause` reports success but
`GetRecordStatus` keeps `outputPaused=false` and `outputBytes` keeps growing (an OBS
limitation) — Wave 12 `obs-ws pause` returns an error in that case. Verify a real pause with
`obs-ws req GetRecordStatus` (`outputPaused:true` and `outputBytes` frozen).

Live markers are appended to `<state_dir>/active-chapters.json` (reset on record start).
Stop with `F2` (global stop), `SUPER+ALT+O` (toggle) or `obs_ctl {op:"record", arg:"stop"}`. Recordings save as
crash-safe `.mkv` (so even a hard crash never corrupts the file) into `~/Videos/OBS-Rust`
(check `record_dir` / `record_dir_ok` in `doctor`); `obs-rec` / the record stop
path finalizes `<stem>.chapters.json` next to the recording and removes the active sidecar.
Every record start/stop path (`record_action_with`: `obs-rec`, `obs-ws`, MCP and the HUD)
writes `<state_dir>/obs-rec.state` for the Omarchy bar widget, so the widget dot stays in
sync across all surfaces. `StartRecord` is also refused when `disk_low` is true (under
10 GiB free in `videos_dir`) unless explicitly forced (`--force` / `force: true`).

## 3. One-command post-production (`obs-clip`, GPU-accelerated)

`obs-clip` wraps FFmpeg with the matching hardware encoder and a thermal ceiling check
(`thermal_guard_c` in `config.toml`, default 87 °C — heavy work refuses to start within
2 °C of the limit). The gate is enforced for `web`, `vertical`, `blur`, `sheet`,
`autocut --web`, `trim --web`, `bundle`, and `captions` — captions is **always** gated
before spawning local whisper, with or without `--burn`; only lossless `remux` and lossless
`autocut`/`trim` skip it. Never CPU x264 on the main path.

### Showcase bundle (recommended)

```bash
obs-clip bundle input.mkv            # add --vertical for a 9:16 export too
```

Runs `autocut` (drops every RETAKE take losslessly), then emits:
- `<stem>-web.mp4` — 1080p H.264 MP4 (faststart) for browsers / chat / Loom
- `<stem>-sheet.png` — contact sheet for visual QA
- `<stem>-chapters.md` — chapter timings rebased to the cleaned timeline
- `<stem>-vertical.mp4` — only with `--vertical`

The JSON manifest lists every output path (`web_mp4`, `sheet_png`, `chapters_md`,
`vertical_mp4`); `autocut` and `bundle` read chapter markers from `<stem>.chapters.json` or
embedded ffprobe chapters.

### Individual steps

```bash
obs-clip remux input.mkv                 # lossless MKV → MP4 (-c copy, faststart)
obs-clip web input.mkv [--res 1080]      # VAAPI H.264 1080p MP4 (720|1080|1440|2160)
obs-clip vertical input.mkv              # 9:16 center-crop 1080×1920
obs-clip blur input.mkv 100:80:420:300   # privacy blur box x:y:w:h → <stem>-redacted.mp4
obs-clip autocut input.mkv [--web]       # remove RETAKE takes; lossless clean MKV or 1080p MP4
obs-clip trim input.mkv 00:12 01:45      # lossless trim; timestamps SS | MM:SS | HH:MM:SS
obs-clip sheet input.mkv                 # contact sheet (fps=1/10, 4×3 tile) → <stem>-sheet.png
```

### Local captions (hardware-agnostic whisper.cpp)

```bash
obs-clip captions input.mkv              # → <stem>.srt (local whisper.cpp, no cloud)
obs-clip captions input.mkv --burn       # also → <stem>-captioned.mp4
```

Whisper binary discovery: `OBS_WHISPER_BIN` env → `whisper_bin` in `config.toml` →
`whisper-cli` / `whisper-cpp` / `main` on `PATH`. Model: `--model <ggml-*.bin>` →
`OBS_WHISPER_MODEL` env → `whisper_model` in `config.toml`. Paths expand a leading `~/`
via `$HOME`. The thermal guard runs before whisper starts even without `--burn`. The Studio
HUD shows a subtle `WHISPER READY / MISSING` pill from the same readiness check.

## 4. Agent-assisted QA before publishing

Ask your agent (any model; DeepSeek V4.1 Flash 1214 is a fast low-cost default) to drive the
same steps through MCP:

```text
obs_ctl {op:"clip", args:{op:"bundle", path:"<clip.mkv>"}}
obs_ctl {op:"clip", args:{op:"captions", path:"<clip.mkv>", burn:true}}
obs_ctl {op:"clip", args:{op:"probe", path:"<clip.mkv>"}}
```

Then inspect the contact sheet, `ffprobe` summary and `chapters.md` for framing, legibility
and privacy redaction before uploading. The native Studio HUD exposes the same operations with
one-click `AUTO-CUT`, `BUNDLE`, `CAPTIONS`, `REMUX MP4`, `WEB 1080P`, `9:16 VERTICAL`,
`SHEET QA`, inline **TRIM** and **BLUR** drawers, `OPEN FOLDER`, plus a last-output bar whose
**VIEW SHEET** opens the contact-sheet QA lightbox (filename label, `OPEN FILE`, `× CLOSE`,
`Esc`), **VIEW CHAPTERS** opens the inline monospace `chapters.md` panel (loaded via the
`get_chapters_md` IPC command, auto-opened when a bundle/autocut receipt carries
`chapters_md`, `textContent` only) and **OPEN OUTPUT** hands the exported file to `xdg-open`.
While a long bundle/clip runs its clip row shows `clipping… OP · Ns` with elapsed seconds.
The HUD also shows the
**Audio Mixer** mute buttons, the **Disk** chip (red when `disk_low`, which also refuses
`StartRecord` under 10 GiB free unless forced), the amber **`REC DIR !`** chip when
`record_dir_ok` is false (recording not landing in `videos_dir`). The HUD's `A−/100%/A+`
buttons use the same live path as `obs-zoom` — they upsert `--font_base_value: N;` inside
`@OBSThemeVars` of the active theme (`themes/CyanHUD.ovt`; needs `[Appearance]
AutoReload=true`, ensured by `obs-rust setup`), so UI text rescales instantly even while
recording with no restart and no recording guard (enabled whenever OBS is reachable). The
`FontScale` slider only affects themes that use `obsFontScale` (`--restart`, or missing
AutoReload/theme, falls back to `FontScale` + OBS restart and keeps the recording guard).
The HUD also prepares the Wave 11
controls — scene **Sources** visibility toggles, an optional **AUTO-STOP** minute limit, and
a collapsible **Recent Log** with 1-click **OPEN** — and gracefully ignores those fields when
the backend is older. Its compact layout fits 1100×863 (styled select/checkbox, 2 transport
rows, PREVIEW S/M/L/WIDE tags, shortcut hint `R record · P pause · 1–4 window size · +/−
zoom`); `get_state` exposes `record_dir`, `record_dir_ok`, `dnd_supported`, `dnd_active`.
