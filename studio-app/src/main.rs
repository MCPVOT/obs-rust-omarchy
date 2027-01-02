//! obs-studio-hud — standalone Tauri v2 desktop Studio HUD for OBS-Studio-Rust.
//!
//! Loads the shared `studio/index.html` HUD and serves it entirely in-process:
//! no local HTTP server, no listening TCP ports. The HUD detects
//! `window.__TAURI__.core.invoke` and calls these six commands:
//!
//!   get_state             -> {reachable, ws_address, portal_stale, tctl_c, font_scale,
//!                             record, stream, replay, stats, current_scene, scenes,
//!                             capture, audio, disk_free_gb, disk_low, profile_preset,
//!                             whisper_ready, clip_progress}
//!   get_preview_data_url  -> "data:image/png;base64,..." (empty string when offline/0x0)
//!   get_image_data_url    -> "data:image/<mime>;base64,..." for a confined image in videos_dir
//!   get_chapters_md       -> chapters.md text for a confined `.md` file in videos_dir
//!   get_clips             -> {dir, clips:[{name, path, size, modified}]}
//!   run_action(payload)   -> {ok, detail, error?}
//!
//! This crate is only a thin Tauri IPC shell: every helper (WsPool, mako DND,
//! demo flags, clip args, folder open, whisper readiness, audio mute, disk
//! guard) lives in `obs-rust-cli`'s lib. All blocking work (obs-websocket round
//! trips, obs-clip VAAPI encodes, hyprctl) runs inside `spawn_blocking` so long
//! bundles/captions/autocuts never freeze the HUD's event loop. A persistent
//! obs-websocket connection and a 5-second `tctl_c`/`portal_stale`/
//! `disk_free_gb` telemetry cache live in managed state so 2-second HUD polling
//! stays cheap.
#[cfg(test)]
use obs_rust_cli::confine_to_videos_dir_in;
use obs_rust_cli::{
    apply_profile, attach_status_telemetry, audio_inputs, base64, base64_encode,
    chapter_action_with, clip_action_args, confine_to_videos_dir, copy_to_clipboard,
    cover_action_with, cover_status_from_state, current_scene_name, demo_dnd_apply,
    demo_dnd_enabled, disk_free_gb, dnd_is_on, dnd_supported, find_scene_source, grab_preview_png,
    is_transport_error, list_clips, mako_dnd, obs_req, open_capture_properties, open_videos_folder,
    parse_cover_mode, parse_max_minutes, parse_replay_mode, portal_status,
    profile_encoder_telemetry, profile_preset_telemetry, read_cover_state,
    record_action_with_force, record_dir_ok_in, record_output_dir, remaining_auto_stop_s,
    repair_offline_message, repair_portal, repair_session_with_portal, replay_action_with,
    resize_obs_window, run_sibling, scene_action_with, scene_sources, set_source_enabled,
    spawn_detached, state_snapshot_offline, state_snapshot_with_env, tctl_c, toggle_input_mute,
    truthy_value, videos_dir, whisper_ready, window_close, window_move, window_open, xdg_open_bin,
    xdg_open_command, zoom_obs_font, WsPool,
};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::State;

const ENV_CACHE_TTL: Duration = Duration::from_secs(5);

/// Image lightbox: extensions accepted by `get_image_data_url`.
const IMAGE_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
/// Image lightbox: hard cap on the file size (12 MiB).
const IMAGE_MAX_BYTES: u64 = 12 * 1024 * 1024;
/// Files the HUD may hand to `xdg-open` via the `open_path` action, or copy to
/// the clipboard via `copy_path`.
const OPEN_PATH_EXTS: [&str; 12] = [
    "mp4", "mkv", "mov", "webm", "gif", "png", "jpg", "jpeg", "webp", "md", "srt", "json",
];
/// Primary artifact paths carried in `data` after a successful `clip` action.
const CLIP_OUTPUT_KEYS: [&str; 4] = ["output", "sheet_png", "web_mp4", "chapters_md"];
/// Inline chapters.md viewer (`get_chapters_md`): only `.md` inside videos_dir.
const CHAPTERS_EXTS: [&str; 1] = ["md"];
/// Inline chapters.md viewer: hard cap on the markdown file size (256 KiB).
const CHAPTERS_MAX_BYTES: u64 = 256 * 1024;
/// Tauri IPC commands the HUD may call; kept in lockstep with
/// `tauri::generate_handler!` and the `studio/index.html` invoke sites.
#[cfg(test)]
const HUD_IPC_COMMANDS: [&str; 6] = [
    "get_state",
    "get_preview_data_url",
    "get_image_data_url",
    "get_chapters_md",
    "get_clips",
    "run_action",
];

#[derive(Clone, Debug, PartialEq)]
struct EnvTelemetry {
    tctl_c: Option<f64>,
    portal_stale: bool,
    disk_free_gb: Option<f64>,
    profile: String,
    encoder: String,
    profile_preset: String,
    whisper_ready: bool,
    dnd_supported: bool,
    dnd_active: bool,
    record_dir: Option<String>,
    record_dir_ok: bool,
}

struct EnvCache {
    at: Instant,
    telemetry: EnvTelemetry,
}

/// In-flight `obs-clip` job tracked so the HUD can show a busy/progress state
/// on the matching clip row (also when the clip came from MCP/Hermes, not a click).
#[derive(Clone, Debug)]
struct ClipActivity {
    op: String,
    path: String,
    started: Instant,
}

/// Managed app state: one shared persistent obs-websocket pool + 5 s env cache.
/// Demo DND arming lives in the cross-surface `demo-dnd.active` marker file.
/// `auto_stop_deadline` is the optional recording max-duration deadline armed
/// by a `record` action with `max_minutes` (cleared on stop / expiry).
/// `clip` tracks the in-flight `obs-clip` job for the HUD busy row.
/// `Arc`-backed so commands can clone it into `spawn_blocking` closures.
#[derive(Default, Clone)]
struct AppState {
    ws: Arc<WsPool>,
    env: Arc<Mutex<Option<EnvCache>>>,
    auto_stop_deadline: Arc<Mutex<Option<Instant>>>,
    clip: Arc<Mutex<Option<ClipActivity>>>,
}

/// Mark `obs-clip <op> <path>` as running before the blocking child spawn.
fn begin_clip(state: &AppState, op: &str, path: &str) {
    if let Ok(mut guard) = state.clip.lock() {
        *guard = Some(ClipActivity {
            op: op.to_string(),
            path: path.to_string(),
            started: Instant::now(),
        });
    }
}

/// Clear the in-flight clip marker once `obs-clip` returns (success or error).
fn end_clip(state: &AppState) {
    if let Ok(mut guard) = state.clip.lock() {
        *guard = None;
    }
}

/// Pure serializer for `get_state.clip_progress`: testable with synthetic
/// instants and no live OBS / GPU encode.
fn clip_progress_from(activity: Option<&ClipActivity>, now: Instant) -> Value {
    match activity {
        Some(a) => json!({
            "active": true,
            "op": a.op,
            "path": a.path,
            "elapsed_s": now.saturating_duration_since(a.started).as_secs(),
        }),
        None => json!({"active": false, "op": "", "path": "", "elapsed_s": 0}),
    }
}

fn clip_progress_now(state: &AppState) -> Value {
    let activity = state.clip.lock().ok().and_then(|g| g.clone());
    clip_progress_from(activity.as_ref(), Instant::now())
}

/// Attach the HUD-only `clip_progress` field to a `get_state` snapshot.
fn attach_clip_progress(mut out: Value, clip_progress: Value) -> Value {
    if let Some(obj) = out.as_object_mut() {
        obj.insert("clip_progress".into(), clip_progress);
    }
    out
}

/// Attach the matched profile preset (`x264-1080`, … or `""`) so the HUD can
/// decide whether the **FIX ENCODER** button is needed without guessing.
fn attach_profile_preset(mut out: Value, preset: &str) -> Value {
    if let Some(obj) = out.as_object_mut() {
        obj.insert("profile_preset".into(), json!(preset));
    }
    out
}

fn needs_dmabuf_workaround(wayland_display: Option<&str>, dmabuf_renderer: Option<&str>) -> bool {
    wayland_display.is_some_and(|v| !v.is_empty()) && dmabuf_renderer.is_none()
}

/// WebKitGTK DMABUF rendering is blank on AMD gfx1151 Wayland; disable it before
/// Tauri/GTK initialises unless the user opted out explicitly.
fn configure_webkit_env() {
    let wayland = std::env::var("WAYLAND_DISPLAY").ok();
    let dmabuf = std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok();
    if needs_dmabuf_workaround(wayland.as_deref(), dmabuf.as_deref()) {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

fn cache_fresh(age: Duration) -> bool {
    age < ENV_CACHE_TTL
}

/// Read all env telemetry from disk/proc (no obs-websocket calls): thermal,
/// portal staleness, disk space, active OBS profile/encoder, whisper
/// readiness, DND support/state and record output dir telemetry (cached so
/// 2 s polling never re-walks PATH/config).
fn read_env_telemetry() -> EnvTelemetry {
    let portal = portal_status();
    let (profile, encoder) = profile_encoder_telemetry();
    let profile_preset = profile_preset_telemetry();
    let record_dir = record_output_dir();
    EnvTelemetry {
        tctl_c: tctl_c(),
        portal_stale: portal.stale(),
        disk_free_gb: disk_free_gb(),
        profile,
        encoder,
        profile_preset,
        whisper_ready: whisper_ready(),
        dnd_supported: dnd_supported(),
        dnd_active: dnd_is_on().unwrap_or(false),
        record_dir_ok: record_dir_ok_in(record_dir.as_deref(), &videos_dir()),
        record_dir,
    }
}

/// 5-second-cached telemetry (`tctl_c`, `portal_stale`, `disk_free_gb`,
/// `profile`, `encoder`, `whisper_ready`) so HUD polling triggers zero extra
/// I/O per request inside the TTL.
fn env_cache(state: &AppState) -> EnvTelemetry {
    let mut guard = state.env.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = guard.as_ref() {
        if cache_fresh(c.at.elapsed()) {
            return c.telemetry.clone();
        }
    }
    let telemetry = read_env_telemetry();
    *guard = Some(EnvCache {
        at: Instant::now(),
        telemetry: telemetry.clone(),
    });
    telemetry
}

fn preview_data_url(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", base64(png))
}

/// MIME type for a confined image path (`png`, `jpg`/`jpeg`, `webp`).
fn image_mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => "application/octet-stream",
    }
}

