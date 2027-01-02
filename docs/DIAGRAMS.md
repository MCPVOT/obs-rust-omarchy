# Diagrams — OBS-Studio-Rust on Omarchy/Hyprland (Mermaid)

GitHub renders these Mermaid blocks. This file is the engineering map kept in git; the live
runtime can be inspected with `obs-ws doctor` (read-only), `obs-ws selftest`, the native
Studio HUD (`obs-studio-hud`) or `obs-ws preview`. There is no hosted server or HTTP listener
in the companion stack.

## The six maps

1. System map — capture, OBS, audio, setup, the control plane
2. Capture start — read-only `doctor` vs `repair` sequence
3. Recording lifecycle — `obs-rec` state machine
4. Post-production — `obs-clip`
5. Tuning lanes — hot paths and guards
6. Agent control plane — zero ports

Animated versions (Mermaid cannot animate): `assets/hero.svg` (the five-stage pipeline),
`assets/flow.svg` (zero-port control plane: data plane + control plane + guards),
`assets/lifecycle.svg` (map 3 as a state walk with the guards) and `assets/quickstart.svg`
(the quick-start terminal). Real app screenshots (reference Omarchy/Hyprland box, cropped
to the window and stripped): `assets/shots/hud.png` (Studio HUD) and
`assets/shots/obs-cyanhud.png` (OBS-Studio-Rust with the CyanHUD theme); they are embedded
in the README **Screenshots** block above the lifecycle SVG.

## 1. System map

```mermaid
flowchart LR
  subgraph Capture
    M[Monitor] --> P[xdg-desktop-portal-hyprland<br/>ScreenCast picker + RestoreToken]
    P -->|BGRA frames| SRC[OBS: pipewire-screen-capture-source]
    PTL[portal drop-in: PartOf=pipewire.service] -.-> P
  end

  subgraph OBS[OBS-Studio-Rust 1.1.3-beta · obs.slice 150% CPU]
    SRC --> GTH[obs_graphics_thread<br/>OpenGL EGL · GPU render]
    GTH --> ENC[encoder preset<br/>x264-1080 default · x264-1440 · vaapi-hevc · nvenc]
    GTH --> PRV[Preview]
    ENC --> MKV[(~/Videos/OBS-Rust/*.mkv)]
    AU[Desktop Audio monitor<br/>Mic/Aux muted] --> ENC
  end

  subgraph Audio
    PW[PipeWire] --> HS[Audio out]
    APP[Apps / game audio] --> PW
    PW -->|monitor| AU
  end

  subgraph Setup[obs-rust installer]
    SETUP[obs-rust setup<br/>config.toml · obs.slice · portal drop-in · HUD desktop] -.-> PTL
    SETUP -.-> SLICE[obs.slice]
    AP[obs-rust apply-profile<br/>vaapi-hevc · vaapi-h264 · nvenc · x264-1080 · x264-1440] -->|backup + write| ENC
  end

  WS[obs-websocket<br/>loopback · env > config.toml ws_host/ws_port > config.json] -.-> OBS
  KEY[Hyprland keybinds] --> CLI[Rust CLI<br/>obs-ws / obs-rec / obs-open / obs-close /<br/>obs-move / obs-zoom / obs-size / obs-clip]
  CLI --> WS
  MCP[obs-ws mcp<br/>obs_ctl + obs_help] --> WS
  HUD[obs-studio-hud<br/>Tauri v2 · in-process IPC · zero ports] --> CLI
  HUD -->|Audio Mixer mute · Sources visibility| WS
  DISK[disk guard<br/>disk_free_gb · disk_low < 10 GiB] --> HUD
  HP[Hermes plugin obs-rust] --> CLI
  OB[Omarchy bar widget mcpvot.obs-rust] --> CLI
  RECSTATE[obs-rec.state<br/>written by every record start/stop<br/>record_action_with: CLI · MCP · HUD] --> OB
  CLIP[obs-clip bundle / captions<br/>captions always thermal-gated] --> MKV
  classDef cy fill:#08131a,stroke:#38e8f2,color:#e6f3f8;
  classDef gr fill:#08160f,stroke:#a7f25a,color:#e6f3f8;
  classDef am fill:#1a1408,stroke:#f6c453,color:#e6f3f8;
  class M,P,SRC,PTL,GTH,PRV,PW,HS,APP,AU,WS,CLI,MCP,HUD,HP,OB,CLIP cy;
  class ENC,MKV,RECSTATE gr;
  class SETUP,AP,SLICE,KEY,DISK am;
```

