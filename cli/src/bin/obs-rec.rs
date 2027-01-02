//! obs-rec — toggle OBS-Studio-Rust recording directly over obs-websocket,
//! show a desktop toast (notify-send, optional) and write `<state_dir>/obs-rec.state`.
//!
//! `--demo` enables Demo Safe Mode: on record start it adds mako's
//! `do-not-disturb` mode + the cross-surface `demo-dnd.active` marker, on stop
//! it removes them only when the marker exists (never clobbers user DND).
//! The same mode can be enabled persistently with `dnd_on_record = true`
//! (e.g. under `[demo]` in config.toml).
//!
//! `--max-minutes N` (1..=480) arms an optional auto-stop: when this command
//! starts a recording it spawns a detached self-timer (`--timer <secs>`) that
//! sleeps N*60 seconds and then runs `obs-ws stop-record`.
use obs_rust_cli::{
    config_get, demo_dnd_apply, mako_dnd, parse_max_minutes, record_action_force, run_sibling,
};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Hard cap for `--max-minutes` (8 hours); mirrors `AUTO_STOP_MAX_MINUTES`.
const MAX_MINUTES_CAP: u64 = 480;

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

/// Parsed obs-rec arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RecArgs {
    demo: bool,
    force: bool,
    max_minutes: Option<u64>,
    timer_s: Option<u64>,
    help: bool,
}

fn parse_max_minutes_arg(raw: &str) -> Result<u64, String> {
    let v = parse_max_minutes(Some(&serde_json::json!(raw.trim())))
        .map_err(|e| format!("--max-minutes: {e}"))?;
    match v {
        Some(n) => Ok(n),
        None => Err("--max-minutes must be between 1 and 480".into()),
    }
}

/// Parse `obs-rec` CLI arguments. `--max-minutes N` (or `=N`) must be an
/// integer in `1..=480`; `--timer SECS` is the internal detached self-timer
/// mode (1..=28800 seconds).
fn parse_rec_args(args: &[String]) -> Result<RecArgs, String> {
    let mut out = RecArgs {
        demo: false,
        force: false,
        max_minutes: None,
        timer_s: None,
        help: false,
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-h" | "--help" => out.help = true,
            "--demo" => out.demo = true,
            "--force" => out.force = true,
            "--max-minutes" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "--max-minutes requires a value (1..=480)".to_string())?;
                out.max_minutes = Some(parse_max_minutes_arg(raw)?);
                i += 1;
            }
            other if other.starts_with("--max-minutes=") => {
                let raw = other.trim_start_matches("--max-minutes=");
                out.max_minutes = Some(parse_max_minutes_arg(raw)?);
            }
            "--timer" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "--timer requires seconds (1..=28800)".to_string())?;
                let secs: u64 = raw
                    .trim()
                    .parse()
                    .map_err(|_| format!("invalid --timer seconds {raw:?}"))?;
                if secs == 0 || secs > MAX_MINUTES_CAP * 60 {
                    return Err(format!(
                        "--timer seconds must be between 1 and {}",
                        MAX_MINUTES_CAP * 60
                    ));
                }
                out.timer_s = Some(secs);
                i += 1;
            }
            other => return Err(format!("unknown obs-rec argument {other:?}")),
        }
        i += 1;
    }
    Ok(out)
}

/// Spawn `notify-send` directly; a missing binary is ignored (no shell probe).
fn toast(title: &str, body: &str, icon: &str) {
    let _ = Command::new("notify-send")
        .args(["-a", "OBS Studio Rust", "-i", icon, title, body])
        .status();
}

/// Toggle recording; returns `(started, detail, chapters_file, qa)`.
fn toggle(
    force: bool,
) -> Result<(bool, String, Option<String>, Option<serde_json::Value>), String> {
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
    let qa = r.get("qa").cloned();
    Ok((started, detail, chapters, qa))
}

/// Spawn a detached copy of this binary in `--timer <secs>` mode (own process
/// group, null stdio); it outlives obs-rec and stops the recording on expiry.
fn spawn_timer(secs: u64) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.arg("--timer")
        .arg(secs.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .map_err(|e| format!("spawn auto-stop timer: {e}"))?;
    Ok(())
}

