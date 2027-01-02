# obs-rust-omarchy

<p align="center">
  <img src="assets/hero.svg" width="100%" alt="obs-rust-omarchy — Monitor → ScreenCast portal → PipeWire → OBS-Studio-Rust → x264-1080 default encoder preset → MKV recordings">
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/code-MIT-38e8f2?style=flat-square" alt="code: MIT"></a>
  <a href="LICENSE-DOCS.md"><img src="https://img.shields.io/badge/docs-CC%20BY--SA%204.0-a7f25a?style=flat-square" alt="docs: CC BY-SA 4.0"></a>
  <img src="https://img.shields.io/badge/Rust-stable-f6c453?style=flat-square&amp;logo=rust&amp;logoColor=04080c" alt="Rust stable">
  <img src="https://img.shields.io/badge/OBS--Studio--Rust-1.1.3--beta-38e8f2?style=flat-square" alt="OBS-Studio-Rust 1.1.3-beta">
  <img src="https://img.shields.io/badge/listening%20ports-0-a7f25a?style=flat-square" alt="zero listening ports">
  <a href="https://github.com/MCPVOT/obs-rust-omarchy/actions/workflows/ci.yml"><img src="https://github.com/MCPVOT/obs-rust-omarchy/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
</p>

**OBS-Studio-Rust, tuned for Omarchy/Hyprland — for humans and coding agents.**

A companion project for [obs-rust/obs-studio](https://github.com/obs-rust/obs-studio) (the
Rust OBS fork): a HUD theme variant, hardware-neutral encoder profiles (VAAPI AMD/Intel,
NVENC NVIDIA, x264 fallback), a capped systemd slice, a **100% Rust CLI** around
obs-websocket, a **zero-server Tauri v2 Studio HUD**, a **lean 2-tool Rust MCP server**, a
**Hermes plugin + skill** and an **Omarchy bar widget** — plus engineering maps, agent task
templates and a high-value contributor leaderboard.

Everything is **local and source-only**: clone the public repo and build yourself. There is
zero hosted backend, zero HTTP server, and the companion tools open zero listening TCP ports
(`obs-studio-hud` talks to `cli/` through in-process Tauri v2 IPC; OBS itself keeps its own
loopback obs-websocket on `127.0.0.1:4455`).

Reference setup: Omarchy 4.6 / Hyprland on an AMD Radeon 8060S-class iGPU (gameplay
default x264-1080: CPU x264 veryfast CRF 18 high, 1920×1080 output from a 2560×1440 base;
x264-1440 keeps the same x264 settings at 2560×1440 for desktop/demo capture on a quiet
machine; VAAPI HEVC 1440p60 available via `--preset vaapi-hevc`). Nothing is tied to it: swap the
encoder/device in `profiles/` and the paths in `config.toml` — theme, keybinds, plugins, CLI,
Studio HUD and docs stay the same.

<p align="center">
  <img src="assets/flow.svg" width="100%" alt="Zero-port control plane: data plane Monitor → PipeWire → OBS-Studio-Rust → encoder preset (x264-1080 default) → MKV → obs-clip; control plane Hyprland keybinds, Omarchy bar widget, Tauri v2 Studio HUD and Hermes plugin/MCP → Rust CLI → loopback obs-websocket → OBS">
</p>

