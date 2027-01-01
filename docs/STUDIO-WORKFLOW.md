# Studio workflow — product demos, showcases & post-processing

Turn **OBS-Studio-Rust + Rust CLI (`obs-ws`/`obs-clip`) + GPU FFmpeg (VAAPI/NVENC) + the
native Tauri v2 Studio HUD + local whisper.cpp** into a fast, repeatable workflow for
recording software demos, tutorials, and feature showcases without heavy NLE overhead.
Everything is local: zero hosted server, zero HTTP server, zero listening companion ports.

## 1. Pre-flight (before hitting record)

1. Run `obs-ws doctor` — a **read-only** JSON probe: confirm OBS is running, capture
   dimensions are non-zero (not `0×0`), the portal is not stale, the audio input state
   matches the take and `disk_free_gb` is healthy. `doctor` never repairs anything; if it
   reports `portal_stale_after_pipewire_restart` or `0×0`, run `obs-ws repair` and complete
   the picker (see `docs/WORKFLOWS.md` B).
2. Confirm the hardware encoder is active: `obs-ws doctor` reports the configured encoder; if
   it is `obs_x264`/`none`, close OBS and run
   `obs-rust apply-profile --preset vaapi-hevc` (or `vaapi-h264` / `nvenc`; backs up the
   active profile files, refuses while OBS runs). The HUD also shows the active
   profile/encoder badge with a 1-click **FIX VAAPI** button that does the same.
3. `obs-ws selftest` proves the stack end to end: `obs-rust setup --dry-run`, the 2-tool MCP
   byte budget, `obs-clip list`, disk space and zero HUD listening sockets.
4. Switch to your clean showcase scene:
   ```bash
   obs-ws scene "Demo-Clean"
   ```
5. Optional: size OBS instantly with `obs-size medium` (no restart), and launch
   `obs-studio-hud` for the live preview, telemetry and clip export dashboard.
6. Enable Demo DND / close private tabs and notifications so nothing leaks into the recording.
   `obs-rec --demo` (or the HUD **DEMO DND** toggle) arms `makoctl` do-not-disturb on start,
   writes the shared `demo-dnd.active` marker, and pulls DND on stop only when that marker
   exists — user-enabled DND is never clobbered. Mute microphone/other inputs live with
   `obs-ws mute` (list), `obs-ws mute Mic/Aux --on`, or the HUD **Audio Mixer** buttons.

## 2. Live recording with chapter markers

Start recording via keybind (`SUPER+ALT+O`), the Omarchy bar widget (`○ OBS` → `● REC`), the
native HUD (`R`), or an agent (`obs_ctl {op:"record", arg:"start"}`).

While recording, drop markers live instead of hunting through timelines later:

```bash
obs-ws chapter "Intro — dashboard overview"
obs-ws chapter "Feature walkthrough"
obs-ws chapter "RETAKE — clean pass"
obs-ws chapter "RETAKE — bad take"     # removed automatically by autocut/bundle

# Pause/resume mid-take if you need to reset app state
obs-ws pause
```

Live markers are appended to `<state_dir>/active-chapters.json` (reset on record start).
Stop with `SUPER+ALT+O` or `obs_ctl {op:"record", arg:"stop"}`. Recordings save as
crash-safe `.mkv` (so even a hard crash never corrupts the file); `obs-rec` / the record stop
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
`Esc`) and **OPEN OUTPUT** hands the exported file to `xdg-open`. The HUD also shows the
**Audio Mixer** mute buttons, the **Disk** chip (red when `disk_low`, which also refuses
`StartRecord` under 10 GiB free unless forced), and blocks font-zoom
changes while recording because `obs-zoom` restarts OBS. The HUD also prepares the Wave 11
controls — scene **Sources** visibility toggles, an optional **AUTO-STOP** minute limit, and
a collapsible **Recent Log** with 1-click **OPEN** — and gracefully ignores those fields when
the backend is older.
