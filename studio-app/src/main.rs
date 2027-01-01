//! obs-studio-hud — standalone Tauri v2 desktop Studio HUD for OBS-Studio-Rust.
//!
//! Loads the shared `studio/index.html` HUD and serves it entirely in-process:
//! no local HTTP server, no listening TCP ports. The HUD detects
//! `window.__TAURI__.core.invoke` and calls these four commands:
//!
//!   get_state             -> {reachable, ws_address, portal_stale, tctl_c, font_scale,
//!                             record, stats, current_scene, scenes, capture, audio,
//!                             disk_free_gb, disk_low, whisper_ready}
//!   get_preview_data_url  -> "data:image/png;base64,..." (empty string when offline/0x0)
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
use obs_rust_cli::{
    audio_inputs, base64, chapter_action_with, clip_action_args, demo_dnd_enabled, disk_free_gb,
    disk_low, ensure_portal_fresh, grab_preview_png, is_transport_error, list_clips, mako_dnd,
    obs_req, open_capture_properties, open_videos_folder, portal_status, profile_encoder_telemetry,
    record_action_with, repair_offline_message, repair_session_with, resize_obs_window,
    run_sibling, scene_action_with, state_snapshot_offline, state_snapshot_with_env, tctl_c,
    toggle_input_mute, truthy_value, update_demo_dnd_state, whisper_ready, window_close,
    window_move, window_open, zoom_blocked_while_recording, zoom_obs_font, WsPool,
};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::State;

const ENV_CACHE_TTL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
struct EnvTelemetry {
    tctl_c: Option<f64>,
    portal_stale: bool,
    disk_free_gb: Option<f64>,
    profile: String,
    encoder: String,
}

struct EnvCache {
    at: Instant,
    telemetry: EnvTelemetry,
}

