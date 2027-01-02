//! obs-rust — launch the newest OBS-Studio-Rust AppImage inside the capped
//! `obs.slice` (CPUQuota 150 %, CPUWeight 50) of the user manager, forwarding
//! the live Wayland/X session env, logging to `<state_dir>/obs-rust.log`.
//!
//! `obs-rust setup [--dry-run]` installs the config template, `obs.slice`, the
//! portal PipeWire drop-in and the HUD desktop entry into the XDG dirs, and
//! ensures `[Appearance] AutoReload=true` in OBS `user.ini` (so theme edits
//! such as `obs-zoom` apply live), without any shell script (config.toml is
//! only created when absent).
//!
//! Pure-Rust replacement for the old `bin/obs-rust` Bash launcher.
use obs_rust_cli::{
    config_get, env_nonempty, expand_tilde, home, hypr_env, sibling_bin, state_dir, unique_unit,
};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const APP_DIR: &str = "Applications";
const APP_PREFIX: &str = "OBS-Studio-Rust-";
const APP_SUFFIX: &str = ".AppImage";
const SLICE: &str = "obs.slice";

const CONFIG_TEMPLATE: &str = include_str!("../../../config.example.toml");
const OBS_SLICE_UNIT: &str = include_str!("../../../systemd/obs.slice");
const PORTAL_DROPIN: &str =
    include_str!("../../../systemd/xdg-desktop-portal-hyprland.partof-pipewire.conf");
const HUD_DESKTOP: &str = include_str!("../../../desktop/obs-studio-hud.desktop");

const USAGE: &str = "usage: obs-rust [--print] [args for OBS]\n\
       obs-rust setup [--dry-run]\n\
       obs-rust apply-profile [--dry-run] [--preset vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440]\n\
                              [--replay-buffer <sec>]\n\
  launches the newest ~/Applications/OBS-Studio-Rust-*.AppImage in obs.slice\n\
  overrides: OBS_APPIMAGE env, else `appimage = \"...\"` in ~/.config/obs-rust-omarchy/config.toml\n\
  --print  resolve and print the launch plan (JSON) without starting OBS\n\
  setup    install config template, obs.slice, portal drop-in and HUD desktop entry\n\
           into the XDG dirs, and ensure user.ini [Appearance] AutoReload=true\n\
           (config.toml is only created when absent)\n\
  setup --dry-run  print the JSON install plan without writing anything\n\
  apply-profile    write an encoder preset into the active OBS profile (backups first,\n\
                   refuses while OBS is running); --dry-run only reports the plan;\n\
                   --preset defaults to x264-1080 (vaapi-hevc = no-game iGPU path;\n\
                   x264-1440 = desktop/demo 1440p capture on a quiet machine);\n\
                   --replay-buffer <sec> sets RecRBTime (default 60 for x264-1080)";

const APPLY_PROFILE_USAGE: &str =
    "usage: obs-rust apply-profile [--dry-run] [--preset vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440]\n\
                              [--replay-buffer <sec>]\n\
  Applies an encoder preset to the active OBS profile (user.ini ProfileDir,\n\
  else creates HUD_Game): basic.ini (Advanced output, MKV, $HOME/Videos/OBS-Rust) and\n\
  recordEncoder.json. --preset defaults to x264-1080 (CPU x264 CRF 18 veryfast high,\n\
  1080p output: OutputCX/CY 1920x1080, BaseCX/CY untouched, ColorFormat=NV12 — safe\n\
  gameplay default when the iGPU is saturated); vaapi-hevc is the no-game iGPU path\n\
  (VAAPI HEVC Main10 CQP 20 (constant quality), integer \"profile\": 2, keyint 2,\n\
  0 B-frames, ColorFormat=P010, 1440p60); x264-1440 is the desktop/demo preset for a\n\
  quiet machine (same obs_x264 CRF 18 veryfast high NV12, OutputCX/CY 2560x1440 = the\n\
  base canvas, no rescale, no replay buffer); vaapi-h264: CBR 30000; nvenc: CQP 18.\n\
  x264-1080 also enables the replay buffer (RecRB=true, RecRBTime=60, RecRBSize=1024,\n\
  RecRBPrefix=Replay in both [AdvOut] and [SimpleOutput]); --replay-buffer <sec> overrides\n\
  RecRBTime. Existing files are backed up to *.bak-<unix_ts> before an atomic write. Refuses to\n\
  write while OBS is running; --dry-run reports obs_running without failing and prints\n\
  the plan as compact JSON.";

fn apps_dir() -> PathBuf {
    PathBuf::from(home()).join(APP_DIR)
}

/// Newest `OBS-Studio-Rust-*.AppImage` in `dir`. Release names are date-stamped
/// (`OBS-Studio-Rust-<version>-<date>.AppImage`) so the name is the primary key
/// and mtime only breaks ties (a `cp -p` of a newer release keeps an old mtime).
fn find_appimage(dir: &Path) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir).ok()?;
    let mut best: Option<((String, SystemTime), PathBuf)> = None;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with(APP_PREFIX) || !name.ends_with(APP_SUFFIX) {
            continue;
        }
        let path = e.path();
        if !path.is_file() {
            continue;
        }
        let mtime = e
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let key = (name, mtime);
        if best.as_ref().map(|(k, _)| key > *k).unwrap_or(true) {
            best = Some((key, path));
        }
    }
    best.map(|(_, p)| p)
}

