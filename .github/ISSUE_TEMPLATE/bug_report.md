---
name: Bug report
about: Something broke in the OBS-Studio-Rust setup (theme, capture, encoder, keybinds)
labels: bug
---

**What happened / expected**

**Steps to reproduce**

**Environment**
- OBS-Studio-Rust: (app log header, e.g. `1.1.3-beta.20261230 (based on OBS 33.0.0-beta.6)`)
- Output of `obs-ws req GetStats`:
- `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rust.log` excerpt (REDACT tokens/passwords):
- If capture: `obs-ws doctor`, `obs-ws settings`, `pw-top` one line, portal picker result
- If encoder: `ffprobe -v error -show_entries format=duration,size,bit_rate:stream=codec_name,width,height,avg_frame_rate,profile -of default=nw=1 <file>`
- If UI: screenshot path
- Tctl / GPU: `sensors | grep Tctl`, `cat /sys/class/drm/card*/device/gpu_busy_percent`