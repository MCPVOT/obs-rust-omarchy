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
