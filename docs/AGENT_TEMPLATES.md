# Agent & human templates

Paste-ready prompts. They assume the safety rules in `AGENTS.md` / `CONTRIBUTING.md`.
Attach evidence (screenshot path, command output) to every result.

## 1. Theme task (agent)

```
Repository: obs-rust-omarchy (read AGENTS.md, notes/pitfalls.md first).
Environment: OBS-Studio-Rust 1.1.3-beta.20261230, config ~/.config/obs-studio-rust,
theme ~/.config/obs-studio-rust/themes/CyanHUD.ovt (extends com.obsproject.Yami).
Goal: <describe the UI-UX change, e.g. "make combo focus ring cyan + raise list contrast">.
Rules: edit only the .ovt; never override --toggle_border/--toggle_handle (they are sizes);
edit while OBS is closed; restart with obs-close/obs-open; check the obs-rust log in
${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/ for "Math operand"/theme errors;
screenshot the window with grim and attach it; no pink/purple, ink #e6f3f8 not #fff;
mono font stays. Deliver: diff of CyanHUD.ovt, before/after screenshot, verification line
from the log.
```

## 2. Encoder / performance tune (agent)

```
Repository: obs-rust-omarchy.
Run `obs-ws doctor` (read-only) and `obs-ws selftest` first; record a 10 s test clip with the
current profile (obs-rec twice), then ffprobe it. On the Strix Halo reference the gameplay
default is `x264-1080`: 1920x1080 60/1 h264 High, CRF 18 veryfast, `obs_x264`, NV12,
OutputCX/CY 1920x1080 (BaseCX/CY 2560x1440), MKV + aac 48k stereo; `x264-1440` is the
same x264 settings at OutputCX/CY 2560x1440 = base canvas (no rescale, no replay buffer)
for desktop/demo capture on a quiet machine; `vaapi-hevc` is
2560x1440 60/1 hevc Main10 (profile 2), CQP 20 constant quality, P010, 2 s keyint, MKV.
Capture obs-ws req GetStats (activeFps, averageFrameRenderTime) and `sensors` Tctl rows
during the clip. Rules: with a game running the iGPU hits its 85 W cap and VAAPI HEVC
1440p60 CQP 20 dropped 4421/7628 frames (58.0 % encoding lag, 7.0 % render lag); x264
veryfast 1080p60 CRF 18 is the safe gameplay default (5.4× realtime idle, 0 skipped frames
in a 6 s test). If the encoder is missing/none cite `obs-ws doctor` and propose `obs-rust
apply-profile --preset x264-1080` (gameplay default; or `--preset x264-1440` for
desktop/demo capture, `--preset vaapi-hevc` for the no-game iGPU) with OBS closed (it backs
up existing files; --dry-run reports obs_running and planned files first; a matching
profile is a no-op); verify Mic/Aux is muted via `obs-ws mute`;
never VAAPI HEVC 1440p60 while a game saturates the iGPU; OBS stays in obs.slice; Tctl must
stay below thermal_guard_c (default 87 °C — enforced by obs-clip); stop if the guard fires.
Propose: x264 CRF/preset, keyint, preview off during gameplay, or VAAPI HEVC bitrate/keyint
only when the iGPU budget allows.
Deliver: before/after table + settings diff + data.
```

## 3. Omarchy plugin / keybind task (agent)

```
Repository: obs-rust-omarchy.
The bar widget is already packaged at omarchy-plugin/mcpvot.obs-rust/ (standalone
MCPVOT/omarchy-obs-rust) — extend it rather than starting a new plugin.
Goal: add <feature> as an Omarchy-friendly helper: a subcommand in the 100% Rust CLI (`cli/`,
no shell scripts) or a Quickshell widget under omarchy-plugin/, one Hyprland bind in
~/.config/hypr/bindings.lua (do not touch existing SUPER+ALT+O/K/M/SHIFT+O/=/-/0 and the global F1/F2 record keys),
optional row in ~/.config/omarchy/extensions/omarchy-menu.jsonc.
Use obs-ws for state (GetRecordStatus/GetStats; record_action_with syncs obs-rec.state on
every successful start/stop from obs-rec, obs-ws, HUD and MCP — failed starts never write rec
— and live chapters live in active-chapters.json), notifications via notify-send or
the Omarchy bar widget. Verify: cargo fmt --check, cargo clippy --all-targets -- -D warnings,
cargo test; omarchy plugin validate; hyprctl reload → configerrors empty, run the helper,
print the observed state.
```

