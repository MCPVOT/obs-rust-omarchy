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
Record a 10 s test clip with the current profile (obs-rec twice), then ffprobe it:
expect hevc Main 2560x1440 60/1 + aac 48k stereo ~40 Mbps; capture
obs-ws req GetStats (activeFps, averageFrameRenderTime) and `sensors` Tctl rows during
the clip. Rules: VAAPI HEVC only (profile int 1), never x264 on the main path; OBS stays
in obs.slice; Tctl must stay below thermal_guard_c (default 87 °C); stop if the guard
fires. Propose: bitrate (30–40 M), keyint, bframes, preview off during gameplay.
Deliver: before/after table + settings diff + data.
```

## 3. Omarchy plugin / keybind task (agent)

```
Repository: obs-rust-omarchy.
Add <feature> as an Omarchy-friendly helper: a subcommand in the 100% Rust CLI (`cli/`,
no shell scripts) or a Quickshell widget under omarchy-plugin/, one Hyprland bind in
~/.config/hypr/bindings.lua (do not touch existing SUPER+ALT+O/K/M/SHIFT+O/=/-/0),
optional row in ~/.config/omarchy/extensions/omarchy-menu.jsonc.
Use obs-ws for state (GetRecordStatus/GetStats), notifications via notify-send or the
Omarchy bar widget. Verify: cargo fmt --check, cargo clippy --all-targets -- -D warnings,
cargo test; hyprctl reload → configerrors empty, run the helper, print the observed state.
```

## 4. Upstream PR to obs-rust/obs-studio (agent)

```
Repo: obs-rust-omarchy → upstream obs-rust/obs-studio.
Candidate: themes/CyanHUD.ovt as a Yami variant (docs under themes/) and/or the
recordEncoder profile-id bug: VAAPI HEVC requires "profile": 1 (integer); strings
parse to 0 → "[hevc_vaapi] No usable encoding profile found". Prove with a 10 s clip on
1.1.3-beta.20261230. High-value only; one PR; include evidence commands, no filler.
Commit identity: MCPVOT <mcpvot@users.noreply.github.com> or contributor's own noreply.
```

## 5. Bug report (human → GitHub issue)

Use `.github/ISSUE_TEMPLATE/bug_report.md`: what broke, expected, steps, exact
`${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rust.log` excerpt (redact tokens),
`obs-ws doctor`, `obs-ws req GetStats`, `ffprobe`/`sensors` if relevant, screenshot.

## 6. HUD / Studio task (agent)

```
Repository: obs-rust-omarchy.
Edit studio/index.html (keep the Cyan HUD palette #04080c / #38e8f2 / #a7f25a / #f6c453 /
#ff6157 / #e6f3f8 — no #fff, no pink/purple, no emoji in panels, tabular monospace
numerals, pure Tauri v2 IPC via window.__TAURI__.core.invoke — never fetch('/api/...'),
never an HTTP server). Keep the 2-tool Rust MCP schema (obs_ctl + obs_help) and
the studio-app/ commands (get_state, get_preview_data_url, get_clips, run_action) in sync.
Verify: dispatch-action payload tests in studio-app/, grep leak guard, and rebuild the app
binary (`cargo build --release --manifest-path studio-app/Cargo.toml`) after UI edits.
```
