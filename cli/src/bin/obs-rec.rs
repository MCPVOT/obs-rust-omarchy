//! obs-rec — toggle OBS-Studio-Rust recording directly over obs-websocket,
//! show a desktop toast (notify-send, optional) and write `<state_dir>/obs-rec.state`.
//!
//! `--demo` enables Demo Safe Mode: on record start it adds mako's
//! `do-not-disturb` mode + the cross-surface `demo-dnd.active` marker, on stop
//! it removes them only when the marker exists (never clobbers user DND).
//! The same mode can be enabled persistently with `dnd_on_record = true`
//! (e.g. under `[demo]` in config.toml).
use obs_rust_cli::{config_get, demo_dnd_apply, mako_dnd, record_action_force};
use std::process::Command;

fn arg_truthy(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes" | "on"
    )
}

/// Demo Safe Mode is on with `--demo` or `dnd_on_record = true` in config.toml.
fn demo_dnd_enabled(demo_flag: bool) -> bool {
    demo_flag || config_get("dnd_on_record").is_some_and(|v| arg_truthy(&v))
}

/// Spawn `notify-send` directly; a missing binary is ignored (no shell probe).
fn toast(title: &str, body: &str, icon: &str) {
    let _ = Command::new("notify-send")
        .args(["-a", "OBS Studio Rust", "-i", icon, title, body])
        .status();
}

/// Toggle recording; returns `(started, detail, chapters_file)`.
fn toggle(force: bool) -> Result<(bool, String, Option<String>), String> {
    let r = record_action_force("toggle", force)?;
    let ok = r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    let action = r
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if !ok {
        let st = r.get("requestStatus").cloned().unwrap_or_else(|| r.clone());
        return Err(format!("{action} failed: {st}"));
    }
    let started = action == "StartRecord";
    let detail = r
        .get("outputPath")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let chapters = r
        .get("chapters_file")
        .and_then(|v| v.as_str())
        .map(String::from);
    Ok((started, detail, chapters))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("usage: obs-rec [--demo] [--force]  toggle recording (--demo: mako do-not-disturb while recording; --force: bypass low-disk guard)");
        return;
    }
    let demo = args.iter().any(|a| a == "--demo");
    let force = args.iter().any(|a| a == "--force");
    let dnd = demo_dnd_enabled(demo);
    match toggle(force) {
        Ok((started, detail, chapters)) => {
            let act = if started { "StartRecord" } else { "StopRecord" };
            if let Some(add) = demo_dnd_apply(dnd, act) {
                mako_dnd(add);
            }
            let (word, _value, title, icon) = if started {
                ("started", "rec", "OBS: recording started", "media-record")
            } else {
                (
                    "stopped",
                    "idle",
                    "OBS: recording stopped",
                    "media-playback-stop",
                )
            };
            let mut out = if detail.is_empty() {
                format!("{word} ok")
            } else {
                format!("{word} ok {}", detail)
            };
            if let Some(c) = chapters {
                out.push_str(&format!(" chapters={c}"));
            }
            toast(title, &out, icon);
            println!("{out}");
        }
        Err(e) => {
            println!("OBS: toggle failed: {e}");
            toast("OBS: toggle failed", &e, "dialog-warning");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truthy_config_values() {
        for v in ["true", "TRUE", " True ", "1", "yes", "on", "ON"] {
            assert!(arg_truthy(v), "{v} should be truthy");
        }
        for v in ["false", "0", "no", "off", "", "nope"] {
            assert!(!arg_truthy(v), "{v} should not be truthy");
        }
    }

    #[test]
    fn demo_flag_enables_dnd() {
        assert!(demo_dnd_enabled(true));
    }
}