/// Detached self-timer: sleep `secs`, then run `obs-ws stop-record`.
fn run_timer(secs: u64) -> i32 {
    std::thread::sleep(Duration::from_secs(secs));
    match run_sibling("obs-ws", &["stop-record"]) {
        Ok((true, _)) => 0,
        Ok((false, text)) => {
            eprintln!("obs-rec: auto-stop failed: {}", text.trim());
            1
        }
        Err(e) => {
            eprintln!("obs-rec: auto-stop failed: {e}");
            1
        }
    }
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let parsed = match parse_rec_args(&raw) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("obs-rec: {e}");
            std::process::exit(2);
        }
    };
    if parsed.help {
        println!(
            "usage: obs-rec [--demo] [--force] [--max-minutes N]  toggle recording (--demo: mako do-not-disturb while recording; --force: bypass low-disk guard; --max-minutes N: auto-stop after N minutes, 1..=480)"
        );
        return;
    }
    if let Some(secs) = parsed.timer_s {
        std::process::exit(run_timer(secs));
    }
    let dnd = demo_dnd_enabled(parsed.demo);
    match toggle(parsed.force) {
        Ok((started, detail, chapters, qa)) => {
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
            if !started {
                if let Some(q) = qa.as_ref() {
                    let line = obs_rust_cli::qa_summary(q);
                    if !line.is_empty() {
                        out.push_str(&format!(" · {line}"));
                    }
                }
            }
            if started {
                if let Some(m) = parsed.max_minutes {
                    match spawn_timer(m.saturating_mul(60)) {
                        Ok(()) => out.push_str(&format!(" auto_stop={m}m")),
                        Err(e) => eprintln!("obs-rec: warning: {e}"),
                    }
                }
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

    fn parse(xs: &[&str]) -> Result<RecArgs, String> {
        let owned: Vec<String> = xs.iter().map(|s| s.to_string()).collect();
        parse_rec_args(&owned)
    }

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

    #[test]
    fn max_minutes_args_parse_and_validate() {
        let p = parse(&["--demo", "--max-minutes", "30", "--force"]).unwrap();
        assert!(p.demo && p.force);
        assert_eq!(p.max_minutes, Some(30));
        assert_eq!(parse(&["--max-minutes=45"]).unwrap().max_minutes, Some(45));
        assert_eq!(parse(&[]).unwrap().max_minutes, None);
        assert_eq!(
            parse(&["--max-minutes", "480"]).unwrap().max_minutes,
            Some(480)
        );
        assert_eq!(parse(&["--max-minutes", "1"]).unwrap().max_minutes, Some(1));

        for bad in [
            vec!["--max-minutes"],
            vec!["--max-minutes", "0"],
            vec!["--max-minutes", "481"],
            vec!["--max-minutes=481"],
            vec!["--max-minutes", "abc"],
            vec!["--max-minutes", "-5"],
            vec!["--max-minutes", "1.5"],
            vec!["--bogus"],
        ] {
            assert!(parse(&bad).is_err(), "{bad:?} should fail");
        }
        let err = parse(&["--max-minutes", "481"]).unwrap_err();
        assert!(err.contains("--max-minutes"), "{err}");
        assert!(err.contains("exceeds"), "{err}");
        let err = parse(&["--max-minutes", "0"]).unwrap_err();
        assert!(err.contains("between 1 and 480"), "{err}");
        let err = parse(&["--max-minutes"]).unwrap_err();
        assert!(err.contains("requires a value"), "{err}");
    }

    #[test]
    fn timer_and_help_args_parse() {
        let t = parse(&["--timer", "120"]).unwrap();
        assert_eq!(t.timer_s, Some(120));
        assert!(!t.demo && !t.force && t.max_minutes.is_none());
        assert!(parse(&["--timer", "0"]).is_err());
        assert!(parse(&["--timer", "28801"]).is_err());
        assert!(parse(&["--timer"]).is_err());
        assert!(parse(&["--timer", "abc"]).is_err());
        assert!(parse(&["--help"]).unwrap().help);
        assert!(parse(&["-h"]).unwrap().help);
    }
}