## 4. Upstream PR to obs-rust/obs-studio (agent)

```
Repo: obs-rust-omarchy → upstream obs-rust/obs-studio.
Candidate: themes/CyanHUD.ovt as a Yami variant (docs under themes/) and/or the
recordEncoder profile-id bug: VAAPI HEVC requires an integer "profile" (2 = Main10); strings
parse to 0 → "[hevc_vaapi] No usable encoding profile found". Prove with a 10 s clip on
1.1.3-beta.20261230. High-value only; one PR; include evidence commands, no filler.
Commit identity: MCPVOT <mcpvot@users.noreply.github.com> or contributor's own noreply.
```

## 5. Bug report (human → GitHub issue)

Use `.github/ISSUE_TEMPLATE/bug_report.md`: what broke, expected, steps, exact
`${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rust.log` excerpt (redact tokens),
`obs-ws doctor` (read-only — never edits anything on its own), `obs-ws selftest`,
`obs-ws req GetStats`, `ffprobe`/`sensors` if relevant, screenshot. Mention whether
`obs-rec.state` / `active-chapters.json` changed and whether `obs-ws repair` was tried.

## 6. HUD / Studio task (agent)

```
Repository: obs-rust-omarchy.
Edit studio/index.html (keep the Cyan HUD palette #04080c / #38e8f2 / #a7f25a / #f6c453 /
#ff6157 / #e6f3f8 — no #fff, no pink/purple, no emoji in panels, tabular monospace
numerals, pure Tauri v2 IPC via window.__TAURI__.core.invoke — never fetch('/api/...'),
never an HTTP server, never window.prompt). Keep the 2-tool Rust MCP schema (obs_ctl +
obs_help) and the studio-app/ commands in sync: get_state (incl. audio, disk_free_gb/
disk_low, whisper_ready, profile/encoder, clip_progress), get_preview_data_url,
get_image_data_url({path}), get_chapters_md({path}) (confined .md inside videos_dir,
≤ 256 KiB, textContent-only inline <pre>), get_clips, run_action (incl. mute {input, muted?},
open_path {path} confined to videos_dir, apply_profile {preset, dry_run?}); clip receipts
carry data.output/sheet_png/web_mp4/chapters_md/vertical_mp4/srt. Preserve the existing
Wave 7-9 behaviour: inline TRIM/BLUR drawers, Contact-Sheet QA lightbox (#lightbox, Esc + ×
CLOSE, OPEN FILE via open_path), last-output bar (VIEW SHEET / VIEW CHAPTERS / OPEN OUTPUT),
clip-row "clipping…" busy/progress state for long bundles (elapsed ticker + clip_progress),
Audio Mixer, Disk chip, FIX ENCODER button
(visible for encoder none/missing → default preset; `obs_x264` → `x264-1080` only when
`profile_preset` is neither `x264-1080` nor `x264-1440`; enabled only while OBS is
closed), Demo DND cleanup,
offline repair, and live zoom buttons enabled whenever OBS is reachable (tooltip "Change OBS
text scale (live, no restart)", no recording guard).
Verify: node --check on the extracted <script> block, dispatch-action payload tests in
studio-app/, grep leak guard (no /home/ paths, #fff, pink/purple, fetch(, window.prompt),
and rebuild the app binary (cargo build --release --manifest-path studio-app/Cargo.toml)
after UI edits.
```