## 2. Capture start (sequence: read-only doctor vs repair)

```mermaid
sequenceDiagram
  actor U as User
  participant OB as OBS Rust
  participant DOC as obs-ws doctor
  participant REP as obs-ws repair
  participant P as xdg-desktop-portal-hyprland
  participant PW as PipeWire
  U->>DOC: obs-ws doctor
  DOC->>DOC: compare portal vs pipewire start times
  DOC-->>U: JSON only: portal_stale_after_pipewire_restart + capture 0x0 (no side effects)
  alt stale portal or capture 0x0
    U->>REP: obs-ws repair (or HUD repair / obs_ctl repair)
    REP->>P: restart xdg-desktop-portal-hyprland only when stale
    REP->>OB: fit source bounds OBS_BOUNDS_SCALE_INNER
    REP->>OB: open Properties picker and focus OBS
    Note over REP,P: OBS offline? repair still reconnects a stale portal before reporting OBS offline
  end
  U->>OB: click Open Selector (Properties)
  OB->>P: CreateSession to SelectSources monitor to Start
  P-->>U: Hyprland share picker (Windows | Outputs | Region)
  U->>P: Outputs then click display then Share
  P-->>OB: stream fd + restore_token
  OB->>PW: connect stream (BGRA, monitor resolution)
  PW-->>OB: frames at 60fps
  OB->>DOC: source settings saved (RestoreToken)
  Note over OB,DOC: obs-ws settings (and doctor capture_probe) redact RestoreToken into redacted_settings_keys
  DOC-->>U: preview live, capture width/height non-zero
  Note over OB,P: after any PipeWire restart the token is void and repair + picker runs again
```

## 3. Recording lifecycle

```mermaid
stateDiagram-v2
  [*] --> Idle
  Idle --> Recording: F1 (global Hyprland bind) / SUPER+ALT+O (obs-rec toggle) / HUD R / StartRecord
  Recording --> Idle: F2 (global Hyprland bind) / SUPER+ALT+O / StopRecord
  Recording --> Paused: ToggleRecordPause (obs-ws pause / HUD P)
  Paused --> Recording: ToggleRecordPause (resume)
  Paused --> Idle: StopRecord
  Recording --> Chapters: obs-ws chapter / HUD + CHAPTER / MARK RETAKE
  Chapters --> Recording
  Recording --> Encoding: encoder thread
  state Encoding {
    [*] --> Video
    Video: x264-1080 gameplay CRF 18 / x264-1440 desktop CRF 18 / VAAPI HEVC Main10 profile=2 CQP 20 / NVENC
    Video --> Audio: 48k stereo, Desktop Audio
    Audio --> MKV: adv_file_output + active-chapters.json
  }
  note right of Recording
    Demo DND: omarchy-shell notifications setDnd (fallback makoctl/dunstctl) + demo-dnd.active marker on start; stop pulls DND only when the marker exists (user DND never clobbered)
    Audio Mixer: obs-ws mute / HUD mute toggles SetInputMute
    Disk guard: disk_low (< 10 GiB free) warns in the HUD header and refuses StartRecord unless forced (--force / force: true)
    Profile check: record_dir_ok false (e.g. fresh default profile, $HOME not expanded by OBS) → HUD REC DIR ! chip; fix with obs-rust apply-profile while OBS is closed
    Pause: only works in the tuned Advanced/MKV profile; obs-ws pause verifies outputPaused and errors otherwise
    obs-rec.state: record_action_with writes it on every start/stop path (CLI, MCP, HUD)
    Chapters: active-chapters.json lives in the state dir until stop
  end note
  Idle --> [*]: obs-close (ConfirmOnExit=false)
```