/// `OBS_APPIMAGE` env > config.toml `appimage` > newest AppImage in
/// ~/Applications; candidate paths are `expand_tilde`-expanded first so
/// `appimage = "~/..."` works.
fn resolve_appimage_with(
    env_candidate: Option<&str>,
    cfg_candidate: Option<&str>,
    apps_dir: &Path,
    expand: impl Fn(&str) -> PathBuf,
) -> Result<PathBuf, String> {
    for (label, cand) in [
        ("OBS_APPIMAGE", env_candidate),
        ("config appimage", cfg_candidate),
    ] {
        if let Some(p) = cand.map(str::trim).filter(|s| !s.is_empty()) {
            let pb = expand(p);
            if !pb.exists() {
                return Err(format!("{label} does not exist: {}", pb.display()));
            }
            return Ok(pb);
        }
    }
    find_appimage(apps_dir)
        .ok_or_else(|| format!("no {APP_PREFIX}*{APP_SUFFIX} in {}", apps_dir.display()))
}

fn resolve_appimage() -> Result<PathBuf, String> {
    resolve_appimage_with(
        env_nonempty("OBS_APPIMAGE").as_deref(),
        config_get("appimage").as_deref(),
        &apps_dir(),
        expand_tilde,
    )
}

const LAUNCH_ENV_KEYS: [&str; 4] = [
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "DISPLAY",
    "HYPRLAND_INSTANCE_SIGNATURE",
];

fn resolved_env_from(mut get: impl FnMut(&str) -> Option<String>) -> Vec<(String, String)> {
    LAUNCH_ENV_KEYS
        .iter()
        .filter_map(|k| get(k).map(|v| ((*k).to_string(), v)))
        .collect()
}

/// Session env passed to the AppImage: current values, with `hypr_env()` filling
/// in anything missing (`/run/user/<uid>` from the real uid, never hardcoded).
fn resolved_env() -> Vec<(String, String)> {
    hypr_env();
    resolved_env_from(env_nonempty)
}

fn stamp() -> String {
    Command::new("date")
        .arg("+%Y-%m-%d %H:%M:%S")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs().to_string())
                .unwrap_or_default()
        })
}

/* ---------------- setup (pure-Rust XDG installer) ---------------- */

/// Target paths for `obs-rust setup` (XDG config + data homes).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SetupPaths {
    config_file: PathBuf,
    slice_unit: PathBuf,
    portal_dropin: PathBuf,
    desktop_entry: PathBuf,
    obs_user_ini: PathBuf,
}

fn setup_paths_from(
    xdg_config_home: Option<&str>,
    xdg_data_home: Option<&str>,
    home: &str,
) -> SetupPaths {
    let cfg = match xdg_config_home.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(home).join(".config"),
    };
    let data = match xdg_data_home.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(home).join(".local/share"),
    };
    let units = cfg.join("systemd/user");
    SetupPaths {
        config_file: cfg.join("obs-rust-omarchy/config.toml"),
        slice_unit: units.join("obs.slice"),
        portal_dropin: units.join("xdg-desktop-portal-hyprland.service.d/10-pipewire-partof.conf"),
        desktop_entry: data.join("applications/obs-studio-hud.desktop"),
        obs_user_ini: cfg.join("obs-studio-rust/user.ini"),
    }
}

