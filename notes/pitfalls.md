# notes

- `--toggle_border` / `--toggle_handle` are SIZES in Yami.obt — assigning a colour logs
  `error: Math operand is not a size or number: toggle_border #... 0`. Do not override.
- Edit `~/.config/obs-studio-rust/user.ini` / profile only while OBS is closed (it rewrites
  user.ini on exit). Restart required for a theme change.
- Idle cost (8060S, 1.1.3-beta.20261230): ~8% CPU of one core, RSS ~220 MB, gpu_busy 6–7%
  with preview ON; PreviewEnabled=false in [BasicWindow] → CPU ~6.2%.
- Never restart OBS while the owner is clicking inside it.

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

- **Zoom restarts OBS** — `obs-zoom` (and the HUD `A−/100%/A+` buttons) closes and relaunches
  OBS to apply `[Appearance] FontScale`, which destroys a live take. It is hard-blocked while
  `outputActive` is true in both the HUD state machine and Rust IPC; change text scale between
  recordings, never mid-take. Never write `user.ini` before both the window and the
  `obs-studio-rust` process have exited (OBS flushes `user.ini` on exit and overwrites it).
- **`obs-ws doctor` / `obs-ws settings` redaction** — `doctor` reports only
  `server_enabled`/`auth_required`/`server_port`/`password_set` for obs-websocket, and
  both `doctor`'s `capture_probe` and `obs-ws settings` drop secret-looking input keys
  (`RestoreToken`, `stream_key`, `auth_header`, …) and list them in
  `redacted_settings_keys`. Never assume a raw token will be printed; never paste secrets
  into issues. `doctor` is also read-only: it detects a stale portal but never restarts
  it — `obs-ws repair` is the action.
- **`obs-rec.state` is synced across surfaces** — `record_action_with` writes
  `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rec.state` on every successful
  record start/stop from the CLI, MCP and the HUD, and the Omarchy bar widget watches that
  file. Still query `obs-ws req GetRecordStatus` for live truth if a request may have raced.
- **Demo DND never clobbers user DND** — demo start arms `makoctl` DND and creates
  `<state_dir>/demo-dnd.active`; a stop pulls DND only when that marker exists, so a
  user-enabled do-not-disturb survives a non-demo recording stop. `obs-rec`, `obs-ws`/MCP
  and the HUD share the same marker state machine.
- **Captions are always thermal-gated** — `obs-clip captions` checks `thermal_guard_c`
  (refuses within 2 °C) before spawning local whisper whether or not `--burn` is passed;
  only a `--burn` re-encode was gated in earlier waves.
- **`ws_host` / `ws_port` in `config.toml` are read** — address precedence is
  `OBS_WS_HOST`/`OBS_WS_PORT` env > `config.toml` `ws_host`/`ws_port` > OBS
  `config.json` `server_port` > `127.0.0.1:4455`.
- **`appimage` expands `~/`** — `OBS_APPIMAGE` env > `config.toml` `appimage` (leading
  `~/` expanded via `$HOME`) > newest `~/Applications/OBS-Studio-Rust-*.AppImage`.
- **Profile edits only while OBS is closed** — `obs-rust apply-profile` and the HUD's FIX
  VAAPI action refuse while `obs-studio-rust` is running (OBS rewrites `user.ini` and the
  profile files on exit). `apply-profile` backs existing files up to
  `*.bak-<unix_ts>` before atomic writes, and VAAPI HEVC still needs the integer
  `"profile": 1` in `recordEncoder.json` (strings parse to 0 →
  `No usable encoding profile found`).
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

