//! obs-zoom — bigger/smaller OBS-Studio-Rust UI text.
//!
//! LIVE mode writes `--font_base_value: N;` inside the `@OBSThemeVars` block of
//! the active variant theme (`~/.config/obs-studio-rust/themes/<Theme>.ovt`).
//! With `[Appearance] AutoReload=true` OBS watches the theme file and reloads
//! it instantly, even while recording — no OBS restart, no recording guard.
//!
//! Legacy fallback (`--restart`, or when AutoReload is not true / the active
//! theme file is missing) writes `[Appearance] FontScale` and restarts OBS
//! after both the window and the `obs-studio-rust` process have exited: OBS
//! rewrites `user.ini` from memory on shutdown, so writing earlier loses it.
//!
//! Usage: obs-zoom [--restart] +|-|0|N|--get  (10 = 100 %, clamps 8..16 for
//! +/-, 6..20 for N).
use obs_rust_cli::{
    home, hypr_env, launch_obs, obs_running, recording_active_best_effort, request_obs_close,
    wait_obs_gone, zoom_guard_from_status,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const SECTION: &str = "[Appearance]";
const KEY: &str = "FontScale=";
const DEFAULT_SCALE: i64 = 10;
const THEME_VAR_PREFIX: &str = "--font_base_value:";
const DEFAULT_THEME_FILE: &str = "CyanHUD.ovt";
const USAGE: &str = "usage: obs-zoom [--restart] +|-|0|N|--get";
const AUTORELOAD_HINT: &str = "obs-zoom: [Appearance] AutoReload=true is not set; using FontScale + OBS restart. Run `obs-rust setup` to enable live theme reload.";

fn config_dir() -> PathBuf {
    Path::new(&home()).join(".config/obs-studio-rust")
}

fn ini_path() -> PathBuf {
    config_dir().join("user.ini")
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

/* ---------------- live theme override ---------------- */

/// Theme id `com.obsproject.Yami.CyanHUD` → `CyanHUD.ovt` (base id
/// `com.obsproject.Yami` → `Yami.ovt`). Path separators are rejected.
fn theme_filename_from_id(theme_id: &str) -> Option<String> {
    let id = theme_id.trim();
    if id.is_empty() {
        return None;
    }
    let variant = id.rsplit('.').next().unwrap_or(id).trim();
    if variant.is_empty()
        || variant.contains('/')
        || variant.contains('\\')
        || variant == "."
        || variant == ".."
    {
        return None;
    }
    Some(format!("{variant}.ovt"))
}

/// Active theme file under `<config>/themes/`, derived from `user.ini`
/// `[Appearance] Theme`; falls back to `CyanHUD.ovt` when unset/invalid.
fn active_theme_path(config_dir: &Path, ini_text: &str) -> PathBuf {
    let name = obs_rust_cli::ini_get(ini_text, "Appearance", "Theme")
        .and_then(|id| theme_filename_from_id(&id))
        .unwrap_or_else(|| DEFAULT_THEME_FILE.to_string());
    config_dir.join("themes").join(name)
}

/// Net `{` minus `}` count for one line, ignoring CSS comments and strings.
fn brace_delta(line: &str, in_comment: &mut bool) -> i32 {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut delta = 0i32;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        if *in_comment {
            if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                *in_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                *in_comment = true;
                i += 2;
            }
            b'\'' | b'"' => {
                quote = Some(bytes[i]);
                i += 1;
            }
            b'{' => {
                delta += 1;
                i += 1;
            }
            b'}' => {
                delta -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    delta
}

/// Inclusive line range `(header, closing_brace)` of the `@OBSThemeVars` block.
fn theme_vars_bounds(lines: &[String]) -> Option<(usize, usize)> {
    let start = lines
        .iter()
        .position(|l| l.trim_start().starts_with("@OBSThemeVars"))?;
    let mut depth = 0i32;
    let mut opened = false;
    let mut in_comment = false;
    for (i, line) in lines.iter().enumerate().skip(start) {
        depth += brace_delta(line, &mut in_comment);
        if depth > 0 {
            opened = true;
        }
        if opened && depth <= 0 {
            return Some((start, i));
        }
    }
    None
}

fn parse_override_value(line: &str) -> Option<i64> {
    let rest = line.trim().strip_prefix(THEME_VAR_PREFIX)?;
    let rest = rest.trim();
    let rest = rest.strip_suffix(';').unwrap_or(rest).trim();
    rest.parse::<i64>().ok()
}

/// `--font_base_value` override inside `@OBSThemeVars` (outside ignored).
fn theme_override_in(text: &str) -> Option<i64> {
    let lines: Vec<String> = text.lines().map(String::from).collect();
    let (start, end) = theme_vars_bounds(&lines)?;
    lines[start + 1..end]
        .iter()
        .find_map(|l| parse_override_value(l))
}

/// Return `text` with `--font_base_value: v;` inside `@OBSThemeVars`.
/// Replaces any existing override in place (never duplicates it); when absent
/// inserts it just before the block's closing brace. Other sections are left
/// untouched and the trailing newline is preserved. `None` when the theme has
/// no `@OBSThemeVars` block.
fn set_theme_override(text: &str, v: i64) -> Option<String> {
    let trailing_nl = text.is_empty() || text.ends_with('\n');
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let (start, end) = theme_vars_bounds(&lines)?;
    let entry = format!("{THEME_VAR_PREFIX} {v};");
    let existing: Vec<usize> = (start + 1..end)
        .filter(|&i| lines[i].trim_start().starts_with(THEME_VAR_PREFIX))
        .collect();
    if let Some(&first) = existing.first() {
        let indent: String = lines[first]
            .chars()
            .take_while(|c| c.is_whitespace())
            .collect();
        lines[first] = format!("{indent}{entry}");
        for &i in existing.iter().skip(1).rev() {
            lines.remove(i);
        }
    } else {
        let indent = lines[start + 1..end]
            .iter()
            .rev()
            .find(|l| !l.trim().is_empty())
            .map(|l| {
                l.chars()
                    .take_while(|c| c.is_whitespace())
                    .collect::<String>()
            })
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "    ".to_string());
        lines.insert(end, format!("{indent}{entry}"));
    }
    let mut out = lines.join("\n");
    if trailing_nl {
        out.push('\n');
    }
    Some(out)
}

fn read_theme_override(path: &Path) -> Option<i64> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| theme_override_in(&t))
}