fn setup_paths() -> SetupPaths {
    setup_paths_from(
        env_nonempty("XDG_CONFIG_HOME").as_deref(),
        env_nonempty("XDG_DATA_HOME").as_deref(),
        &home(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileAction {
    Create,
    Update,
    Unchanged,
    KeepExisting,
}

impl FileAction {
    fn as_str(self) -> &'static str {
        match self {
            FileAction::Create => "create",
            FileAction::Update => "update",
            FileAction::Unchanged => "unchanged",
            FileAction::KeepExisting => "keep",
        }
    }

    fn writes(self) -> bool {
        matches!(self, FileAction::Create | FileAction::Update)
    }
}

/// `(label, path, content, create_only)` for every file setup manages.
fn managed_files(paths: &SetupPaths) -> Vec<(&'static str, PathBuf, &'static str, bool)> {
    vec![
        ("config", paths.config_file.clone(), CONFIG_TEMPLATE, true),
        ("obs_slice", paths.slice_unit.clone(), OBS_SLICE_UNIT, false),
        (
            "portal_dropin",
            paths.portal_dropin.clone(),
            PORTAL_DROPIN,
            false,
        ),
        (
            "desktop_entry",
            paths.desktop_entry.clone(),
            HUD_DESKTOP,
            false,
        ),
    ]
}

/// What setup would do with one managed file: `create` when absent, `unchanged`
/// when byte-identical, `keep` for an existing create-only file (config.toml),
/// otherwise `update`.
fn decide_file(path: &Path, content: &str, create_only: bool) -> FileAction {
    match std::fs::read_to_string(path) {
        Ok(existing) if existing == content => FileAction::Unchanged,
        Ok(_) if create_only => FileAction::KeepExisting,
        Ok(_) => FileAction::Update,
        Err(_) if path.exists() => {
            if create_only {
                FileAction::KeepExisting
            } else {
                FileAction::Update
            }
        }
        Err(_) => FileAction::Create,
    }
}

/// A drop-in is active when the installed file exists and binds `PartOf`.
fn portal_dropin_active(paths: &SetupPaths) -> bool {
    std::fs::read_to_string(&paths.portal_dropin)
        .map(|s| s.contains("PartOf=pipewire.service"))
        .unwrap_or(false)
}

/// `user.ini` text with `[Appearance] AutoReload=true` ensured; `None` when it
/// is already true (so setup is a no-op and never duplicates the key).
fn ensure_autoreload_text(text: &str) -> Option<String> {
    let already = obs_rust_cli::ini_get(text, "Appearance", "AutoReload")
        .map(|v| v.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    if already {
        return None;
    }
    let out = obs_rust_cli::ini_set(text, "Appearance", "AutoReload", "true");
    if out == text {
        None
    } else {
        Some(out)
    }
}

fn user_ini_action(path: &Path) -> FileAction {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            if ensure_autoreload_text(&text).is_some() {
                FileAction::Update
            } else {
                FileAction::Unchanged
            }
        }
        Err(_) if path.exists() => FileAction::Update,
        Err(_) => FileAction::Create,
    }
}

fn setup_flags() -> (bool, bool) {
    (
        sibling_bin("obs-studio-hud").is_file(),
        sibling_bin("obs-ws").is_file(),
    )
}

/// Compact JSON plan for `--dry-run`: what would be written, nothing is touched.
fn setup_plan_json(paths: &SetupPaths) -> serde_json::Value {
    let mut to_install = Vec::new();
    let mut to_skip = Vec::new();
    let mut files = Vec::new();
    for (label, path, content, create_only) in managed_files(paths) {
        let action = decide_file(&path, content, create_only);
        if action.writes() {
            to_install.push(path.display().to_string());
        } else {
            to_skip.push(path.display().to_string());
        }
        files.push(serde_json::json!({
            "label": label,
            "path": path.display().to_string(),
            "action": action.as_str(),
        }));
    }
    let user_ini = &paths.obs_user_ini;
    let action = user_ini_action(user_ini);
    if action.writes() {
        to_install.push(user_ini.display().to_string());
    } else {
        to_skip.push(user_ini.display().to_string());
    }
    files.push(serde_json::json!({
        "label": "user_ini",
        "path": user_ini.display().to_string(),
        "action": action.as_str(),
    }));
    let (hud, mcp) = setup_flags();
    serde_json::json!({
        "dry_run": true,
        "installed": to_install,
        "skipped": to_skip,
        "files": files,
        "daemon_reload": "skipped",
        "portal_dropin_active": portal_dropin_active(paths),
        "hud_binary_present": hud,
        "mcp_ready": mcp,
    })
}

fn daemon_reload() -> Result<(), String> {
    let out = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .output()
        .map_err(|e| format!("systemctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            "systemctl --user daemon-reload failed".into()
        } else {
            err
        })
    }
}

/// Write every managed file that needs it, then (unless `reload` is false, as
/// in unit tests) run `systemctl --user daemon-reload` best-effort.
fn apply_setup(paths: &SetupPaths, reload: bool) -> Result<(Vec<String>, Vec<String>), String> {
    let mut installed = Vec::new();
    let mut skipped = Vec::new();
    for (_label, path, content, create_only) in managed_files(paths) {
        if !decide_file(&path, content, create_only).writes() {
            skipped.push(path.display().to_string());
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        std::fs::write(&path, content).map_err(|e| format!("write {}: {e}", path.display()))?;
        installed.push(path.display().to_string());
    }
    // Patch OBS user.ini in place (never overwrite the rest): ensure
    // `[Appearance] AutoReload=true` so theme edits (obs-zoom) apply live.
    let user_ini = &paths.obs_user_ini;
    let existing = std::fs::read_to_string(user_ini).unwrap_or_default();
    match ensure_autoreload_text(&existing) {
        Some(out) => {
            if let Some(parent) = user_ini.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
            }
            std::fs::write(user_ini, out)
                .map_err(|e| format!("write {}: {e}", user_ini.display()))?;
            installed.push(user_ini.display().to_string());
        }
        None => skipped.push(user_ini.display().to_string()),
    }
    if reload {
        if let Err(e) = daemon_reload() {
            eprintln!("obs-rust setup: systemctl --user daemon-reload: {e}");
        }
    }
    Ok((installed, skipped))
}

fn setup_summary_json(
    paths: &SetupPaths,
    installed: Vec<String>,
    skipped: Vec<String>,
) -> serde_json::Value {
    let (hud, mcp) = setup_flags();
    serde_json::json!({
        "installed": installed,
        "skipped": skipped,
        "portal_dropin_active": portal_dropin_active(paths),
        "hud_binary_present": hud,
        "mcp_ready": mcp,
    })
}

fn print_compact(v: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string(v).unwrap_or_else(|_| v.to_string())
    );
}

fn run_setup(dry_run: bool) -> i32 {
    let paths = setup_paths();
    if dry_run {
        print_compact(&setup_plan_json(&paths));
        return 0;
    }
    match apply_setup(&paths, true) {
        Ok((installed, skipped)) => {
            print_compact(&setup_summary_json(&paths, installed, skipped));
            0
        }
        Err(e) => {
            eprintln!("obs-rust setup: {e}");
            1
        }
    }
}

