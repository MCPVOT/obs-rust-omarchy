# Security policy

## Reporting a vulnerability

Open a **private** GitHub security advisory:
<https://github.com/MCPVOT/obs-rust-omarchy/security/advisories/new>

Please do not open a public issue for a vulnerability. Include the affected
binary/command, the version or commit, and a minimal reproduction. An initial
reply usually arrives within a few days.

## Design invariants (what we promise)

- **Local only, zero listening ports.** There is no hosted backend, no HTTP
  server and nothing in this repository binds a TCP port. `obs-ws` is a
  *client* of OBS's own loopback websocket (`127.0.0.1:4455`); `obs-studio-hud`
  talks to the OBS process directly over in-process Tauri IPC. Verify with
  `ss -tlnp` — no `obs-studio` sockets.
- **No secrets in output.** The obs-websocket password lives only in
  `~/.config/obs-studio-rust/plugin_config/obs-websocket/config.json`. Every
  command (`obs-ws doctor`, `status`, receipts, logs) redacts it; nothing in
  this repo ships a credential, token, API key or `.env` file.
- **Privacy while recording.** `obs-rec --demo` toggles Do-Not-Disturb;
  `obs-clip blur` blurs chosen regions of a clip; recordings stay on the local
  disk and nothing is uploaded anywhere. Never record a screen showing
  credentials or customer data — see `docs/AGENT-WORKFLOWS.md` for the
  recording privacy rule.
- **The Hermes plugin is a thin local shim.** `hermes-plugin/` spawns only the
  local `obs-ws` / `obs-clip` / `obs-studio-hud` binaries; it makes no network
  calls, sends no telemetry and never reads the websocket password.
- **Public-repo hygiene is enforced in CI.** A leak-guard step fails the build
  on usernames (`/home/<user>`), hardcoded UIDs, RFC1918 / Tailscale-CGNAT
  addresses, macOS user home paths or obvious secrets in docs, config and tests.
- **Everything is reversible.** Config edits back up to `*.bak-<ts>`;
  `obs-rust apply-profile` refuses while OBS runs; nothing is deleted without
  an explicit command.

## Supported versions

`main` is the supported line (rolling releases). Security fixes land on `main`.

## Scope

This repository: the Rust CLI (`cli/`), the Studio HUD (`studio-app/`,
`studio/index.html`), `themes/`, `profiles/`, `hermes-plugin/`,
`omarchy-plugin/`, the helper scripts and the docs/assets. Vulnerabilities in
OBS-Studio-Rust itself belong to <https://github.com/obs-rust/obs-studio>.