/// Read a confined image and return `data:image/<mime>;base64,...`. Refuses
/// files above [`IMAGE_MAX_BYTES`] before reading them.
fn image_data_url_from_file(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("stat {}: {e}", path.display()))?;
    if meta.len() > IMAGE_MAX_BYTES {
        return Err(format!(
            "image too large: {} bytes (max 12 MiB)",
            meta.len()
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if bytes.len() as u64 > IMAGE_MAX_BYTES {
        return Err(format!(
            "image too large: {} bytes (max 12 MiB)",
            bytes.len()
        ));
    }
    Ok(format!(
        "data:{};base64,{}",
        image_mime_for(path),
        base64_encode(&bytes)
    ))
}

/// `get_image_data_url` core: confine `path` to the videos dir, then encode it
/// as a data URL.
fn image_data_url(path: &str) -> Result<String, String> {
    let canon = confine_to_videos_dir(path, &IMAGE_EXTS)?;
    image_data_url_from_file(&canon)
}

/// Test seam: the same confinement against an injectable videos-dir root.
#[cfg(test)]
fn image_data_url_in(root: &Path, path: &str) -> Result<String, String> {
    let canon = confine_to_videos_dir_in(root, path, &IMAGE_EXTS)?;
    image_data_url_from_file(&canon)
}

/// Read a confined chapters markdown file as UTF-8 text. Refuses files above
/// [`CHAPTERS_MAX_BYTES`] before reading them and rejects non-UTF-8 content.
fn chapters_md_from_file(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("stat {}: {e}", path.display()))?;
    if meta.len() > CHAPTERS_MAX_BYTES {
        return Err(format!(
            "chapters file too large: {} bytes (max 256 KiB)",
            meta.len()
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if bytes.len() as u64 > CHAPTERS_MAX_BYTES {
        return Err(format!(
            "chapters file too large: {} bytes (max 256 KiB)",
            bytes.len()
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| format!("chapters file is not valid UTF-8: {}", path.display()))
}

/// `get_chapters_md` core: confine `path` to the videos dir (`.md` only),
/// then return the file's text for the HUD's inline `<pre>` viewer.
fn chapters_md_text(path: &str) -> Result<String, String> {
    let canon = confine_to_videos_dir(path, &CHAPTERS_EXTS)?;
    chapters_md_from_file(&canon)
}

/// Test seam: the same confinement against an injectable videos-dir root.
#[cfg(test)]
fn chapters_md_text_in(root: &Path, path: &str) -> Result<String, String> {
    let canon = confine_to_videos_dir_in(root, path, &CHAPTERS_EXTS)?;
    chapters_md_from_file(&canon)
}

/// Parse the optional `muted` boolean from a mute action payload.
fn parse_mute_flag(v: &Value) -> Result<Option<bool>, String> {
    match v.get("muted") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(Value::String(s)) => Ok(Some(truthy_value(s))),
        Some(Value::Number(n)) => Ok(Some(n.as_i64() == Some(1))),
        Some(_) => Err("mute `muted` must be a boolean".into()),
    }
}

/// Parsed `source_toggle` payload: which scene item, optional explicit state.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceToggle {
    item_id: i64,
    name: Option<String>,
    enabled: Option<bool>,
}

fn parse_source_toggle(v: &Value) -> Result<SourceToggle, String> {
    let item_id = match v.get("item_id") {
        Some(Value::Number(n)) => n.as_i64().filter(|i| *i >= 0),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok().filter(|i| *i >= 0),
        _ => None,
    }
    .ok_or_else(|| "source_toggle requires a non-negative integer `item_id`".to_string())?;
    let enabled = match v.get("enabled") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::String(s)) => Some(truthy_value(s)),
        Some(Value::Number(n)) => Some(n.as_i64() == Some(1)),
        Some(_) => return Err("source_toggle `enabled` must be a boolean".into()),
    };
    let name = value_str(v, "name").map(str::to_string);
    Ok(SourceToggle {
        item_id,
        name,
        enabled,
    })
}

/// Human detail for a `source_toggle` result: `Shown <name>` / `Hidden <name>`.
fn source_toggle_detail(v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    let name = value_str(v, "name").unwrap_or("source");
    match v.get("enabled").and_then(|x| x.as_bool()) {
        Some(true) => format!("Shown {name}"),
        Some(false) => format!("Hidden {name}"),
        None => format!("Toggled {name}"),
    }
}

/* ---------------- auto-stop max-duration guard (HUD side) ---------------- */

fn set_auto_stop_deadline(state: &AppState, deadline: Option<Instant>) {
    let mut guard = state
        .auto_stop_deadline
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = deadline;
}

fn auto_stop_deadline(state: &AppState) -> Option<Instant> {
    *state
        .auto_stop_deadline
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn clear_auto_stop_if(state: &AppState, deadline: Instant) {
    let mut guard = state
        .auto_stop_deadline
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if *guard == Some(deadline) {
        *guard = None;
    }
}

/// Arm the auto-stop deadline `minutes` from `now` and return it.
fn arm_auto_stop_at(state: &AppState, minutes: u64, now: Instant) -> Instant {
    let deadline = now + Duration::from_secs(minutes.saturating_mul(60));
    set_auto_stop_deadline(state, Some(deadline));
    deadline
}

/// Attach the HUD-only `get_state` fields (`sources`, `auto_stop_remaining_s`).
fn with_hud_state_extras(
    mut snapshot: Value,
    sources: Vec<Value>,
    remaining: Option<u64>,
) -> Value {
    if let Some(obj) = snapshot.as_object_mut() {
        obj.insert("sources".into(), json!(sources));
        obj.insert("auto_stop_remaining_s".into(), json!(remaining));
    }
    snapshot
}

/// Attach DND + record output dir telemetry to a `get_state` snapshot.
fn with_hud_dnd_and_record(
    mut snapshot: Value,
    dnd_supported: bool,
    dnd_active: bool,
    record_dir: Option<String>,
    record_dir_ok: bool,
) -> Value {
    if let Some(obj) = snapshot.as_object_mut() {
        obj.insert("dnd_supported".into(), json!(dnd_supported));
        obj.insert("dnd_active".into(), json!(dnd_active));
        obj.insert("record_dir".into(), json!(record_dir));
        obj.insert("record_dir_ok".into(), json!(record_dir_ok));
    }
    snapshot
}

/// Attach privacy-cover telemetry to `get_state`: `covered` bool + `cover`
/// status object from the state dir snapshot (`{ok, covered, scene?, muted?}`).
fn with_cover_state(mut snapshot: Value, cover: Value) -> Value {
    if let Some(obj) = snapshot.as_object_mut() {
        let covered = cover
            .get("covered")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        obj.insert("covered".into(), json!(covered));
        obj.insert("cover".into(), cover);
    }
    snapshot
}

fn cover_detail(v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    let covered = v.get("covered").and_then(|x| x.as_bool()).unwrap_or(false);
    if covered {
        let n = v
            .get("muted")
            .and_then(|x| x.as_array())
            .map(Vec::len)
            .unwrap_or(0);
        let scene = value_str(v, "scene").unwrap_or("Cover");
        format!("Cover on ({scene}, {n} input(s) muted)")
    } else {
        match value_str(v, "restored_scene") {
            Some(scene) => format!("Cover off (restored {scene})"),
            None => "Cover off".into(),
        }
    }
}

/// Watcher thread body: 1 s ticks while this exact deadline stays armed and
/// recording stays active. On expiry it stops recording, syncs `obs-rec.state`
/// (via the shared record action) and `demo-dnd.active`, then clears the
/// deadline. A cleared/re-armed deadline (manual stop or `get_state` seeing
/// `outputActive == false`) makes the watcher exit quietly.
fn auto_stop_watch(state: AppState, deadline: Instant, tick: Duration) {
    loop {
        std::thread::sleep(tick);
        if auto_stop_deadline(&state) != Some(deadline) {
            return;
        }
        if Instant::now() < deadline {
            let active = state.ws.with_ws(|ws| {
                let st = obs_req(ws, "GetRecordStatus", json!({}))?;
                Ok(st
                    .pointer("/responseData/outputActive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false))
            });
            if matches!(active, Ok(false)) {
                clear_auto_stop_if(&state, deadline);
                return;
            }
            continue;
        }
        let stopped = state
            .ws
            .with_ws(|ws| record_action_with_force(ws, "stop", false));
        match stopped {
            Ok(val) if val.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) => {
                if let Some(add) = demo_dnd_apply(false, "StopRecord") {
                    mako_dnd(add);
                }
            }
            _ => {}
        }
        clear_auto_stop_if(&state, deadline);
        return;
    }
}

/// Arm the auto-stop deadline and spawn the watcher thread (replaces any
/// previous deadline; the old watcher exits on its next tick).
fn arm_auto_stop(state: &AppState, minutes: u64) {
    let deadline = arm_auto_stop_at(state, minutes, Instant::now());
    let st = state.clone();
    let _ = std::thread::Builder::new()
        .name("auto-stop".into())
        .spawn(move || auto_stop_watch(st, deadline, Duration::from_secs(1)));
}

/* ---------------- IPC commands (all async, blocking work off the UI thread) ---------------- */

#[tauri::command]
async fn get_state(state: State<'_, AppState>) -> Result<Value, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let tel = env_cache(&state);
        let (snapshot, audio, sources) = match state.ws.with_ws(|ws| {
            let snap = state_snapshot_with_env(ws, tel.portal_stale, tel.tctl_c)?;
            let audio = match audio_inputs(ws) {
                Ok(a) => a,
                Err(e) if is_transport_error(&e) => return Err(e),
                Err(_) => Vec::new(),
            };
            let scene = snap
                .get("current_scene")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let sources = if scene.is_empty() {
                Vec::new()
            } else {
                match scene_sources(ws, &scene) {
                    Ok(list) => list,
                    Err(e) if is_transport_error(&e) => return Err(e),
                    Err(_) => Vec::new(),
                }
            };
            Ok((snap, audio, sources))
        }) {
            Ok(v) => v,
            Err(_) => (
                state_snapshot_offline(tel.portal_stale, tel.tctl_c),
                Vec::new(),
                Vec::new(),
            ),
        };
        let out = attach_status_telemetry(
            snapshot,
            audio,
            tel.disk_free_gb,
            &tel.profile,
            &tel.encoder,
            tel.whisper_ready,
        );
        let active = out
            .pointer("/record/outputActive")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !active {
            set_auto_stop_deadline(&state, None);
        }
        let remaining = remaining_auto_stop_s(auto_stop_deadline(&state), Instant::now());
        let out = with_hud_state_extras(out, sources, remaining);
        let out = with_hud_dnd_and_record(
            out,
            tel.dnd_supported,
            tel.dnd_active,
            tel.record_dir,
            tel.record_dir_ok,
        );
        let cover = cover_status_from_state(read_cover_state().as_ref());
        let out = with_cover_state(out, cover);
        let out = attach_profile_preset(out, &tel.profile_preset);
        Ok(attach_clip_progress(out, clip_progress_now(&state)))
    })
    .await
    .map_err(|e| format!("get_state task failed: {e}"))?
}

#[tauri::command]
async fn get_preview_data_url(state: State<'_, AppState>) -> Result<String, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        match state.ws.with_ws(|ws| grab_preview_png(ws, None, 960, 80)) {
            Ok(png) if !png.is_empty() => preview_data_url(&png),
            _ => String::new(),
        }
    })
    .await
    .map_err(|e| format!("get_preview_data_url task failed: {e}"))
}

#[tauri::command]
async fn get_image_data_url(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || image_data_url(&path))
        .await
        .map_err(|e| format!("get_image_data_url task failed: {e}"))?
}

#[tauri::command]
async fn get_chapters_md(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || chapters_md_text(&path))
        .await
        .map_err(|e| format!("get_chapters_md task failed: {e}"))?
}

#[tauri::command]
async fn get_clips() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(list_clips)
        .await
        .map_err(|e| format!("get_clips task failed: {e}"))
}

#[tauri::command]
async fn run_action(state: State<'_, AppState>, payload: Value) -> Result<Value, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || action_response(dispatch_action(&state, &payload)))
        .await
        .map_err(|e| format!("run_action task failed: {e}"))
}

/* ---------------- action dispatch ---------------- */

enum ActionOutcome {
    Ok { detail: String, data: Option<Value> },
    BadRequest(String),
    Failed(String),
}

impl ActionOutcome {
    fn ok_data(detail: impl Into<String>, data: Value) -> Self {
        ActionOutcome::Ok {
            detail: detail.into(),
            data: Some(data),
        }
    }
}

fn action_response(outcome: ActionOutcome) -> Value {
    match outcome {
        ActionOutcome::Ok { detail, data } => {
            let mut obj = serde_json::Map::new();
            obj.insert("ok".into(), json!(true));
            obj.insert("detail".into(), json!(detail));
            if let Some(d) = data {
                obj.insert("data".into(), d);
            }
            Value::Object(obj)
        }
        ActionOutcome::BadRequest(e) => json!({"ok": false, "detail": "", "error": e}),
        ActionOutcome::Failed(e) => json!({"ok": false, "detail": "", "error": e}),
    }
}

fn looks_like_json_detail(s: &str) -> bool {
    let t = s.trim();
    t.starts_with('{') || t.starts_with('[')
}

/// Explicit human `v["detail"]` when present and not raw JSON.
fn explicit_detail(v: &Value) -> Option<String> {
    let s = v.get("detail")?.as_str()?.trim();
    if s.is_empty() || looks_like_json_detail(s) {
        None
    } else {
        Some(s.to_string())
    }
}

fn value_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn basename_of(path: &str) -> String {
    Path::new(path.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string()
}

/// `Opened <filename>` detail for the `open_path` action.
fn open_path_detail(v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    match value_str(v, "path")
        .map(basename_of)
        .filter(|n| !n.is_empty())
    {
        Some(name) => format!("Opened {name}"),
        None => "Opened file".into(),
    }
}

/// Spawn an opener detached on a canonical confined file and report it.
/// `opener == "xdg-open"` resolves through [`xdg_open_bin`] (PATH, standard
/// dirs, then `gio open`); any other value is an explicit test program.
fn open_canonical(canon: &Path, opener: &str) -> Result<Value, String> {
    let name = basename_of(&canon.to_string_lossy());
    if name.is_empty() {
        return Err(format!("not a file: {}", canon.display()));
    }
    let bin = if opener == "xdg-open" {
        xdg_open_bin().ok_or_else(|| "xdg-open/gio not found".to_string())?
    } else {
        opener.to_string()
    };
    let mut cmd = xdg_open_command(&bin, canon);
    spawn_detached(&mut cmd).map_err(|e| format!("{bin} {}: {e}", canon.display()))?;
    Ok(json!({
        "ok": true,
        "action": "open_path",
        "path": canon.display().to_string(),
        "name": name,
        "detail": format!("Opened {name}"),
    }))
}

/// `open_path` action: confine `path` to the videos dir, then hand the
/// canonical path to the discovered desktop opener (`xdg-open`/`gio`).
fn open_path_action(path: &str) -> Result<Value, String> {
    let canon = confine_to_videos_dir(path, &OPEN_PATH_EXTS)?;
    open_canonical(&canon, "xdg-open")
}

/// `copy_path` action: confine `path` to the videos dir and copy its `file://`
/// URI to the Wayland clipboard as `text/uri-list` (explicit only).
fn copy_path_action(path: &str) -> Result<Value, String> {
    let canon = confine_to_videos_dir(path, &OPEN_PATH_EXTS)?;
    copy_to_clipboard(&canon)?;
    let name = canon
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string();
    Ok(json!({
        "ok": true,
        "action": "copy_path",
        "path": canon.display().to_string(),
        "name": name,
        "detail": format!("Copied {name} to clipboard"),
    }))
}

/// Test seam: the same guard with an injectable videos-dir root and opener
/// command so the action can be unit-tested without touching the desktop.
/// Passing `"xdg-open"` exercises the real discovery path.
#[cfg(test)]
fn open_path_in(root: &Path, path: &str, opener: &str) -> Result<Value, String> {
    let canon = confine_to_videos_dir_in(root, path, &OPEN_PATH_EXTS)?;
    open_canonical(&canon, opener)
}

/// Lenient boolean flag from a payload (`true`, `"true"`, `1`).
fn parse_bool_flag(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => truthy_value(s),
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        _ => false,
    }
}