/* ---------------- apply-profile (encoder presets) ---------------- */

/// Parse `apply-profile` flags into `(preset, dry_run, replay_buffer)`;
/// `Err` is a usage error.
fn parse_replay_buffer_secs(raw: &str) -> Result<u64, String> {
    match raw.trim().parse::<u64>() {
        Ok(v) if v > 0 => Ok(v),
        _ => Err(format!(
            "--replay-buffer requires a positive number of seconds (got {raw:?})"
        )),
    }
}

fn parse_apply_profile_args(args: &[String]) -> Result<(String, bool, Option<u64>), String> {
    let mut dry_run = false;
    let mut preset = String::new();
    let mut replay_buffer: Option<u64> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--dry-run" | "-n" => dry_run = true,
            "--preset" => {
                i += 1;
                match args.get(i) {
                    Some(v) => preset = v.clone(),
                    None => {
                        return Err(
                            "--preset requires a value (vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440)"
                                .into(),
                        )
                    }
                }
            }
            "--replay-buffer" => {
                i += 1;
                match args.get(i) {
                    Some(v) => replay_buffer = Some(parse_replay_buffer_secs(v)?),
                    None => return Err(
                        "--replay-buffer requires a value in seconds (default 60 for x264-1080)"
                            .into(),
                    ),
                }
            }
            other if other.starts_with("--preset=") => {
                preset = other["--preset=".len()..].to_string();
            }
            other if other.starts_with("--replay-buffer=") => {
                replay_buffer = Some(parse_replay_buffer_secs(
                    &other["--replay-buffer=".len()..],
                )?);
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
        i += 1;
    }
    Ok((preset, dry_run, replay_buffer))
}

