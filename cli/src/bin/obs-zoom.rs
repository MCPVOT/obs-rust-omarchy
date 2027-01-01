//! obs-zoom — bigger/smaller OBS-Studio-Rust UI text (user.ini [Appearance] FontScale).
//! Usage: obs-zoom +|-|0|N|--get  (10 = 100 %, clamps 8..16 for +/-, 6..20 for N)
//!
//! The new value is written only after BOTH the Hyprland window and the
//! obs-studio-rust process have exited: OBS rewrites user.ini from memory when
//! it shuts down, so writing earlier silently loses the change.
use obs_rust_cli::{
    home, hypr_env, launch_obs, obs_running, recording_active_best_effort, request_obs_close,
    wait_obs_gone, zoom_guard_from_status,
};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const SECTION: &str = "[Appearance]";
const KEY: &str = "FontScale=";
const DEFAULT_SCALE: i64 = 10;

fn ini_path() -> String {
    format!("{}/.config/obs-studio-rust/user.ini", home())
}

fn section_bounds(lines: &[String]) -> Option<(usize, usize)> {
    let mut start: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if !t.starts_with('[') {
            continue;
        }
        if let Some(s) = start {
            return Some((s, i));
        }
        if t == SECTION {
            start = Some(i);
        }
    }
    start.map(|s| (s, lines.len()))
}

/// `FontScale` inside `[Appearance]` (other sections are ignored).
fn scale_in(text: &str) -> Option<i64> {
    let lines: Vec<String> = text.lines().map(String::from).collect();
    let (start, end) = section_bounds(&lines)?;
    lines[start + 1..end].iter().find_map(|l| {
        l.trim()
            .strip_prefix(KEY)
            .and_then(|v| v.trim().parse::<i64>().ok())
    })
}

fn read_scale(ini: &str) -> i64 {
    let text = std::fs::read_to_string(ini).unwrap_or_default();
    scale_in(&text).unwrap_or(DEFAULT_SCALE)
}

/// Return `text` with `[Appearance] FontScale` set to `v`, leaving every other
/// key and section untouched and preserving the trailing newline.
fn set_scale(text: &str, v: i64) -> String {
    let trailing_nl = text.is_empty() || text.ends_with('\n');
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    match section_bounds(&lines) {
        Some((start, end)) => {
            let at = (start + 1..end).find(|&i| lines[i].trim_start().starts_with(KEY));
            match at {
                Some(i) => {
                    let indent: String =
                        lines[i].chars().take_while(|c| c.is_whitespace()).collect();
                    lines[i] = format!("{indent}{KEY}{v}");
                }
                None => lines.insert(start + 1, format!("{KEY}{v}")),
            }
        }
        None => {
            let needs_gap = lines.last().map(|l| !l.trim().is_empty()).unwrap_or(false);
            if needs_gap {
                lines.push(String::new());
            }
            lines.push(SECTION.to_string());
            lines.push(format!("{KEY}{v}"));
        }
    }
    let mut out = lines.join("\n");
    if trailing_nl {
        out.push('\n');
    }
    out
}

fn write_scale(ini: &str, v: i64) {
    if let Some(dir) = Path::new(ini).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = std::fs::read_to_string(ini).unwrap_or_default();
    let out = set_scale(&text, v);
    let tmp = format!("{ini}.tmp-{}", std::process::id());
    if std::fs::write(&tmp, &out).is_ok() && std::fs::rename(&tmp, ini).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::write(ini, out);
}