/// Human detail for an `apply_profile` result.
fn apply_profile_detail(v: &Value) -> String {
    let preset = value_str(v, "preset").unwrap_or("encoder");
    let dry = v.get("dry_run").and_then(|x| x.as_bool()).unwrap_or(false);
    let n = v
        .get("updated_files")
        .and_then(|x| x.as_array())
        .map(Vec::len)
        .unwrap_or(0);
    if dry {
        format!("Dry run: {preset} would update {n} file(s)")
    } else if n == 0 {
        format!("Encoder preset {preset} already applied")
    } else {
        format!("Applied encoder preset {preset} ({n} file(s))")
    }
}

fn record_detail(mode: &str, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    let is_stop =
        mode.trim() == "stop" || v.get("action").and_then(|x| x.as_str()) == Some("StopRecord");
    if is_stop {
        if let Some(q) = v.get("qa") {
            let line = obs_rust_cli::qa_summary(q);
            if !line.is_empty() {
                return format!("Recording stopped · {line}");
            }
        }
    }
    match mode.trim() {
        "start" => "Recording started".into(),
        "stop" => "Recording stopped".into(),
        _ => "Recording toggled".into(),
    }
}

fn replay_detail(mode: &str, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    let path = value_str(v, "saved_path")
        .map(basename_of)
        .filter(|n| !n.is_empty());
    match match mode.trim() {
        "" => "save",
        other => other,
    } {
        "save" => match path {
            Some(name) => format!("Saved replay {name}"),
            None => "Replay save requested".into(),
        },
        "start" => "Replay buffer started".into(),
        "stop" => "Replay buffer stopped".into(),
        "last" => match path {
            Some(name) => format!("Last replay {name}"),
            None => "No replay saved yet".into(),
        },
        "state" => match v.get("outputActive").and_then(|x| x.as_bool()) {
            Some(true) => "Replay buffer active".into(),
            _ => "Replay buffer off".into(),
        },
        _ => "Replay buffer toggled".into(),
    }
}

fn pause_detail(was_paused: Option<bool>, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    match was_paused {
        Some(true) => "Recording resumed".into(),
        Some(false) => "Recording paused".into(),
        None => "Pause toggled".into(),
    }
}

fn scene_detail(requested: &str, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    let name = value_str(v, "scene").unwrap_or_else(|| requested.trim());
    if name.is_empty() {
        "Scene switched".into()
    } else {
        format!("Switched scene to {name}")
    }
}

fn chapter_detail(requested: &str, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    let label = value_str(v, "chapter").unwrap_or_else(|| requested.trim());
    if label.is_empty() {
        "Added chapter".into()
    } else {
        format!("Added chapter: {label}")
    }
}

fn mute_detail(requested: &str, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    let input = value_str(v, "input").unwrap_or_else(|| requested.trim());
    match v.get("muted").and_then(|x| x.as_bool()) {
        Some(true) => format!("Muted {input}"),
        Some(false) => format!("Unmuted {input}"),
        None => format!("Toggled mute: {input}"),
    }
}

fn size_detail(requested: &str, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    let preset = value_str(v, "preset").unwrap_or_else(|| requested.trim());
    match (
        v.get("width").and_then(|x| x.as_u64()),
        v.get("height").and_then(|x| x.as_u64()),
    ) {
        (Some(w), Some(h)) => format!("Resized OBS to {preset} ({w}x{h})"),
        _ => format!("Resized OBS to {preset}"),
    }
}

fn repair_detail(v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    let restarted = v
        .get("portal_restarted")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let opened = v
        .get("opened_properties")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let source = value_str(v, "capture_source").unwrap_or("display");
    match (restarted, opened) {
        (true, true) => format!("Portal reconnected; picker reopened for {source}"),
        (true, false) => "Portal reconnected; session repaired".into(),
        (false, true) => format!("Session repaired; picker reopened for {source}"),
        (false, false) => "Session repaired".into(),
    }
}

fn props_detail(v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    match value_str(v, "input") {
        Some(name) => format!("Opened properties for {name}"),
        None => "Opened capture properties".into(),
    }
}

fn zoom_detail(msg: &str, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    let m = msg.trim();
    if m.is_empty() {
        "OBS font scale updated".into()
    } else {
        m.to_string()
    }
}

fn simple_detail(action: &str, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    match action {
        "open" => "OBS launched".into(),
        "close" => "OBS closed".into(),
        "move" => "Moved OBS to the next monitor".into(),
        "open_folder" => "Opened recordings folder".into(),
        "zoom" => "OBS font scale updated".into(),
        "open_path" => match value_str(v, "path")
            .map(basename_of)
            .filter(|n| !n.is_empty())
        {
            Some(name) => format!("Opened {name}"),
            None => "Opened file".into(),
        },
        other => format!("{other} ok"),
    }
}

fn clip_detail(op: &str, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    if op == "bundle" {
        return match value_str(v, "web_mp4")
            .map(basename_of)
            .filter(|n| !n.is_empty())
        {
            Some(name) => format!("Bundle ready ({name})"),
            None => "Bundle ready".into(),
        };
    }
    if op == "captions" {
        if let Some(srt) = value_str(v, "srt")
            .map(basename_of)
            .filter(|n| !n.is_empty())
        {
            return format!("Captions ready ({srt})");
        }
        return "Captions ready".into();
    }
    if let Some(msg) = value_str(v, "message") {
        return msg.to_string();
    }
    if let Some(out) = value_str(v, "output")
        .map(basename_of)
        .filter(|n| !n.is_empty())
    {
        return format!("Exported {out}");
    }
    if op == "list" {
        let n = v
            .get("clips")
            .and_then(|c| c.as_array())
            .map(Vec::len)
            .unwrap_or(0);
        return format!("Listed {n} clip(s)");
    }
    if op == "probe" {
        return "Probe complete".into();
    }
    format!("{op} ready")
}

fn action_detail(action: &str, payload: &Value, v: &Value) -> String {
    let s = |key: &str| -> String {
        match payload.get(key) {
            Some(Value::String(x)) => x.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        }
    };
    match action {
        "record" => record_detail(&s("mode"), v),
        "replay" => replay_detail(&s("mode"), v),
        "cover" => cover_detail(v),
        "scene" => scene_detail(&s("name"), v),
        "chapter" => chapter_detail(&s("label"), v),
        "mute" => mute_detail(&s("input"), v),
        "size" => size_detail(&s("preset"), v),
        "repair" => repair_detail(v),
        "props" => props_detail(v),
        "zoom" => zoom_detail("", v),
        "clip" => clip_detail(&s("op"), v),
        "source_toggle" => source_toggle_detail(v),
        "open_path" => open_path_detail(v),
        "apply_profile" => apply_profile_detail(v),
        "open" | "close" | "move" | "open_folder" => simple_detail(action, v),
        _ => explicit_detail(v).unwrap_or_else(|| format!("{action} ok")),
    }
}

fn failed_from_value(v: &Value) -> ActionOutcome {
    let st = v.get("requestStatus").cloned().unwrap_or(Value::Null);
    ActionOutcome::Failed(format!("request failed: {st}"))
}

fn ok_outcome<F>(v: Value, detail: F) -> ActionOutcome
where
    F: FnOnce(&Value) -> String,
{
    let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);
    if ok {
        let d = detail(&v);
        ActionOutcome::ok_data(d, v)
    } else {
        failed_from_value(&v)
    }
}

fn outcome_from_value(action: &str, payload: &Value, r: Result<Value, String>) -> ActionOutcome {
    match r {
        Ok(v) => ok_outcome(v, |val| action_detail(action, payload, val)),
        Err(e) => ActionOutcome::Failed(e),
    }
}

fn failure_detail(text: &str, fallback: &str) -> String {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        for key in ["error", "message", "detail"] {
            if let Some(s) = v.get(key).and_then(|x| x.as_str()).map(str::trim) {
                if !s.is_empty() && !looks_like_json_detail(s) {
                    return s.to_string();
                }
            }
        }
    }
    if t.is_empty() || looks_like_json_detail(t) {
        fallback.to_string()
    } else {
        t.to_string()
    }
}

/// Extract the primary artifact paths (`output`, `sheet_png`, `web_mp4`,
/// `chapters_md`) into a clip receipt's `data` so the HUD can offer
/// VIEW SHEET / OPEN OUTPUT. Missing paths are carried as `null`.
fn with_clip_outputs(mut v: Value) -> Value {
    if let Some(obj) = v.as_object_mut() {
        for key in CLIP_OUTPUT_KEYS {
            let path = obj
                .get(key)
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            obj.insert(key.to_string(), json!(path));
        }
    }
    v
}

fn run_clip_outcome(args: &[String]) -> ActionOutcome {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let op = args.first().map(String::as_str).unwrap_or("").to_string();
    match run_sibling("obs-clip", &refs) {
        Ok((true, text)) => {
            let trimmed = text.trim();
            match serde_json::from_str::<Value>(trimmed) {
                Ok(v) => {
                    let v = with_clip_outputs(v);
                    let detail = clip_detail(&op, &v);
                    ActionOutcome::ok_data(detail, v)
                }
                Err(_) => {
                    let detail = if trimmed.is_empty() || looks_like_json_detail(trimmed) {
                        format!("{op} done")
                    } else {
                        trimmed.lines().next().unwrap_or("").trim().to_string()
                    };
                    ActionOutcome::ok_data(detail, with_clip_outputs(json!({"stdout": text})))
                }
            }
        }
        Ok((false, text)) => ActionOutcome::Failed(failure_detail(&text, "obs-clip failed")),
        Err(e) => ActionOutcome::Failed(e),
    }
}