## 4. Post-production pipeline (`obs-clip`)

```mermaid
flowchart LR
  MKV[(clip.mkv)] --> PROBE[obs-clip probe]
  MKV --> REMUX[remux · lossless MP4]
  MKV --> WEB[web · 1080p H.264]
  MKV --> VERT[vertical · 9:16]
  MKV --> BLUR[blur · privacy region]
  MKV --> SHEET[sheet · contact sheet PNG]
  MKV --> AC[autocut · drop RETAKE chapters]
  MKV --> TRIM[trim · start/end]
  MKV --> CAP[captions · whisper.cpp SRT / --burn MP4<br/>thermal gate before whisper]
  MKV --> BUN[bundle · autocut + web + sheet + rebased chapters.md]
  AC --> BUN
  GATE[thermal ceiling check<br/>config.toml thermal_guard_c<br/>refuses within 2 °C] -.-> BUN
  GATE -.-> WEB
  GATE -.-> VERT
  GATE -.-> BLUR
  GATE -.-> SHEET
  GATE -.->|only with --web| AC
  GATE -.->|only with --web| TRIM
  GATE -.->|always before whisper| CAP
  classDef cy fill:#08131a,stroke:#38e8f2,color:#e6f3f8;
  classDef gr fill:#08160f,stroke:#a7f25a,color:#e6f3f8;
  classDef am fill:#1a1408,stroke:#f6c453,color:#e6f3f8;
  class MKV,PROBE,REMUX,WEB,VERT,BLUR,SHEET,TRIM,CAP cy;
  class BUN,AC gr;
  class GATE am;
```

## 5. Tuning lanes (hot paths)

```mermaid
flowchart TB
  subgraph "Hot path — GPU render + encoder preset"
    GL[OpenGL render] --> VCN[encoder preset<br/>x264-1080 default · x264-1440 · vaapi-hevc / nvenc]
  end
  subgraph "CPU — capped"
    SL[obs.slice CPUQuota 150% weight 50] --> OBS[OBS-Studio-Rust]
    GS[game/other work] --> OTHER[Desktop + game]
  end
  subgraph "Guard"
    GU[thermal guard · thermal_guard_c] --> SL
    GU --> CLIP[obs-clip heavy VAAPI ops]
  end
  subgraph "Data loop"
    PROBE[obs-ws req GetStats<br/>ffprobe + sensors] --> TUNE[bitrate / keyint / preview off / 1080p fallback]
    TUNE --> SL
  end
```

## 6. Agent control plane (zero ports)

```mermaid
flowchart LR
  AG[Any agent/model] -->|stdio JSON-RPC| MCP[obs-ws mcp<br/>obs_ctl: status/audio/doctor/repair/<br/>record/pause/scene/chapter/preview/<br/>window/clip/apply_profile + obs_help]
  AG -->|optional shim| HP[Hermes plugin obs-rust]
  MCP --> CLI[Rust CLI library / binaries]
  HP --> CLI
  HUD[obs-studio-hud Tauri v2] -->|in-process IPC| CLI
  CLI -->|loopback obs-websocket :4455| OBS[OBS-Studio-Rust]
  CLI -->|FFmpeg VAAPI| CLIPS[(web / vertical / blur / bundle / captions)]
  CLI -->|audio mute state + toggles| MIX[Audio Mixer inputs]
  CLI -->|selftest scorecard| HEALTH[(2 MCP tools · setup dry-run · disk · zero HUD ports)]
  CLI -->|apply-profile preset| ENC[(recordEncoder.json + backups)]
  classDef cy fill:#08131a,stroke:#38e8f2,color:#e6f3f8;
  classDef gr fill:#08160f,stroke:#a7f25a,color:#e6f3f8;
  classDef am fill:#1a1408,stroke:#f6c453,color:#e6f3f8;
  class AG,HP,HUD cy;
  class MCP,CLI,HEALTH gr;
  class OBS,CLIPS,MIX,ENC am;
```