/// Effective live value: theme `--font_base_value` override, else user.ini
/// `[Appearance] FontScale`, else default 10.
fn effective_scale(ini: &Path) -> i64 {
    let cfg = ini.parent().unwrap_or_else(|| Path::new("."));
    let ini_text = std::fs::read_to_string(ini).unwrap_or_default();
    let theme = active_theme_path(cfg, &ini_text);
    if let Some(v) = read_theme_override(&theme) {
        return v;
    }
    scale_in(&ini_text).unwrap_or(DEFAULT_SCALE)
}

/// Write the override in place (same inode, so OBS's QFileSystemWatcher keeps
/// watching the path). `Ok(false)` = already that value, nothing written.
fn apply_theme_scale(path: &Path, v: i64) -> Result<bool, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if theme_override_in(&text) == Some(v) {
        return Ok(false);
    }
    let out = set_theme_override(&text, v)
        .ok_or_else(|| format!("{} has no @OBSThemeVars block", path.display()))?;
    std::fs::write(path, out).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(true)
}

/* ---------------- mode selection / argument parsing ---------------- */

#[derive(Debug, Clone, PartialEq, Eq)]
enum ZoomMode {
    Live,
    Restart { hint: Option<String> },
}

fn auto_reload_enabled(ini_text: &str) -> bool {
    obs_rust_cli::ini_get(ini_text, "Appearance", "AutoReload")
        .map(|v| v.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn choose_mode(force_restart: bool, ini_text: &str, theme_path: &Path) -> ZoomMode {
    if force_restart {
        return ZoomMode::Restart { hint: None };
    }
    if !auto_reload_enabled(ini_text) {
        return ZoomMode::Restart {
            hint: Some(AUTORELOAD_HINT.to_string()),
        };
    }
    if !theme_path.is_file() {
        return ZoomMode::Restart {
            hint: Some(format!(
                "obs-zoom: active theme {} missing; using FontScale + OBS restart",
                theme_path.display()
            )),
        };
    }
    ZoomMode::Live
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ZoomArgs {
    action: String,
    restart: bool,
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<ZoomArgs, String> {
    let mut restart = false;
    let mut action: Option<String> = None;
    for a in args {
        if a == "--restart" {
            restart = true;
            continue;
        }
        if action.is_some() {
            return Err(format!("unexpected argument {a:?}"));
        }
        action = Some(a);
    }
    Ok(ZoomArgs {
        action: action.unwrap_or_else(|| "+".into()),
        restart,
    })
}

fn target_scale(arg: &str, cur: i64) -> Result<i64, String> {
    match arg {
        "+" | "up" | "bigger" => Ok((cur + 1).min(16)),
        "-" | "down" | "smaller" => Ok((cur - 1).max(8)),
        "0" | "reset" => Ok(DEFAULT_SCALE),
        n => n
            .parse::<i64>()
            .map(|v| v.clamp(6, 20))
            .map_err(|_| format!("invalid zoom arg {arg:?} (expected +|-|0|N)")),
    }
}

/* ---------------- legacy FontScale + restart path ---------------- */

fn legacy_zoom(arg: &str, ini: &Path) -> i32 {
    let ini_s = ini.to_string_lossy().to_string();
    let cur = read_scale(&ini_s);
    let new = match target_scale(arg, cur) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("obs-zoom: {e}");
            eprintln!("{USAGE}");
            return 2;
        }
    };
    if let Err(e) = zoom_guard_from_status(recording_active_best_effort()) {
        eprintln!("obs-zoom: {e}");
        return 1;
    }
    if new == cur {
        println!("FontScale already {cur}");
        return 0;
    }
    if obs_running() {
        let _ = request_obs_close();
        if !wait_obs_gone(Duration::from_secs(20)) {
            eprintln!("obs-zoom: OBS did not exit within 20s; user.ini left untouched");
            return 1;
        }
    }
    write_scale(&ini_s, new);
    if let Err(e) = launch_obs() {
        eprintln!("obs-zoom: relaunch failed: {e}");
        return 1;
    }
    let msg = format!("OBS font scale {cur} -> {new} ({}%)", new * 10);
    let _ = Command::new("notify-send")
        .args(["-a", "OBS Studio Rust", &msg])
        .status();
    println!("{msg}");
    0
}

fn main() {
    hypr_env();
    let parsed = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("obs-zoom: {e}");
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    let arg = parsed.action.as_str();
    let ini = ini_path();
    match arg {
        "--get" | "-g" => {
            println!("FontScale={}", effective_scale(&ini));
            return;
        }
        "-h" | "--help" => {
            println!("{USAGE}");
            return;
        }
        _ => {}
    }
    let cfg = ini.parent().unwrap_or_else(|| Path::new("."));
    let ini_text = std::fs::read_to_string(&ini).unwrap_or_default();
    let theme = active_theme_path(cfg, &ini_text);
    match choose_mode(parsed.restart, &ini_text, &theme) {
        ZoomMode::Live => {
            let cur = effective_scale(&ini);
            let new = match target_scale(arg, cur) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("obs-zoom: {e}");
                    eprintln!("{USAGE}");
                    std::process::exit(2);
                }
            };
            if new == cur {
                println!("FontScale already {cur}");
                return;
            }
            match apply_theme_scale(&theme, new) {
                Ok(true) => {
                    let msg = format!("OBS font scale {cur} -> {new} ({}%)", new * 10);
                    let _ = Command::new("notify-send")
                        .args(["-a", "OBS Studio Rust", &msg])
                        .status();
                    println!("{msg}");
                }
                Ok(false) => println!("FontScale already {cur}"),
                Err(e) => {
                    eprintln!("obs-zoom: {e}");
                    std::process::exit(1);
                }
            }
        }
        ZoomMode::Restart { hint } => {
            if let Some(h) = hint {
                eprintln!("{h}");
            }
            std::process::exit(legacy_zoom(arg, &ini));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmp_dir(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("obs-zoom-test-{}-{tag}-{n}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn tmp_ini(tag: &str) -> String {
        tmp_dir(tag).join("user.ini").to_string_lossy().to_string()
    }

    fn cleanup(ini: &str) {
        if let Some(dir) = Path::new(ini).parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn sample_theme() -> String {
        let mut s = String::new();
        s.push_str("@OBSThemeMeta {\n    id: 'com.obsproject.Yami.CyanHUD';\n}\n\n");
        s.push_str("@OBSThemeVars {\n");
        s.push_str("    /* palette */\n");
        s.push_str("    --grey1: #5f808d;\n");
        s.push_str("    --teal2: #38e8f2;\n");
        s.push_str("}\n\n");
        s.push_str("QMainWindow, QDialog, QWidget {\n    color: var(--text);\n}\n");
        s
    }

    /* ---- existing FontScale/set_scale tests (kept meaningful) ---- */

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

    /* ---- live theme override tests ---- */

    #[test]
    fn theme_override_reads_inside_obs_theme_vars_only() {
        let text = sample_theme().replace(
            "}\n\nQMainWindow",
            "    --font_base_value: 13;\n}\n\nQMainWindow",
        );
        assert_eq!(theme_override_in(&text), Some(13));
        // A --font_base_value outside @OBSThemeVars is ignored.
        let outside = format!("{}\nQWidget {{ --font_base_value: 18; }}\n", sample_theme());
        assert_eq!(theme_override_in(&outside), None);
        // Missing block / bad value → None.
        assert_eq!(theme_override_in("QWidget { color: red; }\n"), None);
        assert_eq!(
            theme_override_in("@OBSThemeVars {\n    --font_base_value: nope;\n}\n"),
            None
        );
    }

    #[test]
    fn theme_override_set_replaces_in_place_and_keeps_rest() {
        let base = sample_theme();
        let with = base.replace(
            "    --teal2: #38e8f2;\n",
            "    --teal2: #38e8f2;\n    --font_base_value: 13;\n",
        );
        let out = set_theme_override(&with, 14).unwrap();
        assert!(out.contains("    --font_base_value: 14;\n"), "{out}");
        assert!(!out.contains("13;"), "{out}");
        assert!(out.contains("    --grey1: #5f808d;\n"), "{out}");
        assert!(out.contains("    --teal2: #38e8f2;\n"), "{out}");
        assert!(out.contains("@OBSThemeMeta {\n"), "{out}");
        assert!(
            out.contains("QMainWindow, QDialog, QWidget {\n    color: var(--text);\n}\n"),
            "{out}"
        );
        assert!(out.ends_with('\n'));
        assert_eq!(theme_override_in(&out), Some(14));
        // Setting the same value is a byte-identical no-op.
        assert_eq!(set_theme_override(&out, 14).unwrap(), out);
        // Duplicate overrides are collapsed to one.
        let dup = with.replace(
            "    --font_base_value: 13;\n",
            "    --font_base_value: 13;\n    --font_base_value: 9;\n",
        );
        let dedup = set_theme_override(&dup, 15).unwrap();
        assert_eq!(dedup.matches("--font_base_value:").count(), 1);
        assert_eq!(theme_override_in(&dedup), Some(15));
    }

    #[test]
    fn theme_override_inserts_before_obs_theme_vars_closing_brace() {
        let base = sample_theme();
        let out = set_theme_override(&base, 12).unwrap();
        assert!(
            out.contains("    --teal2: #38e8f2;\n    --font_base_value: 12;\n}\n\nQMainWindow"),
            "{out}"
        );
        assert_eq!(theme_override_in(&out), Some(12));
        assert!(out.contains("@OBSThemeMeta {\n"), "{out}");
        assert!(
            out.ends_with("QMainWindow, QDialog, QWidget {\n    color: var(--text);\n}\n"),
            "{out}"
        );
        // Upserting twice never duplicates the variable.
        let again = set_theme_override(&out, 12).unwrap();
        assert_eq!(again.matches("--font_base_value:").count(), 1);
        assert_eq!(again, out);
        // No @OBSThemeVars block → None (caller reports it).
        assert_eq!(set_theme_override("QWidget { color: red; }\n", 12), None);
    }

    #[test]
    fn active_theme_path_follows_user_ini_theme_setting() {
        let cfg = tmp_dir("theme-path");
        let ini = "[General]\nTheme=com.obsproject.Yami.CyanHUD\n";
        assert_eq!(active_theme_path(&cfg, ini), cfg.join("themes/CyanHUD.ovt"));
        let ini = "[Appearance]\nTheme=com.obsproject.Yami.Other\n";
        assert_eq!(active_theme_path(&cfg, ini), cfg.join("themes/Other.ovt"));
        // No Theme key → default CyanHUD.ovt; other sections ignored.
        assert_eq!(
            active_theme_path(&cfg, "[Appearance]\nFontScale=11\n"),
            cfg.join("themes/CyanHUD.ovt")
        );
        assert_eq!(
            theme_filename_from_id("com.obsproject.Yami.CyanHUD").as_deref(),
            Some("CyanHUD.ovt")
        );
        assert_eq!(
            theme_filename_from_id("CyanHUD").as_deref(),
            Some("CyanHUD.ovt")
        );
        assert_eq!(theme_filename_from_id("../../etc/passwd"), None);
        assert_eq!(theme_filename_from_id("   "), None);
        // Traversal yields the safe default rather than escaping themes/.
        assert_eq!(
            active_theme_path(&cfg, "[Appearance]\nTheme=../../etc/passwd\n"),
            cfg.join("themes/CyanHUD.ovt")
        );
        let _ = std::fs::remove_dir_all(&cfg);
    }

    #[test]
    fn effective_scale_prefers_theme_override_then_fontscale() {
        let dir = tmp_dir("effective");
        let ini = dir.join("user.ini");
        let theme = dir.join("themes/CyanHUD.ovt");
        std::fs::create_dir_all(theme.parent().unwrap()).unwrap();
        std::fs::write(
            &ini,
            "[Appearance]\nFontScale=11\nTheme=com.obsproject.Yami.CyanHUD\n",
        )
        .unwrap();
        // Theme override wins over the FontScale slider.
        std::fs::write(&theme, "@OBSThemeVars {\n    --font_base_value: 13;\n}\n").unwrap();
        assert_eq!(effective_scale(&ini), 13);
        // Theme without override → FontScale.
        std::fs::write(&theme, "@OBSThemeVars {\n    --grey1: #5f808d;\n}\n").unwrap();
        assert_eq!(effective_scale(&ini), 11);
        // Theme file missing → FontScale.
        std::fs::remove_file(&theme).unwrap();
        assert_eq!(effective_scale(&ini), 11);
        // user.ini missing too → default 10.
        assert_eq!(effective_scale(&dir.join("nope.ini")), 10);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_theme_scale_writes_same_value_is_noop() {
        let dir = tmp_dir("apply");
        let theme = dir.join("CyanHUD.ovt");
        std::fs::write(&theme, sample_theme()).unwrap();
        assert!(apply_theme_scale(&theme, 14).unwrap());
        let out = std::fs::read_to_string(&theme).unwrap();
        assert_eq!(theme_override_in(&out), Some(14));
        assert!(out.contains("    --font_base_value: 14;\n"), "{out}");
        // Same value: no write at all.
        let before = std::fs::metadata(&theme).unwrap().modified().unwrap();
        assert!(!apply_theme_scale(&theme, 14).unwrap());
        let after = std::fs::metadata(&theme).unwrap().modified().unwrap();
        assert_eq!(before, after);
        assert!(apply_theme_scale(&theme, 13).unwrap());
        assert_eq!(read_theme_override(&theme), Some(13));
        // Missing file / no block are errors, never panics.
        assert!(apply_theme_scale(&dir.join("missing.ovt"), 12).is_err());
        let bad = dir.join("bad.ovt");
        std::fs::write(&bad, "QWidget { color: red; }\n").unwrap();
        assert!(apply_theme_scale(&bad, 12).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choose_mode_live_or_restart_fallback() {
        let dir = tmp_dir("mode");
        let theme = dir.join("CyanHUD.ovt");
        let ini_live = "[Appearance]\nAutoReload=true\n";
        // Theme missing despite AutoReload → restart fallback with a hint.
        let mode = choose_mode(false, ini_live, &theme);
        assert!(
            matches!(mode, ZoomMode::Restart { hint: Some(_) }),
            "{mode:?}"
        );
        std::fs::write(&theme, sample_theme()).unwrap();
        assert_eq!(choose_mode(false, ini_live, &theme), ZoomMode::Live);
        assert_eq!(
            choose_mode(false, "[Appearance]\nAutoReload=TRUE\n", &theme),
            ZoomMode::Live
        );
        // AutoReload missing/false/wrong section → restart with setup hint.
        for ini in [
            "[Appearance]\nFontScale=10\n",
            "[Appearance]\nAutoReload=false\n",
            "[Other]\nAutoReload=true\n",
        ] {
            match choose_mode(false, ini, &theme) {
                ZoomMode::Restart { hint: Some(h) } => {
                    assert!(h.contains("obs-rust setup"), "{h}");
                }
                other => panic!("expected restart fallback for {ini:?}, got {other:?}"),
            }
        }
        // Explicit --restart forces the legacy path, no hint.
        assert_eq!(
            choose_mode(true, ini_live, &theme),
            ZoomMode::Restart { hint: None }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn target_scale_keeps_old_clamps() {
        assert_eq!(target_scale("+", 10).unwrap(), 11);
        assert_eq!(target_scale("+", 16).unwrap(), 16);
        assert_eq!(target_scale("up", 15).unwrap(), 16);
        assert_eq!(target_scale("-", 10).unwrap(), 9);
        assert_eq!(target_scale("-", 8).unwrap(), 8);
        assert_eq!(target_scale("down", 8).unwrap(), 8);
        assert_eq!(target_scale("0", 14).unwrap(), 10);
        assert_eq!(target_scale("reset", 14).unwrap(), 10);
        assert_eq!(target_scale("6", 10).unwrap(), 6);
        assert_eq!(target_scale("5", 10).unwrap(), 6);
        assert_eq!(target_scale("99", 10).unwrap(), 20);
        assert_eq!(target_scale("20", 10).unwrap(), 20);
        assert_eq!(target_scale("13", 10).unwrap(), 13);
        assert!(target_scale("bogus", 10).is_err());
    }

    #[test]
    fn parse_args_supports_restart_flag_and_defaults() {
        let p = |v: &[&str]| parse_args(v.iter().map(|s| s.to_string())).unwrap();
        assert_eq!(
            p(&[]),
            ZoomArgs {
                action: "+".into(),
                restart: false
            }
        );
        assert_eq!(
            p(&["--restart"]),
            ZoomArgs {
                action: "+".into(),
                restart: true
            }
        );
        assert_eq!(
            p(&["--restart", "+"]),
            ZoomArgs {
                action: "+".into(),
                restart: true
            }
        );
        assert_eq!(
            p(&["14", "--restart"]),
            ZoomArgs {
                action: "14".into(),
                restart: true
            }
        );
        assert_eq!(
            p(&["--get"]),
            ZoomArgs {
                action: "--get".into(),
                restart: false
            }
        );
        assert!(parse_args(["+".to_string(), "0".to_string()]).is_err());
    }

    #[test]
    fn repo_cyanhud_theme_keeps_override_line() {
        const REPO_THEME: &str = include_str!("../../../themes/CyanHUD.ovt");
        assert_eq!(theme_override_in(REPO_THEME), Some(13));
        assert_eq!(REPO_THEME.matches("--font_base_value:").count(), 1);
        let out = set_theme_override(REPO_THEME, 15).unwrap();
        assert!(out.contains("--font_base_value: 15;"), "{out}");
        assert_eq!(out.matches("--font_base_value:").count(), 1);
        assert!(out.contains("@OBSThemeMeta {"), "meta stripped");
        assert!(
            out.contains("QMainWindow, QDialog, QWidget {"),
            "appended QSS stripped"
        );
    }
}