fn dispatch_action(state: &AppState, v: &Value) -> ActionOutcome {
    let action = v.get("action").and_then(|x| x.as_str()).unwrap_or("");
    let s = |key: &str| -> Option<String> {
        match v.get(key) {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        }
    };
    match action {
        "record" => {
            let mode = s("mode").unwrap_or_else(|| "toggle".into());
            let demo = demo_dnd_enabled(v);
            let force = parse_bool_flag(v, "force");
            let max_minutes = match parse_max_minutes(v.get("max_minutes")) {
                Ok(m) => m,
                Err(e) => return ActionOutcome::BadRequest(e),
            };
            match state
                .ws
                .with_ws(|ws| record_action_with_force(ws, &mode, force))
            {
                Ok(mut val) => {
                    let ok = val.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);
                    if !ok {
                        return failed_from_value(&val);
                    }
                    let act = val
                        .get("action")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    if let Some(add) = demo_dnd_apply(demo, &act) {
                        mako_dnd(add);
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("demo_dnd".into(), json!(add));
                        }
                    }
                    if act == "StopRecord" {
                        set_auto_stop_deadline(state, None);
                    } else if act == "StartRecord" {
                        if let Some(minutes) = max_minutes {
                            arm_auto_stop(state, minutes);
                            if let Some(obj) = val.as_object_mut() {
                                obj.insert("auto_stop_minutes".into(), json!(minutes));
                            }
                        }
                    }
                    let detail = record_detail(&mode, &val);
                    ActionOutcome::ok_data(detail, val)
                }
                Err(e) => ActionOutcome::Failed(e),
            }
        }
        "replay" => {
            let raw = s("mode")
                .or_else(|| s("action"))
                .or_else(|| s("arg"))
                .unwrap_or_else(|| "save".into());
            let mode = match parse_replay_mode(Some(&raw)) {
                Ok(m) => m,
                Err(e) => return ActionOutcome::BadRequest(e),
            };
            match state.ws.with_ws(|ws| replay_action_with(ws, &mode)) {
                Ok(val) => {
                    let ok = val.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);
                    if ok {
                        let detail = replay_detail(&mode, &val);
                        ActionOutcome::ok_data(detail, val)
                    } else {
                        failed_from_value(&val)
                    }
                }
                Err(e) => ActionOutcome::Failed(e),
            }
        }
        "pause" => match state.ws.with_ws(|ws| {
            let was_paused = obs_req(ws, "GetRecordStatus", json!({}))
                .ok()
                .and_then(|st| {
                    st.pointer("/responseData/outputPaused")
                        .and_then(|x| x.as_bool())
                });
            record_action_with_force(ws, "pause", false).map(|val| (was_paused, val))
        }) {
            Ok((was_paused, val)) => ok_outcome(val, |val| pause_detail(was_paused, val)),
            Err(e) => ActionOutcome::Failed(e),
        },
        "cover" => {
            let raw = s("mode")
                .or_else(|| s("arg"))
                .unwrap_or_else(|| "toggle".into());
            let mode = match parse_cover_mode(Some(&raw)) {
                Ok(m) => m,
                Err(e) => return ActionOutcome::BadRequest(e),
            };
            let pause = parse_bool_flag(v, "pause");
            match state.ws.with_ws(|ws| cover_action_with(ws, &mode, pause)) {
                Ok(val) => ok_outcome(val, cover_detail),
                Err(e) => ActionOutcome::Failed(e),
            }
        }
        "scene" => match s("name").filter(|n| !n.trim().is_empty()) {
            Some(name) => {
                let name = name.trim().to_string();
                outcome_from_value(
                    "scene",
                    v,
                    state
                        .ws
                        .with_ws(|ws| scene_action_with(ws, Some(name.as_str()))),
                )
            }
            None => ActionOutcome::BadRequest("scene requires a non-empty `name`".into()),
        },
        "source_toggle" => match parse_source_toggle(v) {
            Ok(t) => match state.ws.with_ws(|ws| {
                let scene = current_scene_name(ws)?;
                let items = scene_sources(ws, &scene)?;
                let (listed_name, current) =
                    find_scene_source(&items, t.item_id).ok_or_else(|| {
                        format!("scene item {} not found in scene {scene}", t.item_id)
                    })?;
                let target = t.enabled.unwrap_or(!current);
                let name = t
                    .name
                    .clone()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or(listed_name);
                let mut val = set_source_enabled(ws, &scene, t.item_id, target)?;
                let detail = format!("{} {name}", if target { "Shown" } else { "Hidden" });
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("scene".into(), json!(scene));
                    obj.insert("name".into(), json!(name));
                    obj.insert("enabled".into(), json!(target));
                    obj.insert("detail".into(), json!(detail));
                }
                Ok(val)
            }) {
                Ok(val) => {
                    let ok = val.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);
                    if ok {
                        let detail = source_toggle_detail(&val);
                        ActionOutcome::ok_data(detail, val)
                    } else {
                        failed_from_value(&val)
                    }
                }
                Err(e) => ActionOutcome::Failed(e),
            },
            Err(e) => ActionOutcome::BadRequest(e),
        },
        "chapter" => match s("label").filter(|l| !l.trim().is_empty()) {
            Some(label) => {
                let label = label.trim().to_string();
                outcome_from_value(
                    "chapter",
                    v,
                    state
                        .ws
                        .with_ws(|ws| chapter_action_with(ws, label.as_str())),
                )
            }
            None => ActionOutcome::BadRequest("chapter requires a non-empty `label`".into()),
        },
        "mute" => match s("input").filter(|n| !n.trim().is_empty()) {
            Some(input) => {
                let muted = match parse_mute_flag(v) {
                    Ok(m) => m,
                    Err(e) => return ActionOutcome::BadRequest(e),
                };
                let input = input.trim().to_string();
                outcome_from_value(
                    "mute",
                    v,
                    state
                        .ws
                        .with_ws(|ws| toggle_input_mute(ws, input.as_str(), muted)),
                )
            }
            None => ActionOutcome::BadRequest("mute requires a non-empty `input`".into()),
        },
        "repair" => {
            // Capture/restart the portal once BEFORE connecting, then pass the
            // same outcome into the receipt (no double-check => accurate flag).
            let portal = repair_portal(true);
            match state
                .ws
                .with_ws(|ws| repair_session_with_portal(ws, &portal))
            {
                Ok(val) => ok_outcome(val, repair_detail),
                Err(e) => {
                    if is_transport_error(&e) || e.contains("obs-websocket connect failed") {
                        ActionOutcome::Failed(repair_offline_message(portal.restarted).into())
                    } else {
                        ActionOutcome::Failed(e)
                    }
                }
            }
        }
        "props" => outcome_from_value("props", v, open_capture_properties(None)),
        "open" => outcome_from_value("open", v, window_open()),
        "close" => outcome_from_value("close", v, window_close()),
        "move" => outcome_from_value("move", v, window_move()),
        "size" => {
            let preset = s("preset").unwrap_or_else(|| "medium".into());
            if !matches!(
                preset.as_str(),
                "small" | "medium" | "large" | "full" | "+" | "-"
            ) {
                return ActionOutcome::BadRequest(format!("unknown size preset {preset:?}"));
            }
            outcome_from_value("size", v, resize_obs_window(&preset, false))
        }
        "zoom" => {
            let arg = s("arg").unwrap_or_else(|| "+".into());
            // zoom_obs_font() uses the live theme override (no recording guard
            // and no restart) and only falls back to the recording-guarded
            // FontScale + OBS restart path when AutoReload/theme is missing.
            match zoom_obs_font(&arg) {
                Ok(msg) => {
                    let data = json!({"ok": true, "action": "zoom", "detail": msg});
                    let detail = zoom_detail(&msg, &data);
                    ActionOutcome::ok_data(detail, data)
                }
                Err(e) => ActionOutcome::Failed(e),
            }
        }
        "clip" => {
            let args = match clip_action_args(v) {
                Ok(a) => a,
                Err(e) => return ActionOutcome::BadRequest(e),
            };
            let op = args.first().cloned().unwrap_or_default();
            let path = args.get(1).cloned().unwrap_or_default();
            begin_clip(state, &op, &path);
            let outcome = run_clip_outcome(&args);
            end_clip(state);
            outcome
        }
        "open_path" => match s("path").filter(|p| !p.trim().is_empty()) {
            Some(path) => match open_path_action(path.trim()) {
                Ok(val) => {
                    let detail = open_path_detail(&val);
                    ActionOutcome::ok_data(detail, val)
                }
                Err(e) => ActionOutcome::BadRequest(e),
            },
            None => ActionOutcome::BadRequest("open_path requires a non-empty `path`".into()),
        },
        "copy_path" => match s("path").filter(|p| !p.trim().is_empty()) {
            Some(path) => match copy_path_action(path.trim()) {
                Ok(val) => {
                    let detail =
                        explicit_detail(&val).unwrap_or_else(|| "Copied to clipboard".into());
                    ActionOutcome::ok_data(detail, val)
                }
                Err(e) => ActionOutcome::BadRequest(e),
            },
            None => ActionOutcome::BadRequest("copy_path requires a non-empty `path`".into()),
        },
        "apply_profile" => {
            let preset = s("preset").unwrap_or_default();
            let dry_run = parse_bool_flag(v, "dry_run");
            match apply_profile(preset.trim(), dry_run) {
                Ok(val) => {
                    let detail = apply_profile_detail(&val);
                    ActionOutcome::ok_data(detail, val)
                }
                Err(e) => ActionOutcome::Failed(e),
            }
        }
        "open_folder" => outcome_from_value("open_folder", v, open_videos_folder()),
        "" => ActionOutcome::BadRequest("missing action".into()),
        other => ActionOutcome::BadRequest(format!("unknown action: {other}")),
    }
}

fn main() {
    configure_webkit_env();
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            get_state,
            get_preview_data_url,
            get_image_data_url,
            get_chapters_md,
            get_clips,
            run_action
        ])
        .run(tauri::generate_context!())
        .expect("error while running obs-studio-hud");
}

#[cfg(test)]
mod tests {
    use super::*;
    use obs_rust_cli::{demo_dnd_step, dnd_action, parse_demo_bool, truthy_value};

    #[test]
    fn action_response_shapes_match_hud_contract() {
        let ok = action_response(ActionOutcome::ok_data(
            "done",
            json!({"ok": true, "action": "demo"}),
        ));
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["detail"], "done");
        assert_eq!(ok["data"]["action"], "demo");
        assert!(ok.get("error").is_none());

        let plain = action_response(ActionOutcome::Ok {
            detail: "done".into(),
            data: None,
        });
        assert_eq!(plain["ok"], true);
        assert_eq!(plain["detail"], "done");
        assert!(plain.get("data").is_none());

        let bad = action_response(ActionOutcome::BadRequest("bad payload".into()));
        assert_eq!(bad["ok"], false);
        assert_eq!(bad["detail"], "");
        assert_eq!(bad["error"], "bad payload");

