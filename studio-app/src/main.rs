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
    disk_low, grab_preview_png, is_transport_error, list_clips, open_capture_properties,
    open_videos_folder, portal_status, record_action_with_demo, repair_session_with,
    resize_obs_window, run_sibling, scene_action_with, state_snapshot_offline,
    state_snapshot_with_env, tctl_c, toggle_input_mute, truthy_value, whisper_ready, window_close,
    window_move, window_open, zoom_obs_font, WsPool,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::State;

const ENV_CACHE_TTL: Duration = Duration::from_secs(5);

struct EnvCache {
    at: Instant,
    tctl_c: Option<f64>,
    portal_stale: bool,
    disk_free_gb: Option<f64>,
}

/// Managed app state: one shared persistent obs-websocket pool + env cache.
/// `Arc`-backed so commands can clone it into `spawn_blocking` closures.
#[derive(Default, Clone)]
struct AppState {
    ws: Arc<WsPool>,
    env: Arc<Mutex<Option<EnvCache>>>,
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

/// 5-second-cached telemetry (`tctl_c`, `portal_stale`, `disk_free_gb`) so HUD
/// polling triggers zero extra I/O per request inside the TTL.
fn env_cache(state: &AppState) -> (Option<f64>, bool, Option<f64>) {
    let mut guard = state.env.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = guard.as_ref() {
        if cache_fresh(c.at.elapsed()) {
            return (c.tctl_c, c.portal_stale, c.disk_free_gb);
        }
    }
    let portal = portal_status();
    let tctl = tctl_c();
    let disk = disk_free_gb();
    let stale = portal.stale();
    *guard = Some(EnvCache {
        at: Instant::now(),
        tctl_c: tctl,
        portal_stale: stale,
        disk_free_gb: disk,
    });
    (tctl, stale, disk)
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
        let (tctl, stale, disk) = env_cache(&state);
        let snapshot = match state.ws.with_ws(|ws| {
            let mut snap = state_snapshot_with_env(ws, stale, tctl)?;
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
            Err(_) => with_audio(state_snapshot_offline(stale, tctl), Vec::new()),
        };
        with_disk_status(with_whisper_ready(snapshot), disk)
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
    Ok(String),
    BadRequest(String),
    Failed(String),
}

fn action_response(outcome: ActionOutcome) -> Value {
    match outcome {
        ActionOutcome::Ok(detail) => json!({"ok": true, "detail": detail}),
        ActionOutcome::BadRequest(e) => json!({"ok": false, "detail": "", "error": e}),
        ActionOutcome::Failed(e) => json!({"ok": false, "detail": "", "error": e}),
    }
}

fn outcome_from_value(r: Result<Value, String>) -> ActionOutcome {
    match r {
        Ok(v) => {
            let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);
            if ok {
                ActionOutcome::Ok(v.to_string())
            } else {
                let st = v.get("requestStatus").cloned().unwrap_or(Value::Null);
                ActionOutcome::Failed(format!("request failed: {st}"))
            }
        }
        Err(e) => ActionOutcome::Failed(e),
    }
}

fn run_tool_outcome(bin: &str, args: &[&str]) -> ActionOutcome {
    match run_sibling(bin, args) {
        Ok((true, text)) => ActionOutcome::Ok(if text.is_empty() {
            format!("{bin}: ok")
        } else {
            text
        }),
        Ok((false, text)) => ActionOutcome::Failed(if text.is_empty() {
            format!("{bin} failed")
        } else {
            text
        }),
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
            outcome_from_value(
                state
                    .ws
                    .with_ws(|ws| record_action_with_demo(ws, &mode, demo)),
            )
        }
        "pause" => outcome_from_value(
            state
                .ws
                .with_ws(|ws| record_action_with_demo(ws, "pause", false)),
        ),
        "scene" => match s("name").filter(|n| !n.trim().is_empty()) {
            Some(name) => outcome_from_value(
                state
                    .ws
                    .with_ws(|ws| scene_action_with(ws, Some(name.trim()))),
            ),
            None => ActionOutcome::BadRequest("scene requires a non-empty `name`".into()),
        },
        "chapter" => match s("label").filter(|l| !l.trim().is_empty()) {
            Some(label) => {
                outcome_from_value(state.ws.with_ws(|ws| chapter_action_with(ws, label.trim())))
            }
            None => ActionOutcome::BadRequest("chapter requires a non-empty `label`".into()),
        },
        "mute" => match s("input").filter(|n| !n.trim().is_empty()) {
            Some(input) => {
                let muted = match parse_mute_flag(v) {
                    Ok(m) => m,
                    Err(e) => return ActionOutcome::BadRequest(e),
                };
                outcome_from_value(
                    state
                        .ws
                        .with_ws(|ws| toggle_input_mute(ws, input.trim(), muted)),
                )
            }
            None => ActionOutcome::BadRequest("mute requires a non-empty `input`".into()),
        },
        "repair" => match state.ws.with_ws(|ws| repair_session_with(ws, true)) {
            Ok(v) => ActionOutcome::Ok(v.to_string()),
            Err(e) => ActionOutcome::Failed(e),
        },
        "props" => outcome_from_value(open_capture_properties(None)),
        "open" => match window_open() {
            Ok(v) => ActionOutcome::Ok(v.to_string()),
            Err(e) => ActionOutcome::Failed(e),
        },
        "close" => match window_close() {
            Ok(v) => ActionOutcome::Ok(v.to_string()),
            Err(e) => ActionOutcome::Failed(e),
        },
        "move" => match window_move() {
            Ok(v) => ActionOutcome::Ok(v.to_string()),
            Err(e) => ActionOutcome::Failed(e),
        },
        "size" => {
            let preset = s("preset").unwrap_or_else(|| "medium".into());
            if !matches!(
                preset.as_str(),
                "small" | "medium" | "large" | "full" | "+" | "-"
            ) {
                return ActionOutcome::BadRequest(format!("unknown size preset {preset:?}"));
            }
            match resize_obs_window(&preset, false) {
                Ok(v) => ActionOutcome::Ok(v.to_string()),
                Err(e) => ActionOutcome::Failed(e),
            }
        }
        "zoom" => {
            let arg = s("arg").unwrap_or_else(|| "+".into());
            match zoom_obs_font(&arg) {
                Ok(msg) => ActionOutcome::Ok(
                    json!({"ok": true, "action": "zoom", "detail": msg}).to_string(),
                ),
                Err(e) => ActionOutcome::Failed(e),
            }
        }
        "clip" => {
            let args = match clip_action_args(v) {
                Ok(a) => a,
                Err(e) => return ActionOutcome::BadRequest(e),
            };
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            run_tool_outcome("obs-clip", &refs)
        }
        "open_folder" => match open_videos_folder() {
            Ok(v) => ActionOutcome::Ok(v.to_string()),
            Err(e) => ActionOutcome::Failed(e),
        },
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
    use obs_rust_cli::{dnd_action, parse_demo_bool, truthy_value};

    #[test]
    fn action_response_shapes_match_hud_contract() {
        let ok = action_response(ActionOutcome::Ok("done".into()));
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["detail"], "done");
        assert!(ok.get("error").is_none());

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
}