fn run_apply_profile(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{APPLY_PROFILE_USAGE}");
        return 0;
    }
    let (preset, dry_run, replay_buffer) = match parse_apply_profile_args(args) {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!("obs-rust apply-profile: {e}");
            return 2;
        }
    };
    match obs_rust_cli::apply_profile_with_replay(&preset, dry_run, replay_buffer) {
        Ok(v) => {
            print_compact(&v);
            0
        }
        Err(e) => {
            let shown = match preset.trim() {
                "" => obs_rust_cli::DEFAULT_PROFILE_PRESET,
                p => p,
            };
            print_compact(&serde_json::json!({
                "ok": false,
                "dry_run": dry_run,
                "preset": shown,
                "error": e,
            }));
            1
        }
    }
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().map(String::as_str) == Some("setup") {
        let dry_run = raw.iter().skip(1).any(|a| a == "--dry-run" || a == "-n");
        std::process::exit(run_setup(dry_run));
    }
    if raw.first().map(String::as_str) == Some("apply-profile") {
        std::process::exit(run_apply_profile(&raw[1..]));
    }
    if raw.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return;
    }
    let print_only = raw.iter().any(|a| a == "--print" || a == "--dry-run");
    let mut passthrough: Vec<String> = raw
        .into_iter()
        .filter(|a| a != "--print" && a != "--dry-run" && a != "--")
        .collect();
    // Replay autostart: only when the active profile has RecRB=true AND
    // [replay] auto_start is on (config.toml), and the user didn't pass it.
    if obs_rust_cli::should_start_replay_buffer(
        obs_rust_cli::profile_replay_buffer_enabled(),
        obs_rust_cli::config_get("auto_start").as_deref(),
        &passthrough,
    ) {
        passthrough.push("--startreplaybuffer".to_string());
    }

    let app = match resolve_appimage() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("obs-rust: {e}");
            std::process::exit(1);
        }
    };
    let envs = resolved_env();
    let unit = unique_unit("obs-rust-app");
    let dir = state_dir();
    let log = dir.join("obs-rust.log");

    if print_only {
        let env_map: std::collections::BTreeMap<String, String> = envs.iter().cloned().collect();
        let plan = serde_json::json!({
            "appimage": app.display().to_string(),
            "exists": app.exists(),
            "slice": SLICE,
            "unit": unit,
            "log": log.display().to_string(),
            "env": env_map,
            "args": passthrough,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&plan).unwrap_or_else(|_| plan.to_string())
        );
        return;
    }

    if !app.exists() {
        eprintln!("obs-rust: appimage not found: {}", app.display());
        std::process::exit(1);
    }
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("obs-rust: cannot create {}: {e}", dir.display());
        std::process::exit(1);
    }
    let mut log_file = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
    {
        Ok(f) => f,
        Err(e) => {
            eprintln!("obs-rust: cannot open {}: {e}", log.display());
            std::process::exit(1);
        }
    };
    let _ = writeln!(
        log_file,
        "\n=== {} obs-rust launching {} (unit {unit}) ===",
        stamp(),
        app.display()
    );
    let out = log_file
        .try_clone()
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    let err = log_file
        .try_clone()
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());

    let mut cmd = Command::new("systemd-run");
    cmd.args([
        "--user",
        "--scope",
        "--quiet",
        "--collect",
        &format!("--slice={SLICE}"),
        &format!("--unit={unit}"),
    ]);
    for (k, v) in &envs {
        cmd.env(k, v);
    }
    cmd.arg(&app);
    for a in &passthrough {
        cmd.arg(a);
    }
    cmd.stdin(Stdio::null()).stdout(out).stderr(err);
    println!(
        "obs-rust: launching {} (slice {SLICE}, unit {unit}, log {})",
        app.display(),
        log.display()
    );
    match cmd.status() {
        Ok(st) => std::process::exit(st.code().unwrap_or(1)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // No systemd-run available: run the AppImage directly, same env + log.
            let open_log = || {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log)
                    .map(Stdio::from)
                    .unwrap_or_else(|_| Stdio::null())
            };
            let mut direct = Command::new(&app);
            for (k, v) in &envs {
                direct.env(k, v);
            }
            for a in &passthrough {
                direct.arg(a);
            }
            direct
                .stdin(Stdio::null())
                .stdout(open_log())
                .stderr(open_log());
            match direct.status() {
                Ok(st) => std::process::exit(st.code().unwrap_or(1)),
                Err(e) => {
                    eprintln!("obs-rust: launch {}: {e}", app.display());
                    std::process::exit(1);
                }
            }
        }
        Err(e) => {
            eprintln!("obs-rust: systemd-run: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("obs-rust-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn find_appimage_picks_newest_release() {
        let dir = tmp_dir("newest");
        std::fs::write(
            dir.join("OBS-Studio-Rust-1.1.3-beta.20261230.AppImage"),
            b"old",
        )
        .unwrap();
        std::fs::write(
            dir.join("OBS-Studio-Rust-1.1.4-beta.20270101.AppImage"),
            b"new",
        )
        .unwrap();
        std::fs::write(
            dir.join("OBS-Studio-Rust-1.1.4-beta.20270101.AppImage.zsync"),
            b"x",
        )
        .unwrap();
        std::fs::write(dir.join("other.AppImage"), b"x").unwrap();
        std::fs::create_dir(dir.join("OBS-Studio-Rust-9.9.9.AppImage")).unwrap();
        let got = find_appimage(&dir).expect("candidate");
        assert_eq!(
            got.file_name().unwrap().to_string_lossy(),
            "OBS-Studio-Rust-1.1.4-beta.20270101.AppImage"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_appimage_without_candidates() {
        let dir = tmp_dir("empty");
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        assert_eq!(find_appimage(&dir), None);
        assert_eq!(find_appimage(Path::new("/nonexistent/obs-rust-test")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_appimage_expands_tilde_from_config_and_env() {
        let root = tmp_dir("appimage-tilde");
        let home = root.join("home");
        let apps = home.join("Applications");
        std::fs::create_dir_all(&apps).unwrap();
        let app = apps.join("OBS-Studio-Rust-1.2.0.AppImage");
        std::fs::write(&app, b"app").unwrap();
        let home_s = home.display().to_string();
        let expand = |p: &str| obs_rust_cli::expand_tilde_in(p, &home_s);

        // config appimage = "~/Applications/..." works.
        let got = resolve_appimage_with(
            None,
            Some("~/Applications/OBS-Studio-Rust-1.2.0.AppImage"),
            &apps,
            expand,
        )
        .unwrap();
        assert_eq!(got, app);

        // env candidate takes precedence and also expands `~`.
        let env_app = apps.join("OBS-Studio-Rust-9.9.9.AppImage");
        std::fs::write(&env_app, b"app").unwrap();
        let got = resolve_appimage_with(
            Some("~/Applications/OBS-Studio-Rust-9.9.9.AppImage"),
            Some("~/Applications/OBS-Studio-Rust-1.2.0.AppImage"),
            &apps,
            expand,
        )
        .unwrap();
        assert_eq!(got, env_app);

        // Missing expanded candidate produces a resolved-path error.
        let err =
            resolve_appimage_with(None, Some("~/Applications/missing.AppImage"), &apps, expand)
                .unwrap_err();
        assert!(err.contains("config appimage does not exist"), "{err}");
        assert!(err.contains(&home_s), "{err}");

        // No explicit candidate falls back to the newest AppImage in apps dir.
        let got = resolve_appimage_with(None, None, &apps, expand).unwrap();
        assert_eq!(
            got.file_name().unwrap().to_string_lossy(),
            "OBS-Studio-Rust-9.9.9.AppImage"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn launcher_env_forwards_hyprland_signature() {
        let keys = [
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
            "DISPLAY",
            "HYPRLAND_INSTANCE_SIGNATURE",
        ];
        let envs = resolved_env_from(|k| {
            if keys.contains(&k) {
                Some(format!("val-{k}"))
            } else {
                None
            }
        });
        let names: Vec<&str> = envs.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, keys.to_vec());
        assert!(LAUNCH_ENV_KEYS.contains(&"HYPRLAND_INSTANCE_SIGNATURE"));
        assert!(LAUNCH_ENV_KEYS.contains(&"WAYLAND_DISPLAY"));
        assert!(LAUNCH_ENV_KEYS.contains(&"XDG_RUNTIME_DIR"));
        assert!(LAUNCH_ENV_KEYS.contains(&"DISPLAY"));
    }

    fn setup_fixture(tag: &str) -> (PathBuf, SetupPaths) {
        let root = tmp_dir(&format!("setup-{tag}"));
        let cfg = root.join("config");
        let data = root.join("data");
        let paths = setup_paths_from(
            Some(&cfg.display().to_string()),
            Some(&data.display().to_string()),
            "/home/u",
        );
        (root, paths)
    }

    #[test]
    fn setup_paths_follow_xdg_with_defaults() {
        let p = setup_paths_from(None, None, "/home/u");
        assert_eq!(
            p.config_file,
            PathBuf::from("/home/u/.config/obs-rust-omarchy/config.toml")
        );
        assert_eq!(
            p.slice_unit,
            PathBuf::from("/home/u/.config/systemd/user/obs.slice")
        );
        assert_eq!(
            p.portal_dropin,
            PathBuf::from(
                "/home/u/.config/systemd/user/xdg-desktop-portal-hyprland.service.d/10-pipewire-partof.conf"
            )
        );
        assert_eq!(
            p.desktop_entry,
            PathBuf::from("/home/u/.local/share/applications/obs-studio-hud.desktop")
        );
        assert_eq!(
            p.obs_user_ini,
            PathBuf::from("/home/u/.config/obs-studio-rust/user.ini")
        );

        let q = setup_paths_from(Some("/tmp/cfg"), Some("/tmp/data"), "/home/u");
        assert_eq!(
            q.config_file,
            PathBuf::from("/tmp/cfg/obs-rust-omarchy/config.toml")
        );
        assert_eq!(
            q.slice_unit,
            PathBuf::from("/tmp/cfg/systemd/user/obs.slice")
        );
        assert!(q
            .portal_dropin
            .starts_with("/tmp/cfg/systemd/user/xdg-desktop-portal-hyprland.service.d"));
        assert_eq!(
            q.desktop_entry,
            PathBuf::from("/tmp/data/applications/obs-studio-hud.desktop")
        );
        assert_eq!(
            q.obs_user_ini,
            PathBuf::from("/tmp/cfg/obs-studio-rust/user.ini")
        );

        // Empty / blank XDG values fall back to the home defaults.
        let r = setup_paths_from(Some("  "), Some(""), "/home/u");
        assert_eq!(r, p);

        // Embedded templates are the repo files, not stubs.
        assert!(CONFIG_TEMPLATE.contains("dnd_on_record"));
        assert!(OBS_SLICE_UNIT.contains("CPUQuota=150%"));
        assert!(PORTAL_DROPIN.contains("PartOf=pipewire.service"));
        assert!(HUD_DESKTOP.contains("Exec=obs-studio-hud"));
    }

    #[test]
    fn setup_dry_run_plan_writes_nothing() {
        let (root, paths) = setup_fixture("plan");
        let plan = setup_plan_json(&paths);
        assert_eq!(plan["dry_run"], true);
        assert_eq!(plan["daemon_reload"], "skipped");
        let installed: Vec<&str> = plan["installed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(installed.len(), 5);
        assert_eq!(plan["skipped"].as_array().unwrap().len(), 0);
        let files = plan["files"].as_array().unwrap();
        assert_eq!(files.len(), 5);
        let action_of = |label: &str| {
            files.iter().find(|f| f["label"] == label).unwrap()["action"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(action_of("config"), "create");
        assert_eq!(action_of("obs_slice"), "create");
        assert_eq!(action_of("portal_dropin"), "create");
        assert_eq!(action_of("desktop_entry"), "create");
        assert_eq!(action_of("user_ini"), "create");
        assert_eq!(plan["portal_dropin_active"], false);
        assert!(plan["hud_binary_present"].is_boolean());
        assert!(plan["mcp_ready"].is_boolean());

        // Nothing was written and no parent dir created.
        assert!(!paths.config_file.exists());
        assert!(!paths.slice_unit.exists());
        assert!(!paths.portal_dropin.exists());
        assert!(!paths.desktop_entry.exists());
        assert!(!paths.obs_user_ini.exists());
        assert!(!root.join("config").exists());
        assert!(!root.join("data").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn setup_install_is_idempotent() {
        let (root, paths) = setup_fixture("apply");
        let (installed, skipped) = apply_setup(&paths, false).unwrap();
        assert_eq!(installed.len(), 5);
        assert!(skipped.is_empty());
        assert_eq!(
            std::fs::read_to_string(&paths.config_file).unwrap(),
            CONFIG_TEMPLATE
        );
        assert_eq!(
            std::fs::read_to_string(&paths.slice_unit).unwrap(),
            OBS_SLICE_UNIT
        );
        assert_eq!(
            std::fs::read_to_string(&paths.portal_dropin).unwrap(),
            PORTAL_DROPIN
        );
        assert_eq!(
            std::fs::read_to_string(&paths.desktop_entry).unwrap(),
            HUD_DESKTOP
        );
        assert_eq!(
            std::fs::read_to_string(&paths.obs_user_ini).unwrap(),
            "[Appearance]\nAutoReload=true\n"
        );
        assert!(portal_dropin_active(&paths));

        let summary = setup_summary_json(&paths, installed, skipped);
        assert_eq!(summary["installed"].as_array().unwrap().len(), 5);
        assert_eq!(summary["skipped"].as_array().unwrap().len(), 0);
        assert_eq!(summary["portal_dropin_active"], true);
        assert!(summary["hud_binary_present"].is_boolean());
        assert!(summary["mcp_ready"].is_boolean());
        let obj = summary.as_object().unwrap();
        for key in [
            "installed",
            "skipped",
            "portal_dropin_active",
            "hud_binary_present",
            "mcp_ready",
        ] {
            assert!(obj.contains_key(key), "summary missing {key}");
        }

        // Second run changes nothing: all five files are unchanged/skipped.
        let (installed2, skipped2) = apply_setup(&paths, false).unwrap();
        assert!(installed2.is_empty());
        assert_eq!(skipped2.len(), 5);
        let plan = setup_plan_json(&paths);
        assert_eq!(plan["installed"].as_array().unwrap().len(), 0);
        assert_eq!(plan["skipped"].as_array().unwrap().len(), 5);
        assert_eq!(plan["portal_dropin_active"], true);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn setup_never_overwrites_existing_config_but_refreshes_units() {
        let (root, paths) = setup_fixture("keep");
        std::fs::create_dir_all(paths.config_file.parent().unwrap()).unwrap();
        std::fs::write(&paths.config_file, "videos_dir = \"/custom\"\n").unwrap();
        std::fs::create_dir_all(paths.slice_unit.parent().unwrap()).unwrap();
        std::fs::write(&paths.slice_unit, "stale\n").unwrap();

        // Plan: keep the user's config, update the stale slice, create the rest.
        let plan = setup_plan_json(&paths);
        let files = plan["files"].as_array().unwrap();
        let action_of = |label: &str| {
            files.iter().find(|f| f["label"] == label).unwrap()["action"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(action_of("config"), "keep");
        assert_eq!(action_of("obs_slice"), "update");
        assert_eq!(action_of("portal_dropin"), "create");
        assert_eq!(action_of("desktop_entry"), "create");
        assert_eq!(action_of("user_ini"), "create");
        assert_eq!(plan["installed"].as_array().unwrap().len(), 4);
        assert_eq!(plan["skipped"].as_array().unwrap().len(), 1);

        let (installed, skipped) = apply_setup(&paths, false).unwrap();
        assert_eq!(
            std::fs::read_to_string(&paths.config_file).unwrap(),
            "videos_dir = \"/custom\"\n"
        );
        assert_eq!(skipped, vec![paths.config_file.display().to_string()]);
        assert_eq!(installed.len(), 4);
        assert!(installed.contains(&paths.slice_unit.display().to_string()));
        assert!(installed.contains(&paths.portal_dropin.display().to_string()));
        assert!(installed.contains(&paths.desktop_entry.display().to_string()));
        assert!(installed.contains(&paths.obs_user_ini.display().to_string()));
        assert_eq!(
            std::fs::read_to_string(&paths.slice_unit).unwrap(),
            OBS_SLICE_UNIT
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn setup_patches_autoreload_into_existing_user_ini() {
        let (root, paths) = setup_fixture("userini");
        std::fs::create_dir_all(paths.obs_user_ini.parent().unwrap()).unwrap();
        let original = "[General]\nConfirmOnExit=false\n\n[Appearance]\nFontScale=10\nTheme=com.obsproject.Yami.CyanHUD\n\n[Basic]\nProfile=HUD Game\n";
        std::fs::write(&paths.obs_user_ini, original).unwrap();

        // Missing AutoReload → plan says update, apply patches only Appearance.
        let plan = setup_plan_json(&paths);
        let files = plan["files"].as_array().unwrap();
        let user = files.iter().find(|f| f["label"] == "user_ini").unwrap();
        assert_eq!(user["action"], "update");
        let (installed, skipped) = apply_setup(&paths, false).unwrap();
        assert!(installed.contains(&paths.obs_user_ini.display().to_string()));
        assert!(!skipped.contains(&paths.obs_user_ini.display().to_string()));
        let out = std::fs::read_to_string(&paths.obs_user_ini).unwrap();
        assert_eq!(
            obs_rust_cli::ini_get(&out, "Appearance", "AutoReload").as_deref(),
            Some("true")
        );
        assert_eq!(
            obs_rust_cli::ini_get(&out, "Appearance", "FontScale").as_deref(),
            Some("10")
        );
        assert_eq!(
            obs_rust_cli::ini_get(&out, "Appearance", "Theme").as_deref(),
            Some("com.obsproject.Yami.CyanHUD")
        );
        assert_eq!(
            obs_rust_cli::ini_get(&out, "General", "ConfirmOnExit").as_deref(),
            Some("false")
        );
        assert_eq!(
            obs_rust_cli::ini_get(&out, "Basic", "Profile").as_deref(),
            Some("HUD Game")
        );
        assert_eq!(out.matches("AutoReload=").count(), 1);
        assert!(out.ends_with('\n'));
        assert_eq!(
            out.matches("ConfirmOnExit=false").count(),
            1,
            "other sections duplicated: {out}"
        );

        // Second run is a byte-identical no-op (never duplicates AutoReload).
        let (installed2, skipped2) = apply_setup(&paths, false).unwrap();
        assert!(!installed2.contains(&paths.obs_user_ini.display().to_string()));
        assert!(skipped2.contains(&paths.obs_user_ini.display().to_string()));
        assert_eq!(std::fs::read_to_string(&paths.obs_user_ini).unwrap(), out);
        let plan2 = setup_plan_json(&paths);
        let user2 = plan2["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["label"] == "user_ini")
            .unwrap();
        assert_eq!(user2["action"], "unchanged");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_autoreload_text_replaces_false_and_ignores_other_sections() {
        assert_eq!(
            ensure_autoreload_text("[Appearance]\nAutoReload=true\n"),
            None
        );
        assert_eq!(
            ensure_autoreload_text("[Appearance]\nAutoReload=TRUE\n"),
            None
        );
        let out = ensure_autoreload_text("[Appearance]\nAutoReload=false\n").unwrap();
        assert_eq!(out, "[Appearance]\nAutoReload=true\n");
        assert_eq!(out.matches("AutoReload=").count(), 1);
        // AutoReload in another section does not count; add to Appearance.
        let out = ensure_autoreload_text("[Other]\nAutoReload=true\n[Appearance]\nFontScale=10\n")
            .unwrap();
        assert_eq!(
            obs_rust_cli::ini_get(&out, "Appearance", "AutoReload").as_deref(),
            Some("true")
        );
        assert_eq!(
            obs_rust_cli::ini_get(&out, "Other", "AutoReload").as_deref(),
            Some("true")
        );
        assert_eq!(out.matches("AutoReload=").count(), 2);
        // Missing file/section → created.
        assert_eq!(
            ensure_autoreload_text("").unwrap(),
            "[Appearance]\nAutoReload=true\n"
        );
        assert_eq!(
            ensure_autoreload_text("[General]\nConfirmOnExit=false\n").unwrap(),
            "[General]\nConfirmOnExit=false\n\n[Appearance]\nAutoReload=true\n"
        );
    }

    #[test]
    fn apply_profile_args_parse_preset_and_dry_run() {
        let args = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
        assert_eq!(
            parse_apply_profile_args(&args(&[])).unwrap(),
            (String::new(), false, None)
        );
        assert_eq!(
            parse_apply_profile_args(&args(&["--dry-run"])).unwrap(),
            (String::new(), true, None)
        );
        assert_eq!(
            parse_apply_profile_args(&args(&["-n"])).unwrap(),
            (String::new(), true, None)
        );
        assert_eq!(
            parse_apply_profile_args(&args(&["--preset", "nvenc", "--dry-run"])).unwrap(),
            ("nvenc".to_string(), true, None)
        );
        assert_eq!(
            parse_apply_profile_args(&args(&["--preset=vaapi-h264"])).unwrap(),
            ("vaapi-h264".to_string(), false, None)
        );
        assert_eq!(
            parse_apply_profile_args(&args(&["--replay-buffer", "30"])).unwrap(),
            (String::new(), false, Some(30))
        );
        assert_eq!(
            parse_apply_profile_args(&args(&["--replay-buffer=90", "--preset", "x264-1080"]))
                .unwrap(),
            ("x264-1080".to_string(), false, Some(90))
        );
        assert!(parse_apply_profile_args(&args(&["--preset"])).is_err());
        assert!(parse_apply_profile_args(&args(&["--replay-buffer"])).is_err());
        assert!(parse_apply_profile_args(&args(&["--replay-buffer", "0"])).is_err());
        assert!(parse_apply_profile_args(&args(&["--replay-buffer", "abc"])).is_err());
        assert!(parse_apply_profile_args(&args(&["--bogus"])).is_err());

        // Empty preset resolves to the x264-1080 default in the shared lib.
        assert_eq!(obs_rust_cli::DEFAULT_PROFILE_PRESET, "x264-1080");
        assert_eq!(
            obs_rust_cli::normalize_preset("").unwrap(),
            obs_rust_cli::DEFAULT_PROFILE_PRESET
        );
        assert_eq!(obs_rust_cli::normalize_preset("").unwrap(), "x264-1080");
        assert_eq!(
            obs_rust_cli::normalize_preset(" VAAPI-HEVC ").unwrap(),
            "vaapi-hevc"
        );
        assert_eq!(
            obs_rust_cli::normalize_preset(" X264-1440 ").unwrap(),
            "x264-1440"
        );
        assert_eq!(
            parse_apply_profile_args(&args(&["--preset=x264-1440"])).unwrap(),
            ("x264-1440".to_string(), false, None)
        );
        // Usage/help strings document the default, the no-game iGPU path and the
        // desktop/demo 1440p preset.
        assert!(USAGE.contains("--preset defaults to x264-1080"));
        assert!(USAGE.contains("vaapi-hevc = no-game iGPU path"));
        assert!(USAGE.contains("x264-1440 = desktop/demo 1440p capture"));
        assert!(USAGE.contains("x264-1080|x264-1440"));
        assert!(APPLY_PROFILE_USAGE.contains("--preset defaults to x264-1080"));
        assert!(APPLY_PROFILE_USAGE.contains("vaapi-hevc is the no-game iGPU path"));
        assert!(APPLY_PROFILE_USAGE.contains("x264-1440 is the desktop/demo preset"));
        assert!(APPLY_PROFILE_USAGE.contains("x264-1080|x264-1440"));
        assert!(APPLY_PROFILE_USAGE.contains("1440p60"));
        assert!(USAGE.contains("--replay-buffer <sec>"));
        assert!(APPLY_PROFILE_USAGE.contains("--replay-buffer <sec>"));
        assert!(APPLY_PROFILE_USAGE.contains("RecRBTime"));
    }
}
