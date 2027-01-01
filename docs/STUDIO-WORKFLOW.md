# Studio workflow — product demos, showcases & post-processing

Turn **OBS-Studio-Rust + Rust CLI (`obs-ws`/`obs-clip`) + GPU FFmpeg (VAAPI/NVENC) + the
native Tauri v2 Studio HUD + local whisper.cpp** into a fast, repeatable workflow for
recording software demos, tutorials, and feature showcases without heavy NLE overhead.
Everything is local: zero hosted server, zero HTTP server, zero listening companion ports.

## 1. Pre-flight (before hitting record)

1. Run `obs-ws doctor` — confirm OBS is running, capture dimensions are non-zero (not `0×0`),
   the portal is not stale, and the audio input state matches the take.
2. Switch to your clean showcase scene:
   ```bash
   obs-ws scene "Demo-Clean"
   ```
3. Optional: size OBS instantly with `obs-size medium` (no restart), and launch
   `obs-studio-hud` for the live preview, telemetry and clip export dashboard.
4. Enable Demo DND / close private tabs and notifications so nothing leaks into the recording.
   `obs-rec --demo` (or the HUD **DEMO DND** toggle) turns on `makoctl` do-not-disturb while
   recording and restores it on stop.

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

Stop with `SUPER+ALT+O` or `obs_ctl {op:"record", arg:"stop"}`. Recordings save as
crash-safe `.mkv` (so even a hard crash never corrupts the file); `obs-rec` also finalizes
the `<stem>.chapters.json` sidecar on stop.

## 3. One-command post-production (`obs-clip`, GPU-accelerated)

`obs-clip` wraps FFmpeg with the matching hardware encoder and a thermal ceiling check
(`thermal_guard_c` in `config.toml`, default 87 °C — heavy transcodes refuse to start within
2 °C of the limit). Never CPU x264 on the main path.

### Showcase bundle (recommended)

```bash
obs-clip bundle input.mkv            # add --vertical for a 9:16 export too
```

Runs `autocut` (drops every RETAKE take losslessly), then emits:
- `<stem>-web.mp4` — 1080p H.264 MP4 (faststart) for browsers / chat / Loom
- `<stem>-sheet.png` — contact sheet for visual QA
- `<stem>-chapters.md` — chapter timings rebased to the cleaned timeline
- `<stem>-vertical.mp4` — only with `--vertical`

The JSON manifest lists every output path; `autocut` and `bundle` read chapter markers from
`<stem>.chapters.json` or embedded ffprobe chapters.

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
`OBS_WHISPER_MODEL` env → `whisper_model` in `config.toml`. The Studio HUD shows a subtle
`WHISPER READY / MISSING` pill from the same readiness check.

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
one-click `AUTO-CUT`, `BUNDLE`, `CAPTIONS`, `TRIM`, `REMUX MP4`, `WEB 1080P`, `9:16 VERTICAL`,
`SHEET QA` and `OPEN FOLDER` buttons.