/// Managed app state: one shared persistent obs-websocket pool + env cache +
/// Demo Safe Mode DND arming flag.
/// `Arc`-backed so commands can clone it into `spawn_blocking` closures.
#[derive(Default, Clone)]
struct AppState {
    ws: Arc<WsPool>,
    env: Arc<Mutex<Option<EnvCache>>>,
    demo_dnd_active: Arc<AtomicBool>,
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
/// portal staleness, disk space and the active OBS profile/encoder.
fn read_env_telemetry() -> EnvTelemetry {
    let portal = portal_status();
    let (profile, encoder) = profile_encoder_telemetry();
    EnvTelemetry {
        tctl_c: tctl_c(),
        portal_stale: portal.stale(),
        disk_free_gb: disk_free_gb(),
        profile,
        encoder,
    }
}

/// 5-second-cached telemetry (`tctl_c`, `portal_stale`, `disk_free_gb`,
/// `profile`, `encoder`) so HUD polling triggers zero extra I/O per request
/// inside the TTL.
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

/// Attach the captions readiness flag to a state snapshot payload.
fn with_whisper_ready(mut snapshot: Value) -> Value {
    if let Some(obj) = snapshot.as_object_mut() {
        obj.insert("whisper_ready".into(), json!(whisper_ready()));
    }
    snapshot
}

/// Attach the audio mixer array (`[{name, kind, muted}]`, empty when offline).
fn with_audio(mut snapshot: Value, audio: Vec<Value>) -> Value {
    if let Some(obj) = snapshot.as_object_mut() {
        obj.insert("audio".into(), json!(audio));
    }
    snapshot
}

/// Attach cached disk-space telemetry (`disk_free_gb`, `disk_low`) to a snapshot.
fn with_disk_status(mut snapshot: Value, disk_free_gb: Option<f64>) -> Value {
    if let Some(obj) = snapshot.as_object_mut() {
        obj.insert("disk_free_gb".into(), json!(disk_free_gb));
        obj.insert("disk_low".into(), json!(disk_low(disk_free_gb)));
    }
    snapshot
}

/// Attach the active OBS profile basename and recording encoder telemetry.
fn with_profile_encoder(mut snapshot: Value, profile: &str, encoder: &str) -> Value {
    if let Some(obj) = snapshot.as_object_mut() {
        obj.insert("profile".into(), json!(profile));
        obj.insert("encoder".into(), json!(encoder));
    }
    snapshot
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

/* ---------------- IPC commands (all async, blocking work off the UI thread) ---------------- */

#[tauri::command]
async fn get_state(state: State<'_, AppState>) -> Result<Value, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let tel = env_cache(&state);
        let snapshot = match state.ws.with_ws(|ws| {
            let mut snap = state_snapshot_with_env(ws, tel.portal_stale, tel.tctl_c)?;
            let audio = match audio_inputs(ws) {
                Ok(a) => a,
                Err(e) if is_transport_error(&e) => return Err(e),
                Err(_) => Vec::new(),
            };
            if let Some(obj) = snap.as_object_mut() {
                obj.insert("audio".into(), json!(audio));
            }
            Ok(snap)
        }) {
            Ok(v) => v,
            Err(_) => with_audio(
                state_snapshot_offline(tel.portal_stale, tel.tctl_c),
                Vec::new(),
            ),
        };
        with_profile_encoder(
            with_disk_status(with_whisper_ready(snapshot), tel.disk_free_gb),
            &tel.profile,
            &tel.encoder,
        )
    })
    .await
    .map_err(|e| format!("get_state task failed: {e}"))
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

fn record_detail(mode: &str, v: &Value) -> String {
    if let Some(d) = explicit_detail(v) {
        return d;
    }
    match mode.trim() {
        "start" => "Recording started".into(),
        "stop" => "Recording stopped".into(),
        _ => "Recording toggled".into(),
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
        "scene" => scene_detail(&s("name"), v),
        "chapter" => chapter_detail(&s("label"), v),
        "mute" => mute_detail(&s("input"), v),
        "size" => size_detail(&s("preset"), v),
        "repair" => repair_detail(v),
        "props" => props_detail(v),
        "zoom" => zoom_detail("", v),
        "clip" => clip_detail(&s("op"), v),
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

fn run_clip_outcome(args: &[String]) -> ActionOutcome {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let op = args.first().map(String::as_str).unwrap_or("").to_string();
    match run_sibling("obs-clip", &refs) {
        Ok((true, text)) => {
            let trimmed = text.trim();
            match serde_json::from_str::<Value>(trimmed) {
                Ok(v) => {
                    let detail = clip_detail(&op, &v);
                    ActionOutcome::ok_data(detail, v)
                }
                Err(_) => {
                    let detail = if trimmed.is_empty() || looks_like_json_detail(trimmed) {
                        format!("{op} done")
                    } else {
                        trimmed.lines().next().unwrap_or("").trim().to_string()
                    };
                    ActionOutcome::ok_data(detail, json!({"stdout": text}))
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
            match state.ws.with_ws(|ws| record_action_with(ws, &mode)) {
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
                    let step = update_demo_dnd_state(&state.demo_dnd_active, demo, &act);
                    if let Some(add) = step.dnd {
                        mako_dnd(add);
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("demo_dnd".into(), json!(add));
                        }
                    }
                    let detail = record_detail(&mode, &val);
                    ActionOutcome::ok_data(detail, val)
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
            record_action_with(ws, "pause").map(|val| (was_paused, val))
        }) {
            Ok((was_paused, val)) => ok_outcome(val, |val| pause_detail(was_paused, val)),
            Err(e) => ActionOutcome::Failed(e),
        },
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
            let portal_restarted = ensure_portal_fresh().unwrap_or(false);
            match state.ws.with_ws(|ws| repair_session_with(ws, true)) {
                Ok(val) => ok_outcome(val, repair_detail),
                Err(e) => {
                    if is_transport_error(&e) || e.contains("obs-websocket connect failed") {
                        ActionOutcome::Failed(repair_offline_message(portal_restarted).into())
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
            let recording_active = state
                .ws
                .with_ws(|ws| obs_req(ws, "GetRecordStatus", json!({})))
                .ok()
                .and_then(|st| {
                    st.pointer("/responseData/outputActive")
                        .and_then(|x| x.as_bool())
                })
                .unwrap_or(false);
            if let Err(msg) = zoom_blocked_while_recording(recording_active) {
                return ActionOutcome::Failed(msg);
            }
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
            run_clip_outcome(&args)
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
    use std::sync::atomic::Ordering;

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
        let v = with_whisper_ready(state_snapshot_offline(false, None));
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
        let offline = with_disk_status(
            with_whisper_ready(with_audio(state_snapshot_offline(false, None), Vec::new())),
            Some(42.5),
        );
        assert_eq!(offline["audio"], json!([]));
        assert_eq!(offline["disk_free_gb"], 42.5);
        assert_eq!(offline["disk_low"], false);
        assert!(offline["whisper_ready"].is_boolean());

        let audio = vec![json!({
            "name": "Mic/Aux",
            "kind": "pulse_input_capture",
            "muted": true
        })];
        let with_mic = with_disk_status(
            with_audio(state_snapshot_offline(false, None), audio),
            Some(9.9),
        );
        assert_eq!(with_mic["audio"][0]["name"], "Mic/Aux");
        assert_eq!(with_mic["audio"][0]["kind"], "pulse_input_capture");
        assert_eq!(with_mic["audio"][0]["muted"], true);
        assert_eq!(with_mic["disk_free_gb"], 9.9);
        assert_eq!(with_mic["disk_low"], true);

        let unknown = with_disk_status(state_snapshot_offline(true, None), None);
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
    fn dmabuf_workaround_only_on_wayland_without_override() {
        assert!(needs_dmabuf_workaround(Some("wayland-1"), None));
        assert!(!needs_dmabuf_workaround(None, None));
        assert!(!needs_dmabuf_workaround(Some(""), None));
        assert!(!needs_dmabuf_workaround(Some("wayland-1"), Some("1")));
        assert!(!needs_dmabuf_workaround(Some("wayland-1"), Some("0")));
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
    fn demo_dnd_active_tracks_start_and_clears_on_stop_even_without_demo_flag() {
        let state = AppState::default();
        assert!(!state.demo_dnd_active.load(Ordering::SeqCst));

        let step = update_demo_dnd_state(&state.demo_dnd_active, true, "StartRecord");
        assert_eq!(step.dnd, Some(true));
        assert!(state.demo_dnd_active.load(Ordering::SeqCst));

        // User unchecked DEMO DND mid-recording: stop still restores DND & disarms.
        let step = update_demo_dnd_state(&state.demo_dnd_active, false, "StopRecord");
        assert_eq!(step.dnd, Some(false));
        assert!(!state.demo_dnd_active.load(Ordering::SeqCst));

        // Pause never alters the armed flag.
        let step = update_demo_dnd_state(&state.demo_dnd_active, false, "ToggleRecordPause");
        assert_eq!(step.dnd, None);
        assert!(!state.demo_dnd_active.load(Ordering::SeqCst));
        assert_eq!(demo_dnd_step(false, false, "ToggleRecordPause").dnd, None);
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
        let v = with_profile_encoder(
            state_snapshot_offline(false, None),
            "HUD_Game",
            "hevc_ffmpeg_vaapi_tex",
        );
        assert_eq!(v["profile"], "HUD_Game");
        assert_eq!(v["encoder"], "hevc_ffmpeg_vaapi_tex");
        assert_eq!(v["reachable"], false);

        let none = with_profile_encoder(state_snapshot_offline(false, None), "HUD_Game", "none");
        assert_eq!(none["encoder"], "none");
        let x264 = with_profile_encoder(state_snapshot_offline(true, Some(55.0)), "", "obs_x264");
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
}