fn main() {
    hypr_env();
    let ini = ini_path();
    let cur = read_scale(&ini);
    let arg = std::env::args().nth(1).unwrap_or_else(|| "+".into());
    match arg.as_str() {
        "--get" | "-g" => {
            println!("FontScale={cur}");
            return;
        }
        "-h" | "--help" => {
            println!("usage: obs-zoom +|-|0|N|--get");
            return;
        }
        _ => {}
    }
    let new = match arg.as_str() {
        "+" | "up" | "bigger" => (cur + 1).min(16),
        "-" | "down" | "smaller" => (cur - 1).max(8),
        "0" | "reset" => DEFAULT_SCALE,
        n => match n.parse::<i64>() {
            Ok(v) => v.clamp(6, 20),
            Err(_) => {
                eprintln!("usage: obs-zoom +|-|0|N|--get");
                std::process::exit(2);
            }
        },
    };
    if let Err(e) = zoom_guard_from_status(recording_active_best_effort()) {
        eprintln!("obs-zoom: {e}");
        std::process::exit(1);
    }
    if new == cur {
        println!("FontScale already {cur}");
        return;
    }
    if obs_running() {
        let _ = request_obs_close();
        if !wait_obs_gone(Duration::from_secs(20)) {
            eprintln!("obs-zoom: OBS did not exit within 20s; user.ini left untouched");
            std::process::exit(1);
        }
    }
    write_scale(&ini, new);
    if let Err(e) = launch_obs() {
        eprintln!("obs-zoom: relaunch failed: {e}");
        std::process::exit(1);
    }
    let msg = format!("OBS font scale {cur} -> {new} ({}%)", new * 10);
    let _ = Command::new("notify-send")
        .args(["-a", "OBS Studio Rust", &msg])
        .status();
    println!("{msg}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmp_ini(tag: &str) -> String {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("obs-zoom-test-{}-{tag}-{n}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("user.ini").to_string_lossy().to_string()
    }

    fn cleanup(ini: &str) {
        if let Some(dir) = Path::new(ini).parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn read_scale_reads_the_file_contents() {
        let ini = tmp_ini("read");
        std::fs::write(
            &ini,
            "[General]\nConfirmOnExit=false\n\n[Appearance]\nFontScale=12\nDensity=1\n",
        )
        .unwrap();
        assert_eq!(read_scale(&ini), 12);
        // Missing file → default 10.
        assert_eq!(read_scale("/nonexistent/obs-zoom-test/user.ini"), 10);
        // File without the key → default 10.
        std::fs::write(&ini, "[Appearance]\nDensity=1\n").unwrap();
        assert_eq!(read_scale(&ini), 10);
        // A FontScale in another section must not leak in.
        std::fs::write(&ini, "[Other]\nFontScale=99\n[Appearance]\nDensity=1\n").unwrap();
        assert_eq!(read_scale(&ini), 10);
        cleanup(&ini);
    }

    #[test]
    fn write_scale_replaces_existing_value() {
        let ini = tmp_ini("replace");
        std::fs::write(
            &ini,
            "[General]\nConfirmOnExit=false\n\n[Appearance]\nFontScale=11\nDensity=1\n",
        )
        .unwrap();
        write_scale(&ini, 14);
        let out = std::fs::read_to_string(&ini).unwrap();
        assert!(
            out.contains("[Appearance]\nFontScale=14\nDensity=1\n"),
            "{out}"
        );
        assert!(out.contains("ConfirmOnExit=false"));
        assert!(out.ends_with('\n'));
        assert_eq!(read_scale(&ini), 14);
        cleanup(&ini);
    }

    #[test]
    fn write_scale_inserts_into_existing_section() {
        let ini = tmp_ini("insert");
        std::fs::write(
            &ini,
            "[General]\nConfirmOnExit=false\n\n[Appearance]\nDensity=1\n",
        )
        .unwrap();
        write_scale(&ini, 9);
        let out = std::fs::read_to_string(&ini).unwrap();
        assert!(
            out.contains("[Appearance]\nFontScale=9\nDensity=1\n"),
            "{out}"
        );
        assert_eq!(read_scale(&ini), 9);
        cleanup(&ini);
    }

    #[test]
    fn write_scale_appends_missing_section() {
        let ini = tmp_ini("append");
        std::fs::write(&ini, "[General]\nConfirmOnExit=false\n").unwrap();
        write_scale(&ini, 8);
        let out = std::fs::read_to_string(&ini).unwrap();
        assert!(out.contains("[Appearance]"), "{out}");
        assert!(out.ends_with('\n'));
        assert_eq!(read_scale(&ini), 8);
        // Empty file → section created.
        std::fs::write(&ini, "").unwrap();
        write_scale(&ini, 10);
        assert_eq!(read_scale(&ini), 10);
        cleanup(&ini);
    }

    #[test]
    fn write_scale_leaves_other_sections_alone() {
        let ini = tmp_ini("sections");
        std::fs::write(
            &ini,
            "[Other]\nFontScale=99\n[Appearance]\nFontScale=11\n[Video]\nBaseCX=1\n",
        )
        .unwrap();
        write_scale(&ini, 13);
        let out = std::fs::read_to_string(&ini).unwrap();
        assert!(out.contains("[Other]\nFontScale=99\n"), "{out}");
        assert!(out.contains("[Appearance]\nFontScale=13\n"), "{out}");
        assert!(out.contains("[Video]\nBaseCX=1\n"), "{out}");
        assert_eq!(read_scale(&ini), 13);
        cleanup(&ini);
    }

    #[test]
    fn frame_scale_roundtrip_via_reader() {
        let ini: PathBuf = tmp_ini("roundtrip").into();
        let s = ini.to_string_lossy().to_string();
        std::fs::write(&ini, "[Appearance]\nFontScale=15\n").unwrap();
        assert_eq!(read_scale(&s), 15);
        write_scale(&s, 16);
        assert_eq!(read_scale(&s), 16);
        cleanup(&s);
    }
}