**Jump to:** [Screenshots](#screenshots) · [Quick start](#quick-start) · [Keybinds](#keybinds-hyprland) · [Recording lifecycle](#recording-lifecycle) ·
[Encoder presets](#encoder-presets) · [What's inside](#whats-inside) ·
[Omarchy integration](#omarchy-integration) · [Hermes integration](#hermes-integration--fine-tuned-for-agentic-work) ·
[Engineering maps & docs](#engineering-maps--docs) · [Contributing](#contributing--leaderboard)

## Quick start

<p align="center">
  <img src="assets/quickstart.svg" width="100%" alt="Quick start terminal: git clone obs-rust-omarchy, cargo build the Rust CLI, obs-rust setup, obs-open && obs-ws doctor, obs-ws selftest, then F1 start / F2 stop">
</p>

```bash
git clone https://github.com/MCPVOT/obs-rust-omarchy && cd obs-rust-omarchy
# 1. 100% Rust CLI (10 binaries, 0 shell scripts, 0 listening companion ports — std + serde_json only)
cargo build --release --manifest-path cli/Cargo.toml
install -m755 cli/target/release/{obs-rust,obs-ws,obs-rec,obs-open,obs-close,obs-move,obs-size,obs-zoom,obs-clip,obs-leaderboard} ~/.local/bin/
# 2. install the portable assets idempotently: config.toml (only when absent), obs.slice,
#    portal drop-in, the obs-studio-hud.desktop entry and user.ini [Appearance]
#    AutoReload=true (theme live reload; daemon-reload runs best-effort)
obs-rust setup              # add --dry-run to print the plan as JSON
# 3. copy the OBS-side assets separately (OBS must be closed while editing its config):
install -Dm644 themes/CyanHUD.ovt ~/.config/obs-studio-rust/themes/CyanHUD.ovt
cp -r "profiles/HUD Game" ~/.config/obs-studio-rust/basic/profiles/
cp hypr/obs.lua ~/.config/hypr/obs.lua   # and require("obs") from hyprland.lua
#    …or let Rust write an encoder preset (backs up existing files first):
obs-rust apply-profile --preset x264-1080      # gameplay-safe default; --dry-run previews
# 4. Optional: native zero-port Tauri v2 Studio HUD desktop app (zero Node/npm, zero HTTP server — requires webkit2gtk-4.1)
cargo build --release --manifest-path studio-app/Cargo.toml
install -m755 studio-app/target/release/obs-studio-hud ~/.local/bin/
# 5. launch OBS and run diagnostics (or launch native `obs-studio-hud`):
obs-open && obs-ws doctor
```

- `user.ini`: `[Basic] Profile=HUD Game` · `[Appearance] Theme=com.obsproject.Yami.CyanHUD`
  · `[General] FirstRun=false` · `[BasicWindow] ConfirmOnExit=false`.
- `obs-websocket`: enable in OBS (`server_enabled: true`, keep auth, loopback only — port
  auto-read from `config.json`).
- Capture: `obs-ws repair` (or `obs-ws props` for the picker alone) → **Open Selector →
  Outputs → monitor → Share → OK**. `obs-ws doctor` is read-only — it reports
  `portal_stale_after_pipewire_restart` but never restarts anything.
- Encoder: **`x264-1080` is the safe gameplay default on Strix Halo** — with a game running
  the iGPU hits its 85 W cap and VAAPI HEVC Main10 1440p60 CQP 20 dropped 4421/7628 frames
  (58.0 % encoding lag, 7.0 % render lag, 47 Mbps / 753 MB for 127 s); CPU x264 veryfast
  1080p60 CRF 18 did 5.4× realtime idle with 0 skipped frames in a 6 s test. `x264-1080` is
  `obs_x264` + `{"rate_control":"CRF","crf":18,"preset":"veryfast","profile":"high",
  "keyint_sec":2,"tune":""}`, `[Video] ColorFormat=NV12`, `OutputCX/CY=1920/1080` with
  `BaseCX/CY` untouched. **VAAPI HEVC Main10 (profile 2) needs `"profile": 2` (integer) in
  `recordEncoder.json`** — string names parse to 0 → `No usable encoding profile found`.
  `obs-rust apply-profile` writes the integer form and refuses while OBS is running.
  10-bit needs `[Video] ColorFormat=P010` (`apply-profile` sets it); HEVC Main-10 playback
  requires a 10-bit-capable decoder; `obs-clip web` export re-encodes to H.264 8-bit for
  publishing.
- Stale portal fix: `systemd/xdg-desktop-portal-hyprland.partof-pipewire.conf`
  (`PartOf=pipewire.service`) permanently prevents the 5 s black-preview timeout after a
  PipeWire restart; `obs-ws repair` recovers live without touching audio/mic.
- Personalization: edit `~/.config/obs-rust-omarchy/config.toml` (monitors, capture source,
  AppImage path, thermal limit, whisper binary/model) — or ask an AI agent to run
  `obs-ws doctor` and follow `docs/AI-CUSTOMIZATION.md`.

## Keybinds (Hyprland)

| Keys | Action |
|---|---|
| SUPER+ALT+O | start/stop recording (`obs-rec`) |
| SUPER+ALT+K | focus or launch OBS (`obs-open`) |
| SUPER+ALT+M | move window left ↔ right screen, re-centred (`obs-move`) |
| SUPER+ALT+SHIFT+O | close OBS cleanly (`obs-close`) |
| SUPER+ALT+= / - / 0 | bigger / smaller / reset UI text (`obs-zoom` — live theme override: instant, works while recording; `--restart` falls back to FontScale + OBS restart) |
| **F1 / F2** | **global start / stop recording** — Hyprland binds (`obs-ws start-record` / `obs-ws stop-record`); they fire with **any** window focused (fullscreen games included) and the game never sees F1/F2 |
| **F3** | **global replay save** — Hyprland bind (`obs-ws replay save`), saves the replay buffer and pops a filename-only toast; works with any window focused |
| **F4** | **global privacy cover toggle** — Hyprland bind (`obs-ws cover toggle`): black `Cover` scene + mute all audio, press again to restore the scene and every input's exact mute state |
| SUPER + drag | move (left) / resize (right) the floating window |

Studio HUD keyboard shortcuts (when not typing in an input): `R` record, `P` pause,
`C` privacy cover toggle, `1/2/3/4` OBS window Small/Medium/Large/Full, `+`/`-`/`0` HUD
zoom, `Esc` closes the contact-sheet lightbox.

## Privacy workflow — cover panic + blur

- **Panic cover (live, recording keeps rolling):** press **F4** (or `obs-ws cover toggle`,
  HUD **■ COVER**, `C`, `obs_ctl {op:"cover", arg:"toggle"}`). `cover on` snapshots the
  current program scene and every audio input's mute state into
  `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/cover.state.json` (scene + input
  names/mute flags only, no secrets), switches to an empty **`Cover`** scene (created with
  `CreateScene` if missing — an empty scene renders black) and mutes all audio inputs.
  `cover off` restores the saved scene and each input's exact mute state, then marks the
  state file `{covered:false, done:true}`. `cover status` prints
  `{covered:true, scene:"Cover", muted:[...]}` or `{covered:false}`. The recording is **not**
  stopped while covered — that is the point: the sensitive moment is black/silent in the
  clip. Add `--pause` (`args {pause:true}`) to also pause an active recording.
- **Check before sharing:** `obs-ws cover status`; the HUD button shows **■ COVER ON** (amber)
  while covered.
- **Post-hoc blur:** `obs-clip blur <file> [<x:y:w:h>] [--box x:y:w:h[@start-end]]... [--pick]`
  — repeatable `--box` boxes (multiple regions) with optional `@start-end` seconds compiled
  into the FFmpeg filtergraph (`overlay` + `enable='between(t,s,e)'`); the old positional
  `blur <file> <x:y:w:h>` form still works; `--pick` runs `slurp -f "%x:%y:%w:%h"` to draw
  the region on Hyprland (clear error when slurp is missing); thermal guard applies.
- **Rule:** never record a screen showing tokens, passwords or customer data — use a demo
  account, close secret windows, cover with F4 or blur afterwards.

## Screenshots

<p align="center">
  <img src="assets/shots/hud.png" width="72%" alt="Studio HUD (obs-studio-hud): STATE IDLE, live preview of the PipeWire capture, RECORD / SAVE REPLAY / PAUSE transport, chapter marker row, window/scenes/telemetry panel, audio mixer and live telemetry — OBS-Studio-Rust on the x264-1080 preset">
</p>
<p align="center"><sub><b>Studio HUD</b> (<code>obs-studio-hud</code>) — zero-port Tauri v2 desktop app: live preview, transport, window/scene/audio controls and telemetry over in-process IPC. The small thumbnail inside PREVIEW is OBS's own program output (screen-in-screen).</sub></p>

<p align="center">
  <img src="assets/shots/obs-cyanhud.png" width="72%" alt="OBS-Studio-Rust with the CyanHUD.ovt theme: dark teal panels and cyan accents, 60 fps preview of the captured display, Audio Mixer, Scene Transitions and Controls">
</p>
<p align="center"><sub><b>OBS-Studio-Rust with CyanHUD</b> — <code>themes/CyanHUD.ovt</code> applied (reloads live with <code>[Appearance] AutoReload=true</code>).</sub></p>

> Both stills are real captures from the reference Omarchy/Hyprland box (cropped to the app window, metadata stripped). An animated lifecycle clip (record → chapter → zoom → SAVE REPLAY → stop) is not embedded yet — it needs a quiet desktop session.

## Recording lifecycle

<p align="center">
  <img src="assets/lifecycle.svg" width="100%" alt="Recording lifecycle: IDLE → RECORDING (F1 / obs-rec / HUD) ↔ PAUSED, chapter &lt;label&gt; → active-chapters.json, stop F2 → FINALIZE (&lt;stem&gt;.chapters.json) → IDLE; guards: disk_low, demo-dnd marker, thermal_guard_c">
</p>

`IDLE → RECORDING` (F1, `obs-rec`, the Omarchy bar dot or the HUD) → `PAUSED` (`P` /
`obs-ws pause`, tuned profile only) → `chapter <label>` appends to `active-chapters.json` →
`F2` stops into `<stem>.chapters.json` and `state=idle`. Every successful StopRecord receipt
carries a post-stop Take-QA `qa` block (`duration_ms`, `skipped_frames`, `total_frames`,
`render_lag_pct`, `tctl_c`) sampled from `GetRecordStatus` + `GetStats` + thermal right before
stopping — shown in the HUD last-output banner, the HUD stop toast and the `obs-rec` stop toast.
`obs-rec.state` is written only on
`ok:true` (`record_action_with` is the single write point shared by CLI, MCP and HUD), which is
what the bar widget and `obs-ws selftest` read back. Guards: `disk_low` under 10 GiB refuses
`StartRecord` unless forced, `demo-dnd.active` never clobbers user DND, `thermal_guard_c` gates
`obs-clip` captions before whisper runs.

## Encoder presets

`obs-rust apply-profile --preset <name>` (OBS must be closed; `--dry-run` previews; existing
files are backed up to `*.bak-<ts>`; omitting `--preset` defaults to `x264-1080`;
`--replay-buffer <sec>` overrides the replay lookback, default 60 s for `x264-1080`):

| Preset | Recorder encoder | Settings | When |
|---|---|---|---|
| `x264-1080` | `obs_x264` (CPU) | CRF 18 · veryfast · high · 1920×1080 output from the 2560×1440 base · NV12 · replay buffer on (60 s, 1024 MB, prefix `Replay` in `[AdvOut]` + `[SimpleOutput]`) | default — safe while a game runs |
| `x264-1440` | `obs_x264` (CPU) | CRF 18 · veryfast · high · 2560×1440 output = the 2560×1440 base canvas (no rescale) · NV12 · no replay buffer | desktop / browser / CRM demos on a quiet machine (no game) |
| `vaapi-hevc` | `hevc_ffmpeg_vaapi_tex` | HEVC Main10 (integer `"profile": 2`) · CQP 20 · P010 · 60 fps at the base canvas | quiet iGPU capture (no game on the iGPU) |
| `vaapi-h264` | `ffmpeg_vaapi_tex` | H.264 CBR 30 Mbps · 2 s keyint · NV12 | AMD/Intel iGPU, 8-bit-clean delivery |
| `nvenc` | `jim_nvenc` | CQP 18 · p5 · NV12 | NVIDIA GPUs |

### Which preset for what ("record anything")

| You are recording… | Preset | Why |
|---|---|---|
| a game (GPU/iGPU busy) | `x264-1080` | CPU x264 keeps 1080p60 with 0 skipped frames while the game owns the iGPU |
| a desktop walkthrough, browser / CRM demo, Hermes/agent session | `x264-1440` | quiet machine: full 2560×1440 canvas, no rescale, no GPU contention |
| a quiet-iGPU take at 1440p60 | `vaapi-hevc` | offloads encoding to VCN when no game is running |
| anything on an NVIDIA box | `nvenc` | NVENC CQP 18 |

**Record a non-game demo (app, browser, CRM, Hermes):** switch OBS closed to `x264-1440`
(`obs-rust apply-profile --preset x264-1440 --dry-run` then for real; skip if the profile
already matches). Start with **F1** (or the HUD `R` / `obs-rec`) → label sections with
`obs-ws chapter "Intro"` while recording → stop with **F2** → inspect the clip with
`obs-clip probe <clip.mkv>` → publish with `obs-clip web <clip.mkv>` (1080p H.264 MP4) or
`obs-clip bundle <clip.mkv>` (web MP4 + contact sheet + rebased `chapters.md`; add
`--vertical` for 9:16 and `obs-clip captions` for subtitles). Full agent recipe:
`docs/AGENT-WORKFLOWS.md` §7.

## What's inside

- `themes/CyanHUD.ovt` — OBS theme variant extending `com.obsproject.Yami`: navy glass
  `#04080c`, cyan `#38e8f2` linework, green `#a7f25a` OK, amber `#f6c453` warn, red
  `#ff6157` crit, ink `#e6f3f8` (never `#fff`), no pink/purple, mono font, cyan hairlines.
  Ships `--font_base_value: 13;` inside `@OBSThemeVars` — `obs-zoom` upserts it live so OBS
  reloads the theme instantly (needs `[Appearance] AutoReload=true`, set by `obs-rust setup`).
- `profiles/HUD Game/` — Advanced output, **`x264-1080` gameplay default** (`obs_x264`,
  `{"rate_control":"CRF","crf":18,"preset":"veryfast","profile":"high","keyint_sec":2,
  "tune":""}`, MKV → `~/Videos/OBS-Rust`, `[Video]` 2560×1440 base / 1920×1080 output,
  ColorFormat=NV12, 60 fps, 48 kHz AAC 256k, replay buffer enabled: `RecRB=true`,
  `RecRBTime=60`, `RecRBSize=1024`, `RecRBPrefix=Replay` in both `[AdvOut]` and
  `[SimpleOutput]`); `obs-rust apply-profile --preset x264-1440` keeps x264 at the
  2560×1440 base canvas for desktop/demo capture (no rescale, no replay buffer), and
  `--preset vaapi-hevc` switches to VAAPI HEVC Main10 (profile 2), CQP 20 constant
  quality, 2 s keyint, 0 B-frames, 2560×1440@60 P010/BT.709. 10-bit needs `[Video] ColorFormat=P010` (`apply-profile` sets
  it); HEVC Main-10 playback requires a 10-bit-capable decoder; `obs-clip web` export
  re-encodes to H.264 8-bit for publishing. See `notes/pitfalls.md` for the iGPU starvation
  numbers that made `x264-1080` the gameplay default.
- `systemd/` — `obs.slice` (CPUQuota 150 %, CPUWeight 50, MemoryHigh 4G, MemoryMax 6G) and
  `xdg-desktop-portal-hyprland.partof-pipewire.conf` (portal restart ordering fix).
- `hypr/obs.lua` — float + slight transparency rule (require it from `hyprland.lua`).
- `cli/` — **100% Rust** crate `obs-rust-cli` (`serde_json` only — 10 binaries, 0 shell
  scripts, 0 listening ports):
  - `obs-rust` — AppImage launcher in `obs.slice`; `obs-rust setup [--dry-run]` installs
    `config.toml` (create-only), `obs.slice`, the portal drop-in and the
    `obs-studio-hud.desktop` entry into the XDG dirs and ensures
    `[Appearance] AutoReload=true` in `~/.config/obs-studio-rust/user.ini` (patched in place,
    never duplicated; enables live theme reload for `obs-zoom`); `obs-rust apply-profile [--dry-run]
    [--preset vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440]` writes an encoder preset into the
    active OBS profile with `*.bak-<ts>` backups (refuses while OBS is running; `--dry-run`
    reports `obs_running` without failing; `--preset` defaults to `x264-1080`, `vaapi-hevc`
    is the no-game iGPU path, `x264-1440` is the desktop/demo 1440p path; `--replay-buffer
    <sec>` overrides the replay lookback — default 60 s with the `x264-1080` preset).
    At launch it appends `--startreplaybuffer` when the active profile has `RecRB=true` and
    `[replay] auto_start = true` (default in `config.example.toml`; `--print` shows the args)
  - `obs-ws` — WebSocket v5 client: `info|list|settings [input]|props [input]|toggle-record|`
    `start-record|stop-record|chapter <label>|pause|cover [on|off|toggle|status] [--pause]|`
    `stream [start|stop|toggle|state]|replay [start|stop|toggle|save|state|last]|scene [name]|`
    `mute [input] [--on|--off]|req <Type> [json]|doctor|selftest|repair|preview [out.png]|`
    `mcp [--full]`
    (`cover` = privacy panic: snapshots the program scene + every audio input's mute state to
    `<state_dir>/cover.state.json`, switches to the black `Cover` scene and mutes all audio;
    `off` restores the scene + exact mute states; recording keeps rolling unless `--pause`;
    `doctor` is a read-only redacted JSON probe including stale-portal detection; `repair`
    restarts only a stale portal, fits canvas `OBS_BOUNDS_SCALE_INNER`, opens the picker +
    focuses OBS, and reconnects a stale portal before reporting OBS offline; `mute` lists
    audio inputs with mute states or toggles/mutes one input; `selftest` prints a JSON
    scorecard for `obs-rust setup --dry-run`, the 2-tool MCP byte budget, `obs-clip list`,
    disk space and zero HUD listening sockets; `obs-ws mcp` is an ultra-lean **2-tool**
    persistent-WS stdio MCP server: `obs_ctl` + `obs_help`, ~110 schema tokens, `--full`
    optional)
  - `obs-size` — instant transform-aware Hyprland floating window resize
    (`small|medium|large|full|+|-`, zero restart, JSON receipt)
  - `obs-zoom` — live UI text scale: upserts `--font_base_value: N;` inside `@OBSThemeVars`
    of the active theme (`themes/CyanHUD.ovt`; needs `[Appearance] AutoReload=true`, set by
    `obs-rust setup`), so OBS reloads it **instantly with no restart, even while recording**.
    `--get` reads the theme override first, then `FontScale` (default 10); `--restart` (or
    missing AutoReload / theme file) falls back to the legacy `FontScale` + OBS restart path.
    The `FontScale` slider only affects themes that use `obsFontScale`.
  - `obs-clip` — `list|probe|remux|web|gif|vertical|blur|sheet|autocut|trim|bundle|captions|replay-quick`:
    VAAPI GPU encoding with a `thermal_guard_c` ceiling check (heavy transcodes incl. `gif` and
    `replay-quick` refuse within 2 °C), automatic RETAKE removal, one-command `bundle` with
    rebased `chapters.md`, hardware-agnostic local whisper.cpp captions, instant share exports:
    `gif <file> [--fps 15 --width 960 --start S --end E]` (2-pass palettegen/paletteuse),
    `web <file> --max-mb <N>` (size-capped bitrate `((N*8192*0.92)/secs) - 192` kbps from
    ffprobe duration), `--copy` (explicit `wl-copy -t text/uri-list` of the output path),
    `replay-quick [--last 20 --max-mb 8 --copy]` (replay save → trim last N s → size-capped
    MP4 → clipboard, prints the final path), and `blur <file> [<x:y:w:h>] [--box
    x:y:w:h[@start-end]]... [--pick]` (repeatable multi-box + timed `enable='between(t,s,e)'`
    filtergraph; positional form kept; `--pick` = `slurp -f "%x:%y:%w:%h"` interactive box)
  - `obs-rec` (`--demo` / `[demo] dnd_on_record` makoctl DND, writes
    `<state_dir>/obs-rec.state`, finalizes `<stem>.chapters.json` from the live
    `active-chapters.json` sidecar on stop), `obs-open`, `obs-close`, `obs-move`, `obs-zoom`,
    `obs-leaderboard`
- `studio-app/` + `studio/index.html` — **zero-Node, zero-server Tauri v2 native desktop app**
  (`obs-studio-hud`, stripped ELF, **zero listening TCP ports** — direct in-process
  Rust IPC via `window.__TAURI__.core.invoke`): live preview with S/M/L/WIDE sizing,
  1-click portal repair + display picker (offline repair reconnects a stale portal first),
  instant window sizing, close OBS, Demo DND toggle (DND is always restored on stop),
  chapters/retakes, **Audio Mixer** mute toggles, **Disk chip + low-disk guard**, active
  **Profile/Encoder badge** with a 1-click amber **FIX ENCODER** button (enabled only while
  OBS is closed: missing/none encoder → default preset; `obs_x264` → `x264-1080` only when
  the profile does not already match `x264-1080`), GPU clip exports
  (`AUTO-CUT`/`BUNDLE`/`CAPTIONS`/`REMUX MP4`/`WEB 1080P`/`9:16 VERTICAL`/`SHEET QA`) with
  inline **TRIM** and **BLUR** drawers, a **Contact-Sheet QA lightbox** (`VIEW SHEET` /
  `OPEN FILE` / `× CLOSE`, `Esc`), a last-output bar with **VIEW CHAPTERS** (inline monospace
  `chapters.md` panel via the confined `get_chapters_md` IPC command, `textContent` only,
  auto-opened on bundle/autocut receipts), **COPY FILE** (`copy_path` — confined `wl-copy -t
  text/uri-list`, explicit only), **OPEN OUTPUT** (`open_path`) and the post-stop **Take-QA**
  summary (`duration_ms · skipped/total · render lag · Tctl`) after a record stop, clip rows that
  show `clipping… OP · Ns` busy/progress feedback during long bundles (elapsed ticker plus
  `get_state.clip_progress` for MCP-started clips), 1-click **SAVE REPLAY** next to RECORD
  (calls the replay save path; disabled with a clear hint when the replay buffer is off),
  **■ COVER** privacy toggle next to SAVE REPLAY (amber **■ COVER ON** while the cover scene +
  audio mutes are active; calls `run_action {action:"cover", mode:"toggle"}`; `get_state`
  exposes `covered` + `cover`), 1-click **TRIM** / **BLUR** drawers, `get_state` stream/replay state (`stream.outputActive`, `replay.outputActive` from
  `GetReplayBufferStatus`), `OPEN FOLDER`, whisper readiness pill,
  live OBS text-scale zoom (theme override, works while recording — no guard/restart) and
  keyboard shortcuts.
  Build locally yourself (`cargo build --release --manifest-path studio-app/Cargo.toml` once
  `webkit2gtk-4.1` is installed; Wayland AMD DMABUF guard built in).
- `config.example.toml` — local `~/.config/obs-rust-omarchy/config.toml` template so personal
  monitors, capture sources, whisper paths, thermal caps and presets never touch git.
  `thermal_guard_c` is enforced by `obs-clip` before heavy VAAPI encodes; `[replay] auto_start =
  true` makes `obs-rust` launch OBS with `--startreplaybuffer` when the profile has `RecRB=true`.
- `hermes-plugin/` — thin Hermes shim v0.3.0: `obs_rust_status`, `obs_rust_record`,
  `obs_rust_sources`, `obs_rust_studio`, `obs_rust_window` (incl. `hud`), `obs_rust_clip`.
- `omarchy-plugin/mcpvot.obs-rust/` — Omarchy bar widget (`○ OBS` / `● REC`: left record,
  middle `obs-ws repair`, right native Studio HUD; XDG-clean, watches `obs-rec.state`).
- `assets/` — four animated SVGs: `hero.svg` (pipeline), `flow.svg` (zero-port control plane),
  `quickstart.svg` (terminal walkthrough), `lifecycle.svg` (recording state walk) — SMIL
  `<animate>` / `<animateMotion>` pulses, cyan/green HUD palette, pulses hidden under
  `prefers-reduced-motion`; plus real app captures in `assets/shots/`: `hud.png` (Studio HUD)
  and `obs-cyanhud.png` (OBS-Studio-Rust with CyanHUD), cropped to the window and stripped.
- `skills/obs-rust-omarchy/` — Hermes skill; `docs/`, `notes/`, `AGENTS.md` — AI customization,
  agent/MCP/computer-use workflows (`docs/AGENT-WORKFLOWS.md`), studio demo pipeline, and maps.

## Omarchy integration

- **Bar widget** — [`MCPVOT/omarchy-obs-rust`](https://github.com/MCPVOT/omarchy-obs-rust):
  `omarchy plugin add https://github.com/MCPVOT/omarchy-obs-rust.git --enable --yes`
  (or copy `omarchy-plugin/mcpvot.obs-rust/` to `~/.config/omarchy/plugins/`).
- **Slice cap** — recording never starves the game or the agent (`obs.slice`).
- **Hyprland rule** — `hypr/obs.lua`: float + slight transparency; never strip the Omarchy
  titlebar (`hyprbars:no_bar` removes the close/move buttons under Wayland).
- **Menu** — optional root row “OBS Studio Rust” → `obs-open` in
  `~/.config/omarchy/extensions/omarchy-menu.jsonc`.

## Hermes integration — fine-tuned for agentic work

| Surface | Where |
|---|---|
| Plugin | `hermes-plugin/` → `hermes plugins install obs-rust` (catalog) or `hermes plugins install MCPVOT/obs-rust-omarchy --subdir hermes-plugin --force --enable` |
| MCP | `{"mcpServers":{"obs-rust":{"command":"obs-ws","args":["mcp"]}}}` — 2 lean tools (`obs_ctl`, `obs_help`) |
| Skill | `skills/obs-rust-omarchy/SKILL.md` (also in `NousResearch/hermes-agent` optional-skills PR) |
| Agent templates | `docs/AGENT_TEMPLATES.md` — 6 paste-ready tasks (theme, encoder tune, plugin/keybind, upstream PR, bug report, HUD/Studio) |
| Agent guide | `AGENTS.md` — ground rules, layout, commands, hardware safety |
| Automation | every action is a CLI call: `obs-ws doctor`, `obs-ws selftest`, `obs-ws mcp` and `obs-ws req` emit JSON; `obs-clip …` and `obs-size …` print JSON receipts; `obs-ws` `settings`, `props`, `start-record`, `stop-record`, `stream`, `replay`, `scene`, `chapter`, `pause`, `mute` and `repair` print JSON; `obs-ws info`, `list` and `toggle-record` are human-readable text (use `obs-ws req`/`doctor` for machine parsing). Recording toggle by keybind, bar widget or HUD |

## Engineering maps & docs

- `docs/AI-CUSTOMIZATION.md` — 3-step AI onboarding (`obs-ws doctor` → `config.toml` + GPU encoder preset → `ffprobe` verify)
- `docs/STUDIO-WORKFLOW.md` — product/demo video showcasing: chapters, privacy blur, `obs-clip` bundle/autocut/trim/captions, local whisper.cpp subtitles
- `docs/ARCHITECTURE.md` — zero-server system map, runtime wiring, health checks
- `docs/DIAGRAMS.md` — Mermaid: system map, capture sequence, recording lifecycle, post-production pipeline, tuning lanes, agent control plane (six flowgraphs; animated versions: `assets/flow.svg`, `assets/lifecycle.svg`)
- `docs/WORKFLOWS.md` — install (`obs-rust setup`), preview recovery (the Share step), recording stint, tuning, publish
- `docs/ROADMAP.md` — live UI zoom theme override, Omarchy plugin packaging, upstream PRs, fork build
- `docs/CATALOG.md` — exact `plugin-catalog/obs-rust.yaml` draft for `NousResearch/hermes-agent` (sha-pinned, screenshots, validation evidence)
- `docs/SKILL-AUDIT.md` — public/local boundary & cross-agent builder/reviewer pattern
- `notes/pitfalls.md` — traps learned the hard way (VAAPI profile id, PipeWire restart side
  effects, `hyprbars:no_bar`, theme var sizes, live zoom theme override + restart fallback,
  `obs-rec.state` sync)
- `docs/LEADERBOARD.md` — contributor ranking

## Contributing & leaderboard

High-value only: **no filler commits** (typo/wip/merge/whitespace/format score 0 and are
rejected). One PR = one real problem/feature with evidence (screenshot, `ffprobe` output,
`obs-ws`/`sensors`/`pw-metadata` logs) and a value label. See `CONTRIBUTING.md`,
`.github/PULL_REQUEST_TEMPLATE.md`, `.github/ISSUE_TEMPLATE/agent_task.md`.

Leaderboard weights: fix/feat 4 · theme/tune 3 · docs/test 2 · misc 1 (refreshed with
`obs-leaderboard --write`):

<!-- LEADERBOARD:START -->
_Updated 2026-12-31 09:24 by `obs-leaderboard --write`_

| # | Contributor | Value score | Valued commits | Highlights |
|---|---|---|---|---|
| 1 | `MCPVOT <mcpvot@users.noreply.github.com>` | **49** | 20 | feat(cli): portal staleness + repair, preview, MCP server, obs-size, obs-clip, Studio HUD Tauri app; ci: fix grep -P flag combination in path guard; fix(cli): obs-zoom reads user.ini; utf8-safe output; rust launcher; env-dr |
<!-- LEADERBOARD:END -->

## Target

OBS-Studio-Rust 1.1.3-beta (AppImage, based on OBS 33.0.0-beta.6), obs-websocket 5.7.5,
PipeWire 1.6, Hyprland 0.57 / Omarchy 4.6; theme tested on Qt 6.11; Tauri v2 + webkit2gtk-4.1
for the optional native Studio HUD.

## Licences

MIT for code/tooling (`LICENSE`); **CC BY-SA 4.0** for docs and the theme (`LICENSE-DOCS.md`).
Contributions are accepted under these licences.
