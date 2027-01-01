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
`obs-clip`, …), or the optional Hermes standalone plugin (`hermes-plugin/`). You can connect
**any** model or agent:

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
  `status | doctor | repair | record | pause | scene | chapter | preview | window | clip`.
  - `doctor` — JSON health probe (OBS WS, capture dimensions, stale portal detection, GPU,
    paths; redacts all secrets/tokens).
  - `repair` — restarts stale `xdg-desktop-portal-hyprland` if older than PipeWire, fits the
    capture source to canvas (`OBS_BOUNDS_SCALE_INNER`), and opens the picker if `0×0`.
  - `record [start|stop|toggle]`, `pause`, `scene [name]`, `chapter <label>`,
    `preview [out.png]`.
  - `window` — `open | close | move`, `size small|medium|large|full|+|-`, `zoom +|-|0|N`.
  - `clip <op> [path]` — `list | probe | remux | web | vertical | blur | sheet | autocut |
    trim | bundle | captions` with args `{op, path?, region?, res?, start?, end?, web?,
    vertical?, burn?, model?}`.
- `obs_help` — terse `obs_ctl` usage and examples (lazy reference; no schema bloat).

`obs-ws mcp --full` opts into 8 separate tools (`obs_doctor`, `obs_repair`, `obs_status`,
`obs_record`, `obs_scene`, `obs_chapter`, `obs_window`, `obs_clip`) for clients that prefer
one tool per verb. Example 2-tool calls:

```json
{"name": "obs_ctl", "arguments": {"op": "doctor"}}
{"name": "obs_ctl", "arguments": {"op": "clip", "args": {"op": "bundle", "path": "clip.mkv", "vertical": true}}}
{"name": "obs_ctl", "arguments": {"op": "clip", "args": {"op": "captions", "path": "clip.mkv", "burn": true}}}
```

### Option B — Hermes Plugin (catalog / standalone)

```bash
hermes plugins install MCPVOT/obs-rust-omarchy --subdir hermes-plugin --force --enable
```

Exposes thin Python shims over the Rust CLI: `obs_rust_status`, `obs_rust_record`,
`obs_rust_sources`, `obs_rust_studio`, `obs_rust_window`, `obs_rust_clip`.

## One-command workflows to give your agent

### 1. Fix black preview & prepare display (CLI + Computer-Use handoff)
1. Agent runs `obs_ctl {op:"doctor"}` (or `obs-ws doctor`).
2. If `portal_stale_after_pipewire_restart: true` or capture is `0×0`, agent runs
   `obs_ctl {op:"repair"}` (reconnects `xdg-desktop-portal-hyprland`, fits source bounds to
   canvas, opens OBS Properties dialog and focuses OBS).
3. **Human / computer-use consent step:** in the OBS Properties dialog click **Open Selector**
   → **Outputs** tab → click your display thumbnail → press **Share** (bottom-right) → click
   **OK**. (Wayland ScreenCast requires explicit picker confirmation.)
4. Agent re-runs `doctor` and verifies non-zero dimensions (e.g. `2560×1440`) and grabs a live
   preview via `obs_ctl {op:"preview"}` or the native zero-port Studio HUD (`obs-studio-hud`).

### 2. Record a product / CRM showcase demo
> *"Call `obs_ctl doctor`, resize OBS to compact (`window` size `small`), switch to my Demo
> scene, start recording, drop chapter markers when I call out sections, stop when I say done,
> then run `obs_ctl clip bundle` to export a clean 1080p VAAPI H.264 MP4, contact sheet, and
> rebased `chapters.md`, plus `obs_ctl clip captions` for local subtitles."*

### 3. Redact sensitive info & create social clips
> *"Blur the sidebar region (`obs_ctl clip` → `{op:'blur', path, region:'0:80:320:900'}`),
> export a 9:16 vertical clip (`{op:'vertical'}`), trim the intro (`{op:'trim', start:'00:05',
> end:'01:10'}`), and verify both outputs with `{op:'probe'}`."*

### 4. Studio HUD (human-friendly native Tauri v2 cockpit — zero open ports)
Run `obs-studio-hud` (or click the right side of the Omarchy bar widget) to launch the native
Rust Tauri v2 app (zero HTTP server, zero Node/npm, direct in-process Rust IPC via
`window.__TAURI__.core.invoke`) with:
- Live display preview with **S / M / L / WIDE** sizing right on the main page
- One-click **REPAIR PORTAL + PICK DISPLAY**, **RECORD / PAUSE / CHAPTER / RETAKE**, **DEMO DND**,
  **SIZE S/M/L/FULL**, **CLOSE OBS**, and **CLIPS & GPU EXPORT**
- Clip rows with `AUTO-CUT`, `BUNDLE`, `CAPTIONS`, `REMUX MP4`, `WEB 1080P`, `9:16 VERTICAL`,
  `SHEET QA`, `TRIM` (busy/disabled feedback while long GPU actions run), plus a clips-header
  `OPEN FOLDER` button and a subtle `WHISPER READY / MISSING` pill from `d.whisper_ready`
- Keyboard shortcuts when not typing in an input: `R` record, `P` pause, `1/2/3/4` OBS window
  Small/Medium/Large/Full, `+`/`-`/`0` HUD zoom
- The `HERMES / MCP AGENTS` tab with a copy-ready `obs-ws mcp` config and demo prompt
