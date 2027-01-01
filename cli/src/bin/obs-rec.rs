//! obs-rec — toggle OBS-Studio-Rust recording directly over obs-websocket,
//! show a desktop toast (notify-send, optional) and write `<state_dir>/obs-rec.state`.
//!
//! `--demo` enables Demo Safe Mode: on record start it adds mako's
//! `do-not-disturb` mode, on stop it removes it (best-effort; a missing
//! `makoctl` is ignored). The same mode can be enabled persistently with
//! `dnd_on_record = true` (e.g. under `[demo]` in config.toml).
use obs_rust_cli::{config_get, record_action, state_dir};
use std::path::Path;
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

/// Toggle mako's do-not-disturb mode best-effort; never fails the recording.
fn mako_dnd(add: bool) {
    let flag = if add { "-a" } else { "-r" };
    let _ = Command::new("makoctl")
        .args(["mode", flag, "do-not-disturb"])
        .status();
}

/// Spawn `notify-send` directly; a missing binary is ignored (no shell probe).
fn toast(title: &str, body: &str, icon: &str) {
    let _ = Command::new("notify-send")
        .args(["-a", "OBS Studio Rust", "-i", icon, title, body])
        .status();
}

fn write_state(dir: &Path, value: &str) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join("obs-rec.state"), format!("{value}\n"));
}

/// Toggle recording; returns `(started, detail, chapters_file)`.
fn toggle() -> Result<(bool, String, Option<String>), String> {
    let r = record_action("toggle")?;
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
        println!("usage: obs-rec [--demo]  toggle recording (--demo: mako do-not-disturb while recording)");
        return;
    }
    let demo = args.iter().any(|a| a == "--demo");
    let dnd = demo_dnd_enabled(demo);
    let dir = state_dir();
    match toggle() {
        Ok((started, detail, chapters)) => {
            if dnd {
                mako_dnd(started);
            }
            let (word, value, title, icon) = if started {
                ("started", "rec", "OBS: recording started", "media-record")
            } else {
                (
                    "stopped",
                    "idle",
                    "OBS: recording stopped",
                    "media-playback-stop",
                )
            };
            write_state(&dir, value);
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
