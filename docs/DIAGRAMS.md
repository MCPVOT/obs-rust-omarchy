# Diagrams — OBS-Studio-Rust on Omarchy/Hyprland (Mermaid)

GitHub renders these Mermaid blocks. This file is the engineering map kept in git; the live
runtime can be inspected with `obs-ws doctor`, the native Studio HUD (`obs-studio-hud`) or
`obs-ws preview`. There is no hosted server or HTTP listener in the companion stack.

## 1. System map

```mermaid
flowchart LR
  subgraph Capture
    M[Monitor] --> P[xdg-desktop-portal-hyprland<br/>ScreenCast picker + RestoreToken]
    P -->|BGRA frames| SRC[OBS: pipewire-screen-capture-source]
    PTL[drop-in: PartOf=pipewire.service] -.-> P
  end

  subgraph OBS[OBS-Studio-Rust 1.1.3-beta · obs.slice 150% CPU]
    SRC --> GTH[obs_graphics_thread<br/>OpenGL EGL · GPU render]
    GTH --> ENC[FFmpeg VAAPI / NVENC<br/>GPU encode · CBR]
    GTH --> PRV[Preview]
    ENC --> MKV[(~/Videos/OBS-Rust/*.mkv)]
    AU[Desktop Audio monitor<br/>Mic/Aux muted] --> ENC
  end

  subgraph Audio
    PW[PipeWire] --> HS[Audio out]
    APP[Apps / game audio] --> PW
    PW -->|monitor| AU
  end

  WS[obs-websocket<br/>127.0.0.1:4455 loopback] -.-> OBS
  KEY[Hyprland keybinds] --> CLI[Rust CLI<br/>obs-ws / obs-rec / obs-open / obs-close /<br/>obs-move / obs-zoom / obs-size / obs-clip]
  CLI --> WS
  MCP[obs-ws mcp<br/>obs_ctl + obs_help] --> WS
  HUD[obs-studio-hud<br/>Tauri v2 · in-process IPC · zero ports] --> CLI
  HP[Hermes plugin obs-rust] --> CLI
  OB[Omarchy bar widget mcpvot.obs-rust] --> CLI
  RECSTATE[obs-rec.state] --> OB
  CLIP[obs-clip bundle / captions] --> MKV
```

## 2. Capture start (sequence)

```mermaid
sequenceDiagram
  actor U as User
  participant OB as OBS Rust
  participant CLI as obs-ws CLI / HUD
  participant P as xdg-desktop-portal-hyprland
  participant PW as PipeWire
  U->>CLI: obs-ws doctor (or HUD refresh)
  CLI->>CLI: compare portal vs pipewire start times
  alt stale portal / capture 0x0
    CLI->>P: systemctl --user restart xdg-desktop-portal-hyprland
    CLI->>OB: fit source bounds OBS_BOUNDS_SCALE_INNER
  end
  U->>OB: click Open Selector (Properties)
  OB->>P: CreateSession → SelectSources(monitor) → Start
  P-->>U: Hyprland share picker (Windows | Outputs | Region)
  U->>P: Outputs → click display → Share
  P-->>OB: stream fd + restore_token
  OB->>PW: connect stream (BGRA, monitor resolution)
  PW-->>OB: frames @60fps
  OB->>CLI: source settings saved (RestoreToken)
  CLI-->>U: preview live, capture width/height non-zero
  Note over OB,P: after any PipeWire restart the token is void → repair + picker again
```

## 3. Recording lifecycle

```mermaid
stateDiagram-v2
  [*] --> Idle
  Idle --> Recording: SUPER+ALT+O (obs-rec toggle) / HUD R / StartRecord
  Recording --> Idle: SUPER+ALT+O / StopRecord
  Recording --> Paused: pauseRecord (obs-ws pause / HUD P)
  Paused --> Recording: resume
  Recording --> Chapters: obs-ws chapter / HUD + CHAPTER / MARK RETAKE
  Chapters --> Recording
  Recording --> Encoding: GPU encode thread
  state Encoding {
    [*] --> Video
    Video: GPU encoder (VAAPI HEVC profile=1 CBR / NVENC)
    Video --> Audio: 48k stereo, Desktop Audio
    Audio --> MKV: adv_file_output + .chapters.json sidecar
  }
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
  MKV --> CAP[captions · whisper.cpp SRT / --burn MP4]
  MKV --> BUN[bundle · autocut + web + sheet + rebased chapters.md]
  AC --> BUN
  GATE[thermal ceiling check<br/>config.toml thermal_guard_c] -.-> BUN
  GATE -.-> WEB
  GATE -.-> VERT
  GATE -.-> BLUR
  GATE -.-> CAP
```

## 5. Tuning lanes (hot paths)

```mermaid
flowchart TB
  subgraph "Hot path — kept on the GPU"
    GL[OpenGL render] --> VCN[VAAPI / NVENC encode]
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
  AG[Any agent/model] -->|stdio JSON-RPC| MCP[obs-ws mcp<br/>obs_ctl + obs_help]
  AG -->|optional shim| HP[Hermes plugin obs-rust]
  MCP --> CLI[Rust CLI library / binaries]
  HP --> CLI
  HUD[obs-studio-hud Tauri v2] -->|in-process IPC| CLI
  CLI -->|loopback obs-websocket :4455| OBS[OBS-Studio-Rust]
  CLI -->|FFmpeg VAAPI| CLIPS[(web / vertical / blur / bundle / captions)]
```
