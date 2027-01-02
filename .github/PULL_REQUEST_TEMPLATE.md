## What & why

<!-- one paragraph: the real problem/feature, why it matters -->

Fixes #

## Evidence (mandatory — unverified PRs are rejected)

- Commands run + output:
- Screenshot / artefact path (grim / ffprobe / obs-ws / sensors / pw-metadata):
- Tctl before/after (if heavy work):
- Log excerpt (redacted) — `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/obs-rust.log`:

## Value label

- [ ] `high-value` — real fix / feature / tune (score 3–4)
- [ ] `docs` / `test` (score 2)
- [ ] `misc` (score 1)

## Checklist

- [ ] No spam commits (typo/wip/whitespace/format/merge/revert)
- [ ] Themes: no pink/purple, ink not #fff, no `--toggle_border` override; checked log errors
- [ ] Encoder: shipped preset applied (`x264-1080` gameplay default, or `vaapi-hevc` on a quiet iGPU — integer `profile` id); verified with ffprobe
- [ ] Ran via the CPU-capped wrapper (`evox2-build-run`) if building; Tctl < 87 °C
- [ ] No secrets/credentials in diff
- [ ] Docs/notes updated where behaviour changed