        let failed = action_response(ActionOutcome::Failed("ws closed".into()));
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["detail"], "");
        assert_eq!(failed["error"], "ws closed");
    }

    #[test]
    fn offline_state_serializes_full_hud_schema() {
        let v = state_snapshot_offline(true, Some(57.5));
        assert_eq!(v["reachable"], false);
        assert!(v["ws_address"].as_str().is_some_and(|s| s.contains(':')));
        assert_eq!(v["portal_stale"], true);
        assert_eq!(v["tctl_c"], 57.5);
        assert!(v["font_scale"].is_i64());
        assert!(v["record"].is_object());
        assert!(v["stream"].is_object());
        assert!(v["replay"].is_object());
        assert!(v["stats"].is_object());
        assert_eq!(v["current_scene"], "");
        assert_eq!(v["scenes"].as_array().map(Vec::len), Some(0));
        for key in ["name", "width", "height"] {
            assert!(v["capture"].get(key).is_some(), "capture missing {key}");
        }
        assert_eq!(v["capture"]["width"], 0.0);
        assert_eq!(v["capture"]["height"], 0.0);

        let none = state_snapshot_offline(false, None);
        assert_eq!(none["tctl_c"], Value::Null);
        assert_eq!(none["portal_stale"], false);
    }

    #[test]
    fn state_snapshot_carries_whisper_ready_flag() {
        let v = attach_status_telemetry(
            state_snapshot_offline(false, None),
            Vec::new(),
            None,
            "",
            "none",
            true,
        );
        assert_eq!(v["whisper_ready"], true);
        assert!(
            v["whisper_ready"].is_boolean(),
            "whisper_ready must be bool"
        );
        // The rest of the HUD schema is preserved.
        assert_eq!(v["reachable"], false);
        assert!(v["record"].is_object());
        assert!(v["capture"].is_object());
    }

    #[test]
    fn state_snapshot_carries_audio_and_disk_telemetry() {
        let offline = attach_status_telemetry(
            state_snapshot_offline(false, None),
            Vec::new(),
            Some(42.5),
            "",
            "none",
            false,
        );
        assert_eq!(offline["audio"], json!([]));
        assert_eq!(offline["disk_free_gb"], 42.5);
        assert_eq!(offline["disk_low"], false);
        assert_eq!(offline["whisper_ready"], false);

        let audio = vec![json!({
            "name": "Mic/Aux",
            "kind": "pulse_input_capture",
            "muted": true
        })];
        let with_mic = attach_status_telemetry(
            state_snapshot_offline(false, None),
            audio,
            Some(9.9),
            "",
            "none",
            false,
        );
        assert_eq!(with_mic["audio"][0]["name"], "Mic/Aux");
        assert_eq!(with_mic["audio"][0]["kind"], "pulse_input_capture");
        assert_eq!(with_mic["audio"][0]["muted"], true);
        assert_eq!(with_mic["disk_free_gb"], 9.9);
        assert_eq!(with_mic["disk_low"], true);

        let unknown = attach_status_telemetry(
            state_snapshot_offline(true, None),
            Vec::new(),
            None,
            "",
            "none",
            false,
        );
        assert_eq!(unknown["disk_free_gb"], Value::Null);
        assert_eq!(unknown["disk_low"], false);
    }

    #[test]
    fn mute_action_validates_payload_without_touching_obs() {
        let state = AppState::default();
        let bad = |payload: Value, needle: &str| match dispatch_action(&state, &payload) {
            ActionOutcome::BadRequest(e) => {
                assert!(e.contains(needle), "expected {needle:?} in {e:?}");
            }
            _ => panic!("expected bad request for {payload}"),
        };
        bad(json!({"action": "mute"}), "mute requires");
        bad(json!({"action": "mute", "input": "  "}), "mute requires");
        bad(
            json!({"action": "mute", "input": "Mic/Aux", "muted": {"bad": 1}}),
            "must be a boolean",
        );

        assert_eq!(parse_mute_flag(&json!({})).unwrap(), None);
        assert_eq!(parse_mute_flag(&json!({"muted": null})).unwrap(), None);
        assert_eq!(
            parse_mute_flag(&json!({"muted": true})).unwrap(),
            Some(true)
        );
        assert_eq!(
            parse_mute_flag(&json!({"muted": "false"})).unwrap(),
            Some(false)
        );
        assert_eq!(parse_mute_flag(&json!({"muted": 1})).unwrap(), Some(true));
        assert_eq!(parse_mute_flag(&json!({"muted": 0})).unwrap(), Some(false));
    }

    #[test]
    fn preview_data_url_is_png_base64_or_empty() {
        assert_eq!(preview_data_url(b"foo"), "data:image/png;base64,Zm9v");
        assert_eq!(
            preview_data_url(&[0x89, b'P', b'N', b'G']),
            "data:image/png;base64,iVBORw=="
        );
    }

    #[test]
    fn ipc_payload_validation_rejects_bad_actions_without_touching_obs() {
        let state = AppState::default();
        let bad = |payload: Value, needle: &str| match dispatch_action(&state, &payload) {
            ActionOutcome::BadRequest(e) => {
                assert!(e.contains(needle), "expected {needle:?} in {e:?}");
            }
            _ => panic!("expected bad request for {payload}"),
        };
        bad(json!({"action": "scene"}), "scene requires");
        bad(json!({"action": "scene", "name": "  "}), "scene requires");
        bad(json!({"action": "chapter"}), "chapter requires");
        bad(
            json!({"action": "chapter", "label": ""}),
            "chapter requires",
        );
        bad(
            json!({"action": "size", "preset": "huge"}),
            "unknown size preset",
        );
        bad(
            json!({"action": "clip", "op": "nope", "path": "a.mkv"}),
            "unknown clip op",
        );
        bad(json!({"action": "clip", "op": "probe"}), "requires `path`");
        bad(
            json!({"action": "clip", "op": "blur", "path": "a.mkv"}),
            "region",
        );
        bad(
            json!({"action": "clip", "op": "trim", "path": "a.mkv"}),
            "start",
        );
        bad(
            json!({"action": "clip", "op": "autocut"}),
            "requires `path`",
        );
        bad(json!({"action": ""}), "missing action");
        bad(json!({"action": "nope"}), "unknown action");
        bad(json!({}), "missing action");
    }

    #[test]
    fn clip_payloads_route_to_shared_clip_action_args() {
        let state = AppState::default();
        assert_eq!(
            clip_action_args(&json!({"action": "clip", "op": "list"})).unwrap(),
            vec!["list"]
        );
        assert_eq!(
            clip_action_args(&json!({"action": "clip", "op": "bundle", "path": "clip.mkv"}))
                .unwrap(),
            vec!["bundle", "clip.mkv"]
        );
        // Validation paths of the top-level dispatcher never touch OBS.
        match dispatch_action(&state, &json!({"action": "clip", "op": "bundle"})) {
            ActionOutcome::BadRequest(e) => assert!(e.contains("requires `path`")),
            _ => panic!("expected bad request"),
        }
    }

    #[test]
    fn demo_flag_parsing_and_dnd_transitions() {
        assert!(truthy_value("true"));
        assert!(truthy_value(" 1 "));
        assert!(truthy_value("YES"));
        assert!(truthy_value("on"));
        assert!(!truthy_value("false"));
        assert!(!truthy_value("0"));
        assert!(!truthy_value(""));

        assert!(parse_demo_bool(Some(&json!(true))));
        assert!(!parse_demo_bool(Some(&json!(false))));
        assert!(parse_demo_bool(Some(&json!("true"))));
        assert!(parse_demo_bool(Some(&json!("1"))));
        assert!(!parse_demo_bool(Some(&json!("no"))));
        assert!(parse_demo_bool(Some(&json!(1))));
        assert!(!parse_demo_bool(Some(&json!(0))));
        assert!(!parse_demo_bool(None));

        assert_eq!(dnd_action("StartRecord"), Some(true));
        assert_eq!(dnd_action("StopRecord"), Some(false));
        assert_eq!(dnd_action("ToggleRecordPause"), None);
        assert_eq!(dnd_action(""), None);

        assert!(parse_demo_bool(
            json!({"action": "record", "mode": "toggle", "demo": true}).get("demo")
        ));
        assert!(parse_demo_bool(
            json!({"action": "record", "mode": "start", "demo": "true"}).get("demo")
        ));
        assert!(!parse_demo_bool(
            json!({"action": "record", "mode": "stop", "demo": false}).get("demo")
        ));
        assert!(!parse_demo_bool(
            json!({"action": "record", "mode": "toggle"}).get("demo")
        ));
    }

    #[test]
    fn env_cache_ttl_is_five_seconds() {
        assert_eq!(ENV_CACHE_TTL, Duration::from_secs(5));
        assert!(cache_fresh(Duration::from_millis(0)));
        assert!(cache_fresh(Duration::from_millis(4999)));
        assert!(!cache_fresh(Duration::from_secs(5)));
        assert!(!cache_fresh(Duration::from_secs(30)));
    }

    #[test]
    fn env_cache_carries_whisper_ready_in_five_second_telemetry() {
        let state = AppState::default();
        {
            let mut guard = state.env.lock().unwrap();
            *guard = Some(EnvCache {
                at: Instant::now(),
                telemetry: EnvTelemetry {
                    tctl_c: Some(51.0),
                    portal_stale: false,
                    disk_free_gb: Some(123.4),
                    profile: "HUD_Game".into(),
                    encoder: "hevc_ffmpeg_vaapi_tex".into(),
                    profile_preset: "vaapi-hevc".into(),
                    whisper_ready: true,
                    dnd_supported: true,
                    dnd_active: false,
                    record_dir: Some("/home/user/Videos/OBS-Rust".into()),
                    record_dir_ok: true,
                },
            });
        }
        let tel = env_cache(&state);
        assert!(tel.whisper_ready);
        assert_eq!(tel.profile, "HUD_Game");
        assert_eq!(tel.disk_free_gb, Some(123.4));
        assert!(tel.dnd_supported);
        assert!(!tel.dnd_active);
        assert!(tel.record_dir_ok);
    }

    #[test]
    fn state_extras_carry_dnd_and_record_dir_telemetry() {
        let snap = with_hud_dnd_and_record(
            with_hud_state_extras(state_snapshot_offline(false, None), Vec::new(), None),
            true,
            true,
            Some("/home/user/Videos/OBS-Rust".into()),
            true,
        );
        assert_eq!(snap["dnd_supported"], true);
        assert_eq!(snap["dnd_active"], true);
        assert_eq!(snap["record_dir"], "/home/user/Videos/OBS-Rust");
        assert_eq!(snap["record_dir_ok"], true);

        let none = with_hud_dnd_and_record(json!({}), false, false, None, false);
        assert_eq!(none["dnd_supported"], false);
        assert_eq!(none["dnd_active"], false);
        assert_eq!(none["record_dir"], Value::Null);
        assert_eq!(none["record_dir_ok"], false);
    }

    #[test]
    fn dmabuf_workaround_only_on_wayland_without_override() {
        assert!(needs_dmabuf_workaround(Some("wayland-1"), None));
        assert!(!needs_dmabuf_workaround(None, None));
        assert!(!needs_dmabuf_workaround(Some(""), None));
        assert!(!needs_dmabuf_workaround(Some("wayland-1"), Some("1")));
        assert!(!needs_dmabuf_workaround(Some("wayland-1"), Some("0")));
    }

    #[test]
    fn record_stop_detail_includes_take_qa_and_gif_is_copyable() {
        let stop = json!({
            "ok": true,
            "action": "StopRecord",
            "qa": {
                "duration_ms": 10_250,
                "skipped_frames": 0,
                "total_frames": 615,
                "render_lag_pct": 0.0,
                "tctl_c": 48.6
            }
        });
        let want =
            "Recording stopped · 10.2s · 0/615 frames skipped · 0.00% render lag · Tctl 48.6°C";
        assert_eq!(record_detail("toggle", &stop), want);
        assert_eq!(record_detail("stop", &stop), want);
        // Start receipts never grow a QA suffix.
        assert_eq!(
            record_detail("start", &json!({"ok": true, "action": "StartRecord"})),
            "Recording started"
        );
        // Explicit detail still wins.
        assert_eq!(
            record_detail("stop", &json!({"action": "StopRecord", "detail": "Custom"})),
            "Custom"
        );
        // Stop without a qa block falls back to the plain string.
        assert_eq!(
            record_detail("toggle", &json!({"ok": true, "action": "StopRecord"})),
            "Recording toggled"
        );
        // GIF outputs are allowed on the last-output bar (open/copy).
        assert!(OPEN_PATH_EXTS.contains(&"gif"));
    }

    #[test]
    fn human_detail_strings_cover_every_action() {
        let details = [
            record_detail("start", &json!({"ok": true, "action": "StartRecord"})),
            record_detail("stop", &json!({"ok": true, "action": "StopRecord"})),
            record_detail("toggle", &json!({"ok": true, "action": "StartRecord"})),
            pause_detail(Some(false), &json!({"ok": true, "action": "pause"})),
            pause_detail(Some(true), &json!({"ok": true, "action": "pause"})),
            pause_detail(None, &json!({"ok": true, "action": "pause"})),
            action_detail(
                "scene",
                &json!({"action": "scene", "name": "Game"}),
                &json!({"ok": true, "scene": "Game"}),
            ),
            action_detail(
                "chapter",
                &json!({"action": "chapter", "label": "Retake"}),
                &json!({"ok": true, "chapter": "Retake"}),
            ),
            mute_detail(
                "Mic/Aux",
                &json!({"ok": true, "action": "SetInputMute", "input": "Mic/Aux", "muted": true}),
            ),
            mute_detail(
                "Mic/Aux",
                &json!({"ok": true, "action": "SetInputMute", "input": "Mic/Aux", "muted": false}),
            ),
            mute_detail(
                "Mic/Aux",
                &json!({"ok": true, "action": "ToggleInputMute", "input": "Mic/Aux"}),
            ),
            action_detail(
                "size",
                &json!({"action": "size", "preset": "large"}),
                &json!({"ok": true, "preset": "large", "width": 1689, "height": 885}),
            ),
            action_detail(
                "move",
                &json!({"action": "move"}),
                &json!({"ok": true, "detail": "moved to DP-2 (ws 3) at 10,20"}),
            ),
            action_detail(
                "open",
                &json!({"action": "open"}),
                &json!({"ok": true, "detail": "obs-open: launched (unit)"}),
            ),
            action_detail(
                "close",
                &json!({"action": "close"}),
                &json!({"ok": true, "detail": "obs-close: closed 0x1"}),
            ),
            action_detail(
                "zoom",
                &json!({"action": "zoom", "arg": "+"}),
                &json!({"ok": true, "action": "zoom", "detail": "OBS font scale 10 -> 11 (110%)"}),
            ),
            action_detail(
                "open_folder",
                &json!({"action": "open_folder"}),
                &json!({"ok": true, "detail": "opened /videos"}),
            ),
            action_detail(
                "repair",
                &json!({"action": "repair"}),
                &json!({"ok": true, "portal_restarted": true}),
            ),
            action_detail(
                "props",
                &json!({"action": "props"}),
                &json!({"ok": true, "input": "Screen Capture DP-1"}),
            ),
            clip_detail(
                "bundle",
                &json!({"ok": true, "web_mp4": "/videos/clip-web.mp4"}),
            ),
            clip_detail(
                "web",
                &json!({"ok": true, "output": "/videos/clip-web.mp4"}),
            ),
            clip_detail(
                "autocut",
                &json!({"ok": true, "output": null, "message": "no RETAKE chapters; nothing to cut"}),
            ),
            clip_detail("list", &json!({"dir": "/videos", "clips": [{}, {}]})),
            clip_detail("probe", &json!({"streams": []})),
        ];
        for d in &details {
            let t = d.trim();
            assert!(!t.is_empty(), "detail must not be empty");
            assert!(!t.starts_with('{'), "detail must not be raw JSON: {d}");
            assert!(!t.starts_with('['), "detail must not be raw JSON: {d}");
        }
        let expected = [
            "Recording started",
            "Recording stopped",
            "Recording toggled",
            "Recording paused",
            "Recording resumed",
            "Pause toggled",
            "Switched scene to Game",
            "Added chapter: Retake",
            "Muted Mic/Aux",
            "Unmuted Mic/Aux",
            "Toggled mute: Mic/Aux",
            "Resized OBS to large (1689x885)",
            "moved to DP-2 (ws 3) at 10,20",
            "obs-open: launched (unit)",
            "obs-close: closed 0x1",
            "OBS font scale 10 -> 11 (110%)",
            "opened /videos",
            "Portal reconnected; session repaired",
            "Opened properties for Screen Capture DP-1",
            "Bundle ready (clip-web.mp4)",
            "Exported clip-web.mp4",
            "no RETAKE chapters; nothing to cut",
            "Listed 2 clip(s)",
            "Probe complete",
        ];
        assert_eq!(details.len(), expected.len());
        for (i, (got, want)) in details.iter().zip(expected.iter()).enumerate() {
            assert_eq!(got, want, "detail mismatch at index {i}");
        }

        // Explicit human detail wins; raw JSON detail is ignored.
        assert_eq!(
            record_detail("start", &json!({"detail": "Custom message"})),
            "Custom message"
        );
        assert_eq!(
            record_detail("start", &json!({"detail": "{\"raw\":true}"})),
            "Recording started"
        );
        assert_eq!(
            pause_detail(Some(false), &json!({"detail": "Resumed from hotkey"})),
            "Resumed from hotkey"
        );
    }

    #[test]
    fn outcome_from_value_keeps_data_and_human_detail() {
        let out = outcome_from_value(
            "scene",
            &json!({"action": "scene", "name": "Game"}),
            Ok(json!({"ok": true, "scene": "Game"})),
        );
        let resp = action_response(out);
        assert_eq!(resp["ok"], true);
        assert_eq!(resp["detail"], "Switched scene to Game");
        assert_eq!(resp["data"]["scene"], "Game");

        let fail = action_response(outcome_from_value(
            "scene",
            &json!({"action": "scene", "name": "Game"}),
            Ok(json!({"ok": false, "requestStatus": {"result": false, "code": 600}})),
        ));
        assert_eq!(fail["ok"], false);
        assert!(fail["error"]
            .as_str()
            .unwrap_or("")
            .contains("request failed"));
    }

    #[test]
    fn demo_dnd_active_uses_marker_and_never_clobbers_user_dnd() {
        let _state = AppState::default();
        let root = std::env::temp_dir().join(format!("obs-hud-dnd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let marker = root.join("demo-dnd.active");

        // No marker: stop is a no-op (user-enabled DND untouched).
        assert_eq!(
            obs_rust_cli::demo_dnd_apply_in(&marker, false, "StopRecord"),
            None
        );
        // Demo start creates marker + enables DND.
        assert_eq!(
            obs_rust_cli::demo_dnd_apply_in(&marker, true, "StartRecord"),
            Some(true)
        );
        assert!(obs_rust_cli::demo_dnd_marker_exists_in(&marker));
        // User unchecks demo mid-recording: stop still restores because marker exists.
        assert_eq!(
            obs_rust_cli::demo_dnd_apply_in(&marker, false, "StopRecord"),
            Some(false)
        );
        assert!(!obs_rust_cli::demo_dnd_marker_exists_in(&marker));

        let step = demo_dnd_step(true, true, "StartRecord");
        assert_eq!(step.dnd, Some(true));
        let step = demo_dnd_step(true, false, "StopRecord");
        assert_eq!(step.dnd, Some(false));
        let step = demo_dnd_step(false, false, "StopRecord");
        assert_eq!(step.dnd, None);
        assert_eq!(demo_dnd_step(false, false, "ToggleRecordPause").dnd, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn repair_detail_and_offline_messages_are_human() {
        assert_eq!(
            repair_detail(&json!({"ok": true, "portal_restarted": true})),
            "Portal reconnected; session repaired"
        );
        assert_eq!(
            repair_detail(&json!({
                "ok": true,
                "portal_restarted": false,
                "opened_properties": true,
                "capture_source": "Screen Capture DP-1"
            })),
            "Session repaired; picker reopened for Screen Capture DP-1"
        );
        assert_eq!(repair_detail(&json!({"ok": true})), "Session repaired");
        assert_eq!(
            repair_offline_message(false),
            "OBS is not running — click LAUNCH OBS first"
        );
        assert_eq!(
            repair_offline_message(true),
            "Portal reconnected; click LAUNCH OBS to pick your display"
        );
    }

    #[test]
    fn state_snapshot_carries_profile_and_encoder_telemetry() {
        let v = attach_status_telemetry(
            state_snapshot_offline(false, None),
            Vec::new(),
            None,
            "HUD_Game",
            "hevc_ffmpeg_vaapi_tex",
            false,
        );
        assert_eq!(v["profile"], "HUD_Game");
        assert_eq!(v["encoder"], "hevc_ffmpeg_vaapi_tex");
        assert_eq!(v["reachable"], false);

        let none = attach_status_telemetry(
            state_snapshot_offline(false, None),
            Vec::new(),
            None,
            "HUD_Game",
            "none",
            false,
        );
        assert_eq!(none["encoder"], "none");
        let x264 = attach_status_telemetry(
            state_snapshot_offline(true, Some(55.0)),
            Vec::new(),
            None,
            "",
            "obs_x264",
            false,
        );
        assert_eq!(x264["profile"], "");
        assert_eq!(x264["encoder"], "obs_x264");
    }

    #[test]
    fn clip_failure_detail_extracts_json_errors() {
        assert_eq!(
            failure_detail("{\"ok\":false,\"error\":\"no such file\"}", "fallback"),
            "no such file"
        );
        assert_eq!(
            failure_detail("{\"ok\":false,\"error\":\"{\\\"raw\\\":1}\"}", "fallback"),
            "fallback"
        );
        assert_eq!(
            failure_detail("ffmpeg exited 1: oops", "fallback"),
            "ffmpeg exited 1: oops"
        );
        assert_eq!(failure_detail("   ", "fallback"), "fallback");
    }

    fn temp_videos(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("obs-hud-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let videos = root.join("OBS-Rust");
        std::fs::create_dir_all(&videos).unwrap();
        (root, videos)
    }

    #[test]
    fn image_data_url_confines_to_videos_dir_and_encodes_mime() {
        let (root, videos) = temp_videos("image");
        std::fs::write(videos.join("sheet.png"), b"foo").unwrap();
        std::fs::write(videos.join("frame.JPG"), [0x89, b'P', b'N', b'G']).unwrap();
        std::fs::write(videos.join("poster.webp"), b"webp").unwrap();
        std::fs::write(videos.join("notes.txt"), b"nope").unwrap();
        std::fs::write(root.join("outside.png"), b"out").unwrap();

        // Valid images inside the videos dir become data URLs with the right MIME.
        let png =
            image_data_url_in(&videos, &videos.join("sheet.png").display().to_string()).unwrap();
        assert_eq!(png, "data:image/png;base64,Zm9v");
        let jpg =
            image_data_url_in(&videos, &videos.join("frame.JPG").display().to_string()).unwrap();
        assert_eq!(jpg, "data:image/jpeg;base64,iVBORw==");
        let webp =
            image_data_url_in(&videos, &videos.join("poster.webp").display().to_string()).unwrap();
        assert_eq!(webp, "data:image/webp;base64,d2VicA==");

        assert_eq!(image_mime_for(Path::new("/v/a.jpeg")), "image/jpeg");
        assert_eq!(image_mime_for(Path::new("/v/a.PNG")), "image/png");
        assert_eq!(image_mime_for(Path::new("/v/a.webp")), "image/webp");
        assert_eq!(
            image_mime_for(Path::new("/v/a")),
            "application/octet-stream"
        );

        // Outside the videos dir, `..` traversal and `/etc/passwd` are rejected.
        let err = image_data_url_in(&videos, &root.join("outside.png").display().to_string())
            .unwrap_err();
        assert!(err.contains("outside videos dir"), "{err}");
        let trav = format!("{}/../outside.png", videos.display());
        let err = image_data_url_in(&videos, &trav).unwrap_err();
        assert!(err.contains("outside videos dir"), "{err}");
        let err = image_data_url_in(&videos, "/etc/passwd").unwrap_err();
        assert!(err.contains("outside videos dir"), "{err}");

        // Disallowed extension and missing file are rejected.
        let err = image_data_url_in(&videos, &videos.join("notes.txt").display().to_string())
            .unwrap_err();
        assert!(err.contains("extension not allowed"), "{err}");
        let err = image_data_url_in(&videos, &videos.join("missing.png").display().to_string())
            .unwrap_err();
        assert!(err.contains("file not found"), "{err}");

        // A symlink inside the videos dir that escapes it is rejected too.
        #[cfg(unix)]
        {
            let link = videos.join("link.png");
            std::os::unix::fs::symlink(root.join("outside.png"), &link).unwrap();
            let err = image_data_url_in(&videos, &link.display().to_string()).unwrap_err();
            assert!(err.contains("outside videos dir"), "{err}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn image_data_url_rejects_files_over_twelve_mib() {
        let (root, videos) = temp_videos("big");
        let big = videos.join("huge.png");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(IMAGE_MAX_BYTES + 1).unwrap();
        drop(f);
        let err = image_data_url_from_file(&big).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        assert!(err.contains("max 12 MiB"), "{err}");
        assert_eq!(IMAGE_MAX_BYTES, 12 * 1024 * 1024);
        // The same cap applies through the confined entry point.
        let err = image_data_url_in(&videos, &big.display().to_string()).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        // A small image still encodes.
        std::fs::write(videos.join("ok.png"), b"x").unwrap();
        assert!(image_data_url_in(&videos, &videos.join("ok.png").display().to_string()).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_path_validates_and_opens_only_confined_files() {
        let (root, videos) = temp_videos("open");
        for name in [
            "clip.mp4",
            "sheet.png",
            "chapters.md",
            "subs.srt",
            "manifest.json",
        ] {
            std::fs::write(videos.join(name), b"x").unwrap();
        }
        std::fs::write(videos.join("notes.txt"), b"x").unwrap();
        std::fs::write(root.join("escape.mp4"), b"x").unwrap();

        // Allowed files pass the guard and reach the (test) detached opener.
        let val = open_path_in(
            &videos,
            &videos.join("sheet.png").display().to_string(),
            "true",
        )
        .unwrap();
        assert_eq!(val["ok"], true);
        assert_eq!(val["action"], "open_path");
        assert_eq!(val["name"], "sheet.png");
        assert_eq!(val["detail"], "Opened sheet.png");
        assert_eq!(
            val["path"],
            std::fs::canonicalize(videos.join("sheet.png"))
                .unwrap()
                .display()
                .to_string()
        );
        for name in ["clip.mp4", "chapters.md", "subs.srt", "manifest.json"] {
            assert!(
                open_path_in(&videos, &videos.join(name).display().to_string(), "true").is_ok(),
                "{name} should be openable"
            );
        }

        // Outside paths, `..` traversal, symlink escapes and disallowed or
        // missing extensions are rejected before any opener runs.
        let err = open_path_in(
            &videos,
            &root.join("escape.mp4").display().to_string(),
            "true",
        )
        .unwrap_err();
        assert!(err.contains("outside videos dir"), "{err}");
        let trav = format!("{}/../escape.mp4", videos.display());
        assert!(open_path_in(&videos, &trav, "true")
            .unwrap_err()
            .contains("outside videos dir"));
        assert!(open_path_in(&videos, "/etc/passwd", "true")
            .unwrap_err()
            .contains("outside videos dir"));
        let err = open_path_in(
            &videos,
            &videos.join("notes.txt").display().to_string(),
            "true",
        )
        .unwrap_err();
        assert!(err.contains("extension not allowed"), "{err}");
        assert!(open_path_in(
            &videos,
            &videos.join("missing.mp4").display().to_string(),
            "true"
        )
        .unwrap_err()
        .contains("file not found"));
        #[cfg(unix)]
        {
            let link = videos.join("link.mp4");
            std::os::unix::fs::symlink(root.join("escape.mp4"), &link).unwrap();
            let err = open_path_in(&videos, &link.display().to_string(), "true").unwrap_err();
            assert!(err.contains("outside videos dir"), "{err}");
        }
        let _ = std::fs::remove_dir_all(&root);

        // Dispatch validation never reaches the desktop.
        let state = AppState::default();
        let bad = |payload: Value, needle: &str| match dispatch_action(&state, &payload) {
            ActionOutcome::BadRequest(e) => {
                assert!(e.contains(needle), "expected {needle:?} in {e:?}");
            }
            _ => panic!("expected bad request for {payload}"),
        };
        bad(json!({"action": "open_path"}), "open_path requires");
        bad(
            json!({"action": "open_path", "path": "  "}),
            "open_path requires",
        );
        bad(
            json!({"action": "open_path", "path": "/etc/passwd"}),
            "videos dir",
        );

        assert_eq!(
            open_path_detail(&json!({"path": "/videos/clip.mp4"})),
            "Opened clip.mp4"
        );
        assert_eq!(
            open_path_detail(&json!({"path": "/videos/clip.mp4", "detail": "Opened clip.mp4"})),
            "Opened clip.mp4"
        );
        assert_eq!(open_path_detail(&json!({"path": ""})), "Opened file");
        assert_eq!(
            action_detail(
                "open_path",
                &json!({"action": "open_path", "path": "/v/clip.mp4"}),
                &json!({"name": "clip.mp4", "path": "/v/clip.mp4"})
            ),
            "Opened clip.mp4"
        );
    }

    #[test]
    fn clip_outputs_are_extracted_into_data() {
        let bundle = with_clip_outputs(json!({
            "ok": true,
            "op": "bundle",
            "input": "/v/clip.mkv",
            "web_mp4": "/v/clip-web.mp4",
            "sheet_png": "/v/clip-sheet.png",
            "chapters_md": "/v/clip-chapters.md",
            "probe": {"duration_s": 12.5}
        }));
        assert_eq!(bundle["sheet_png"], "/v/clip-sheet.png");
        assert_eq!(bundle["web_mp4"], "/v/clip-web.mp4");
        assert_eq!(bundle["chapters_md"], "/v/clip-chapters.md");
        assert_eq!(bundle["output"], Value::Null);
        assert_eq!(bundle["input"], "/v/clip.mkv");
        assert_eq!(bundle["probe"]["duration_s"], 12.5);

        // Single-output ops carry `output`; absent artifacts are explicit nulls.
        let web = with_clip_outputs(json!({"ok": true, "op": "web", "output": "/v/clip-web.mp4"}));
        assert_eq!(web["output"], "/v/clip-web.mp4");
        assert_eq!(web["sheet_png"], Value::Null);
        for key in ["output", "sheet_png", "web_mp4", "chapters_md"] {
            assert!(web.get(key).is_some(), "data missing {key}");
        }

        // Null / blank values normalise to null.
        let blank = with_clip_outputs(
            json!({"ok": true, "op": "autocut", "output": null, "web_mp4": "  "}),
        );
        assert_eq!(blank["output"], Value::Null);
        assert_eq!(blank["web_mp4"], Value::Null);
        assert_eq!(blank["sheet_png"], Value::Null);

        // Non-object payloads pass through unchanged.
        assert_eq!(with_clip_outputs(json!("raw")), json!("raw"));
    }

    #[test]
    fn apply_profile_action_validates_and_reports_detail() {
        let state = AppState::default();
        // Unknown presets fail before any config file is touched.
        match dispatch_action(
            &state,
            &json!({"action": "apply_profile", "preset": "bogus"}),
        ) {
            ActionOutcome::Failed(e) => assert!(e.contains("unknown preset"), "{e}"),
            _ => panic!("expected failure for unknown preset"),
        }
        assert!(parse_bool_flag(&json!({"dry_run": true}), "dry_run"));
        assert!(parse_bool_flag(&json!({"dry_run": "1"}), "dry_run"));
        assert!(parse_bool_flag(&json!({"dry_run": 1}), "dry_run"));
        assert!(!parse_bool_flag(&json!({"dry_run": false}), "dry_run"));
        assert!(!parse_bool_flag(&json!({}), "dry_run"));

        assert_eq!(
            apply_profile_detail(
                &json!({"ok": true, "dry_run": true, "preset": "vaapi-hevc", "updated_files": ["a", "b"]})
            ),
            "Dry run: vaapi-hevc would update 2 file(s)"
        );
        assert_eq!(
            apply_profile_detail(
                &json!({"ok": true, "dry_run": false, "preset": "nvenc", "updated_files": ["a", "b", "c"]})
            ),
            "Applied encoder preset nvenc (3 file(s))"
        );
        assert_eq!(
            apply_profile_detail(
                &json!({"ok": true, "dry_run": true, "preset": "x264-1440", "updated_files": ["a"]})
            ),
            "Dry run: x264-1440 would update 1 file(s)"
        );
        assert_eq!(
            apply_profile_detail(
                &json!({"ok": true, "dry_run": false, "preset": "vaapi-hevc", "updated_files": []})
            ),
            "Encoder preset vaapi-hevc already applied"
        );
        assert_eq!(
            apply_profile_detail(&json!({"ok": true})),
            "Encoder preset encoder already applied"
        );
        assert_eq!(
            action_detail(
                "apply_profile",
                &json!({"action": "apply_profile", "preset": "nvenc", "dry_run": true}),
                &json!({"ok": true, "dry_run": true, "preset": "nvenc", "updated_files": []})
            ),
            "Dry run: nvenc would update 0 file(s)"
        );
    }

    #[test]
    fn state_includes_sources_and_auto_stop_remaining() {
        let offline = with_hud_state_extras(
            attach_status_telemetry(
                state_snapshot_offline(false, None),
                Vec::new(),
                None,
                "",
                "none",
                false,
            ),
            Vec::new(),
            None,
        );
        assert_eq!(offline["sources"], json!([]));
        assert_eq!(offline["auto_stop_remaining_s"], Value::Null);

        let sources = vec![
            json!({"id": 3, "name": "Display", "enabled": true}),
            json!({"id": 7, "name": "Webcam", "enabled": false}),
        ];
        let active = with_hud_state_extras(
            attach_status_telemetry(
                state_snapshot_offline(true, Some(60.0)),
                Vec::new(),
                Some(50.0),
                "HUD_Game",
                "hevc_ffmpeg_vaapi_tex",
                true,
            ),
            sources.clone(),
            Some(1800),
        );
        assert_eq!(active["sources"], json!(sources));
        assert_eq!(active["sources"][1]["id"], 7);
        assert_eq!(active["sources"][1]["enabled"], false);
        assert_eq!(active["auto_stop_remaining_s"], 1800);
        assert_eq!(active["reachable"], false);
        assert!(active["record"].is_object());
    }

    #[test]
    fn source_toggle_payload_validation_and_human_detail() {
        assert_eq!(
            parse_source_toggle(&json!({"item_id": 3})).unwrap(),
            SourceToggle {
                item_id: 3,
                name: None,
                enabled: None
            }
        );
        assert_eq!(
            parse_source_toggle(&json!({"item_id": "7", "name": " Webcam ", "enabled": "off"}))
                .unwrap(),
            SourceToggle {
                item_id: 7,
                name: Some("Webcam".into()),
                enabled: Some(false)
            }
        );
        assert_eq!(
            parse_source_toggle(&json!({"item_id": 1, "enabled": true}))
                .unwrap()
                .enabled,
            Some(true)
        );
        assert_eq!(
            parse_source_toggle(&json!({"item_id": 1, "enabled": 0}))
                .unwrap()
                .enabled,
            Some(false)
        );

        let state = AppState::default();
        let bad = |payload: Value, needle: &str| match dispatch_action(&state, &payload) {
            ActionOutcome::BadRequest(e) => {
                assert!(e.contains(needle), "expected {needle:?} in {e:?}");
            }
            _ => panic!("expected bad request for {payload}"),
        };
        bad(json!({"action": "source_toggle"}), "item_id");
        bad(
            json!({"action": "source_toggle", "item_id": "nope"}),
            "item_id",
        );
        bad(json!({"action": "source_toggle", "item_id": -1}), "item_id");
        bad(
            json!({"action": "source_toggle", "item_id": 3.5}),
            "item_id",
        );
        bad(
            json!({"action": "source_toggle", "item_id": 3, "enabled": {"bad": 1}}),
            "must be a boolean",
        );

        // Human detail + structured data for shown/hidden toggles.
        assert_eq!(
            source_toggle_detail(&json!({"name": "Webcam", "enabled": true})),
            "Shown Webcam"
        );
        assert_eq!(
            source_toggle_detail(&json!({"name": "Webcam", "enabled": false})),
            "Hidden Webcam"
        );
        assert_eq!(
            source_toggle_detail(&json!({"name": "Webcam", "enabled": true, "detail": "Custom"})),
            "Custom"
        );
        assert_eq!(
            action_detail(
                "source_toggle",
                &json!({"action": "source_toggle", "item_id": 7}),
                &json!({"ok": true, "name": "Webcam", "enabled": false})
            ),
            "Hidden Webcam"
        );
        let out = outcome_from_value(
            "source_toggle",
            &json!({"action": "source_toggle", "item_id": 7, "name": "Webcam", "enabled": true}),
            Ok(json!({
                "ok": true,
                "action": "SetSceneItemEnabled",
                "name": "Webcam",
                "enabled": true,
                "detail": "Shown Webcam"
            })),
        );
        let resp = action_response(out);
        assert_eq!(resp["ok"], true);
        assert_eq!(resp["detail"], "Shown Webcam");
        assert_eq!(resp["data"]["action"], "SetSceneItemEnabled");
        assert_eq!(resp["data"]["enabled"], true);
    }

    #[test]
    fn record_action_validates_max_minutes_before_touching_obs() {
        let state = AppState::default();
        for (payload, needle) in [
            (
                json!({"action": "record", "mode": "start", "max_minutes": 481}),
                "exceeds",
            ),
            (
                json!({"action": "record", "mode": "start", "max_minutes": -5}),
                "non-negative",
            ),
            (
                json!({"action": "record", "mode": "start", "max_minutes": "abc"}),
                "non-negative",
            ),
            (
                json!({"action": "record", "mode": "start", "max_minutes": {"bad": 1}}),
                "non-negative",
            ),
        ] {
            match dispatch_action(&state, &payload) {
                ActionOutcome::BadRequest(e) => {
                    assert!(e.contains(needle), "expected {needle:?} in {e:?}");
                }
                _ => panic!("expected bad request for {payload}"),
            }
        }
    }

    #[test]
    fn auto_stop_deadline_arms_counts_down_and_clears() {
        let state = AppState::default();
        let t0 = Instant::now();
        assert_eq!(auto_stop_deadline(&state), None);

        let deadline = arm_auto_stop_at(&state, 30, t0);
        assert_eq!(deadline, t0 + Duration::from_secs(1800));
        assert_eq!(auto_stop_deadline(&state), Some(deadline));
        assert_eq!(
            remaining_auto_stop_s(auto_stop_deadline(&state), t0),
            Some(1800)
        );
        assert_eq!(
            remaining_auto_stop_s(auto_stop_deadline(&state), t0 + Duration::from_secs(1799)),
            Some(1)
        );
        assert_eq!(
            remaining_auto_stop_s(
                auto_stop_deadline(&state),
                deadline + Duration::from_secs(1)
            ),
            Some(0)
        );

        // A stale deadline (re-armed) does not clear the newer one.
        let newer = arm_auto_stop_at(&state, 60, t0);
        assert_ne!(newer, deadline);
        clear_auto_stop_if(&state, deadline);
        assert_eq!(auto_stop_deadline(&state), Some(newer));
        clear_auto_stop_if(&state, newer);
        assert_eq!(auto_stop_deadline(&state), None);

        // Manual clear (manual stop / get_state outputActive=false path).
        arm_auto_stop_at(&state, 15, t0);
        set_auto_stop_deadline(&state, None);
        assert_eq!(auto_stop_deadline(&state), None);
        assert_eq!(remaining_auto_stop_s(auto_stop_deadline(&state), t0), None);
    }

    #[test]
    fn chapters_md_ipc_confines_to_videos_dir_and_returns_text() {
        let (root, videos) = temp_videos("chapters");
        let md = "# Chapters\n\n- 00:00 Intro\n- 00:12 Demo\n";
        let file = videos.join("clip-chapters.md");
        std::fs::write(&file, md).unwrap();
        std::fs::write(videos.join("notes.txt"), "nope").unwrap();
        std::fs::write(root.join("escape.md"), "# escape\n").unwrap();

        // A chapters.md inside videos_dir is returned verbatim for the <pre>.
        assert_eq!(
            chapters_md_text_in(&videos, &file.display().to_string()).unwrap(),
            md
        );

        // Outside paths, `..` traversal, disallowed extensions and missing
        // files are rejected before anything is read.
        let err = chapters_md_text_in(&videos, &root.join("escape.md").display().to_string())
            .unwrap_err();
        assert!(err.contains("outside videos dir"), "{err}");
        let trav = format!("{}/../escape.md", videos.display());
        assert!(chapters_md_text_in(&videos, &trav)
            .unwrap_err()
            .contains("outside videos dir"));
        let err = chapters_md_text_in(&videos, &videos.join("notes.txt").display().to_string())
            .unwrap_err();
        assert!(err.contains("extension not allowed"), "{err}");
        let err = chapters_md_text_in(&videos, &videos.join("missing.md").display().to_string())
            .unwrap_err();
        assert!(err.contains("file not found"), "{err}");

        // Non-UTF-8 markdown is rejected with a readable error.
        let bad = videos.join("bad.md");
        std::fs::write(&bad, [0xff, 0xfe, 0x00]).unwrap();
        let err = chapters_md_text_in(&videos, &bad.display().to_string()).unwrap_err();
        assert!(err.contains("not valid UTF-8"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn chapters_md_ipc_caps_file_size() {
        let (root, videos) = temp_videos("chaptersbig");
        let big = videos.join("big.md");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(CHAPTERS_MAX_BYTES + 1).unwrap();
        drop(f);
        let err = chapters_md_from_file(&big).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        assert!(err.contains("max 256 KiB"), "{err}");
        assert_eq!(CHAPTERS_MAX_BYTES, 256 * 1024);

        // Exactly at the cap is still accepted.
        let ok = videos.join("ok.md");
        std::fs::write(&ok, vec![b'a'; CHAPTERS_MAX_BYTES as usize]).unwrap();
        assert_eq!(
            chapters_md_text_in(&videos, &ok.display().to_string())
                .unwrap()
                .len(),
            CHAPTERS_MAX_BYTES as usize
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clip_progress_tracks_inflight_clip_without_obs() {
        let state = AppState::default();
        let inactive = clip_progress_from(None, Instant::now());
        assert_eq!(
            inactive,
            json!({"active": false, "op": "", "path": "", "elapsed_s": 0})
        );
        assert_eq!(clip_progress_now(&state)["active"], false);

        let now = Instant::now();
        let activity = ClipActivity {
            op: "bundle".into(),
            path: "/videos/clip.mkv".into(),
            started: now.checked_sub(Duration::from_secs(12)).unwrap(),
        };
        let snap = clip_progress_from(Some(&activity), now);
        assert_eq!(snap["active"], true);
        assert_eq!(snap["op"], "bundle");
        assert_eq!(snap["path"], "/videos/clip.mkv");
        assert_eq!(snap["elapsed_s"], 12);

        begin_clip(&state, "bundle", "/videos/clip.mkv");
        let live = clip_progress_now(&state);
        assert_eq!(live["active"], true);
        assert_eq!(live["op"], "bundle");
        assert_eq!(live["path"], "/videos/clip.mkv");
        assert!(live["elapsed_s"].as_u64().is_some());
        end_clip(&state);
        assert_eq!(clip_progress_now(&state)["active"], false);

        // get_state attaches the field without disturbing the shared schema.
        let with = attach_clip_progress(state_snapshot_offline(false, None), live);
        assert_eq!(with["clip_progress"]["op"], "bundle");
        assert_eq!(with["reachable"], false);
        assert!(with["record"].is_object());
    }

    #[test]
    fn replay_detail_and_action_validation_match_hud_contract() {
        let saved = json!({
            "ok": true,
            "action": "SaveReplayBuffer",
            "saved_path": "/home/user/Videos/OBS-Rust/Replay 2027-01-02 09-00-00.mkv"
        });
        assert_eq!(
            replay_detail("save", &saved),
            "Saved replay Replay 2027-01-02 09-00-00.mkv"
        );
        assert_eq!(
            replay_detail("", &saved),
            "Saved replay Replay 2027-01-02 09-00-00.mkv"
        );
        assert_eq!(
            replay_detail("save", &json!({"ok": true, "saved_path": null})),
            "Replay save requested"
        );
        assert_eq!(
            replay_detail("start", &json!({"ok": true})),
            "Replay buffer started"
        );
        assert_eq!(
            replay_detail("stop", &json!({"ok": true})),
            "Replay buffer stopped"
        );
        assert_eq!(
            replay_detail("state", &json!({"outputActive": true})),
            "Replay buffer active"
        );
        assert_eq!(
            replay_detail("state", &json!({"outputActive": false})),
            "Replay buffer off"
        );
        assert_eq!(
            replay_detail("last", &json!({"saved_path": "/v/Replay x.mkv"})),
            "Last replay Replay x.mkv"
        );
        assert_eq!(
            action_detail("replay", &json!({"mode": "save"}), &saved),
            "Saved replay Replay 2027-01-02 09-00-00.mkv"
        );

        // Unknown replay action is rejected before any websocket connect.
        let outcome = dispatch_action(
            &AppState::default(),
            &json!({"action": "replay", "mode": "bogus"}),
        );
        let resp = action_response(outcome);
        assert_eq!(resp["ok"], false);
        assert!(resp["error"]
            .as_str()
            .unwrap()
            .contains("unknown replay action"));
    }

    #[test]
    fn hud_profile_preset_is_attached_to_state() {
        let out = attach_profile_preset(
            json!({"profile": "HUD_Game", "encoder": "obs_x264"}),
            "x264-1080",
        );
        assert_eq!(out["profile"], "HUD_Game");
        assert_eq!(out["profile_preset"], "x264-1080");
        let desktop = attach_profile_preset(
            json!({"profile": "HUD_Game", "encoder": "obs_x264"}),
            "x264-1440",
        );
        assert_eq!(desktop["profile_preset"], "x264-1440");
        let empty = attach_profile_preset(json!({}), "");
        assert_eq!(empty["profile_preset"], "");
    }

    #[test]
    fn hud_zoom_live_and_fix_encoder_decision() {
        let html = include_str!("../../studio/index.html");
        // State contract + wiring: HUD consumes profile_preset and uses live zoom.
        assert!(html.contains("profile_preset"));
        assert!(html.contains("btnFixEncoder"));
        assert!(html.contains("FIX ENCODER"));
        assert!(!html.contains("FIX VAAPI"));
        assert!(html.contains("Change OBS text scale (live, no restart)"));
        assert!(html.contains("function zoomControlState(st)"));
        assert!(html.contains("function fixEncoderDecision(st)"));
        assert!(html.contains("function replaySaveDecision(st)"));
        assert!(html.contains("id=\"btnSaveReplay\""));
        assert!(html.contains("SAVE REPLAY"));
        assert!(html.contains("saveReplay()"));
        assert!(html.contains("act('replay',{mode:'save'})"));
        assert!(html.contains("d.replay"));
        assert!(html.contains("d.stream"));
        assert!(!html.contains("offline||rec"));
        let start = html.find("/* HUD_DECISION_START */").unwrap();
        let end = html.find("/* HUD_DECISION_END */").unwrap();
        assert!(start < end);
        let block = &html[start..end];
        // FIX ENCODER's missing/none default is x264-1080, matching DEFAULT_PROFILE_PRESET.
        assert_eq!(obs_rust_cli::DEFAULT_PROFILE_PRESET, "x264-1080");
        assert!(block.contains("preset:'x264-1080'"));
        assert!(!block.contains("preset:'vaapi-hevc'"));
        let js = format!(
            r#"
{block}
const assert = require('assert');
function eq(actual, expected, msg) {{ assert.deepStrictEqual(actual, expected, msg); }}
// Zoom stays enabled whenever OBS is reachable — recording no longer disables it.
eq(zoomControlState({{reachable:true, recording:true}}), {{disabled:false, title:'Change OBS text scale (live, no restart)'}});
eq(zoomControlState({{reachable:true, recording:false}}), {{disabled:false, title:'Change OBS text scale (live, no restart)'}});
eq(zoomControlState({{reachable:false, recording:false}}), {{disabled:true, title:'Launch OBS first'}});
// FIX ENCODER: missing/none encoder -> default preset (x264-1080).
let d = fixEncoderDecision({{reachable:true, encoder:''}});
eq(d.hidden, false); eq(d.preset, 'x264-1080'); eq(d.title.includes('x264'), true);
d = fixEncoderDecision({{reachable:true, encoder:'none'}});
eq(d.hidden, false); eq(d.preset, 'x264-1080');
// obs_x264 already matching x264-1080 -> hidden (intentional gameplay config).
d = fixEncoderDecision({{reachable:true, encoder:'obs_x264', profilePreset:'x264-1080'}});
eq(d.hidden, true); eq(d.preset, '');
// obs_x264 already matching x264-1440 -> hidden (intentional desktop/demo config).
d = fixEncoderDecision({{reachable:true, encoder:'obs_x264', profilePreset:'x264-1440'}});
eq(d.hidden, true); eq(d.preset, '');
// obs_x264 not matching x264-1080 -> apply x264-1080, never VAAPI.
d = fixEncoderDecision({{reachable:true, encoder:'obs_x264', profilePreset:''}});
eq(d.hidden, false); eq(d.preset, 'x264-1080');
// Legacy backend without profile_preset -> hide for obs_x264 (safe).
d = fixEncoderDecision({{reachable:true, encoder:'obs_x264', profilePreset:null}});
eq(d.hidden, true);
// Healthy hardware encoder -> hidden.
d = fixEncoderDecision({{reachable:true, encoder:'hevc_ffmpeg_vaapi_tex', profilePreset:'vaapi-hevc'}});
eq(d.hidden, true);
// SAVE REPLAY: enabled only when reachable and the replay buffer is active.
let rp = replaySaveDecision({{reachable:false, replay:{{outputActive:true}}}});
eq(rp.disabled, true); eq(rp.title, 'Launch OBS first');
rp = replaySaveDecision({{reachable:true}});
eq(rp.disabled, true); eq(rp.title.includes('Replay buffer is off'), true);
rp = replaySaveDecision({{reachable:true, replay:{{outputActive:false}}}});
eq(rp.disabled, true); eq(rp.title.includes('obs-ws replay start'), true);
rp = replaySaveDecision({{reachable:true, replay:{{outputActive:true}}}});
eq(rp.disabled, false); eq(rp.title.includes('Save the replay buffer clip'), true);
console.log('hud decision ok');
"#
        );
        match std::process::Command::new("node")
            .arg("-e")
            .arg(&js)
            .output()
        {
            Ok(out) => {
                assert!(
                    out.status.success(),
                    "HUD decision JS tests failed:\nstdout: {}\nstderr: {}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                assert!(String::from_utf8_lossy(&out.stdout).contains("hud decision ok"));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Node-less environments still get the static wiring assertions above.
            }
            Err(e) => panic!("failed to run node: {e}"),
        }
    }

    #[test]
    fn hud_index_matches_ipc_command_schema_and_viewer_contract() {
        let html = include_str!("../../studio/index.html");
        for cmd in HUD_IPC_COMMANDS {
            assert!(
                html.contains(&format!("requireIpc()('{cmd}'")),
                "studio/index.html never invokes {cmd}"
            );
        }
        // Every HUD invoke site names a command registered in generate_handler!.
        for (idx, _) in html.match_indices("requireIpc()('") {
            let rest = &html[idx + "requireIpc()('".len()..];
            let name = rest.split('\'').next().unwrap_or("");
            assert!(
                HUD_IPC_COMMANDS.contains(&name),
                "studio/index.html invokes unregistered IPC command {name:?}"
            );
        }
        // Chapters viewer: <pre> content is set with textContent only.
        assert!(html.contains("id=\"chaptersPanel\""));
        assert!(html.contains("id=\"chaptersText\""));
        assert!(html.contains("pre.textContent="));
        assert!(!html.contains("chaptersText.innerHTML"));
        // Clip-row busy state for long bundles.
        assert!(html.contains("clipping…"));
        assert!(html.contains("function clipBusyText("));
        assert!(html.contains("function setClipRowBusy("));
        assert!(html.contains("function applyClipProgress("));
        assert!(html.contains("clip_progress"));

        // generate_handler! stays in lockstep with HUD_IPC_COMMANDS.
        let src = include_str!("main.rs");
        let start = src.find("generate_handler![").unwrap();
        let end = src[start..].find(']').unwrap() + start;
        let handler = &src[start..end];
        for cmd in HUD_IPC_COMMANDS {
            assert!(handler.contains(cmd), "generate_handler! missing {cmd}");
        }
    }

    #[test]
    fn cover_state_and_details_shape_match_hud_contract() {
        let snap = with_cover_state(
            json!({"reachable": true}),
            json!({"ok": true, "covered": true, "scene": "Cover", "muted": ["Mic/Aux", "Desktop Audio"]}),
        );
        assert_eq!(snap["covered"], true);
        assert_eq!(snap["cover"]["scene"], "Cover");
        assert_eq!(snap["reachable"], true);

        let off = with_cover_state(
            json!({"reachable": true}),
            json!({"ok": true, "covered": false}),
        );
        assert_eq!(off["covered"], false);
        assert_eq!(off["cover"]["covered"], false);

        assert_eq!(
            cover_detail(
                &json!({"ok": true, "covered": true, "scene": "Cover", "muted": ["Mic/Aux", "Desktop Audio"]})
            ),
            "Cover on (Cover, 2 input(s) muted)"
        );
        assert_eq!(
            cover_detail(&json!({"ok": true, "covered": false, "restored_scene": "Game"})),
            "Cover off (restored Game)"
        );
        assert_eq!(
            cover_detail(&json!({"ok": true, "covered": false, "noop": true})),
            "Cover off"
        );
        assert_eq!(
            action_detail(
                "cover",
                &json!({"action": "cover", "mode": "toggle"}),
                &json!({"ok": true, "covered": true, "scene": "Cover", "muted": ["Mic/Aux"]})
            ),
            "Cover on (Cover, 1 input(s) muted)"
        );
    }

    #[test]
    fn cover_ipc_rejects_bad_mode_and_hud_has_cover_toggle() {
        let state = AppState::default();
        match dispatch_action(&state, &json!({"action": "cover", "mode": "bogus"})) {
            ActionOutcome::BadRequest(e) => assert!(e.contains("unknown cover action"), "{e}"),
            _ => panic!("expected bad request for bogus cover mode"),
        }
        let html = include_str!("../../studio/index.html");
        assert!(html.contains("id=\"btnCover\""));
        assert!(html.contains("function toggleCover("));
        assert!(html.contains("act('cover'"));
        assert!(html.contains("lastState.covered"));
        assert!(html.contains("btnCover.textContent=on?'■ COVER ON':'■ COVER'"));
    }
}
