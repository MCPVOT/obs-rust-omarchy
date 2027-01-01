//! obs-ws — obs-websocket v5 CLI for OBS-Studio-Rust (localhost, auth from plugin config).
//! Usage: obs-ws [info|list|settings [input]|props [input]|toggle-record|start-record|
//!        stop-record|chapter <label>|pause|scene [name]|req <Type> [json]|doctor|
//!        repair|preview [out.png]|mcp [--full]]
//!
//! Every subcommand prints the full JSON response and exits non-zero when the
//! request fails (`requestStatus.result == false`, transport error, bad JSON).
use obs_rust_cli::{
    base64, chapter_action_with, clip_action_args, config_get, config_path, demo_dnd_enabled,
    env_nonempty, expand_tilde, grab_preview_png, hypr_env, hypr_json, ini_get, is_transport_error,
    launcher_path, obs_config_dir, obs_ok as ok, obs_pids, obs_req as req, obs_running, obs_window,
    obs_window_address, obs_ws_addr, obs_ws_config_path, obs_ws_public_config, portal_status,
    record_action_with_demo, repair_session, repair_session_with, resize_obs_window,
    resolve_capture_input, run_sibling, scene_action_with, spawn_hud, state_dir,
    state_snapshot_with, window_close, window_move, window_open, zoom_obs_font, Ws,
};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
}

/// Log the failed request status on stderr; the caller turns it into exit 1.
fn failed(ty: &str, r: &Value) {
    let st = r.get("requestStatus").cloned().unwrap_or(Value::Null);
    eprintln!("obs-ws: {ty} failed: {st}");
}

fn run(ws: &mut Ws, cmd: &str, args: &[String]) -> Result<i32, String> {
    match cmd {
        "toggle-record" => {
            let st = req(ws, "GetRecordStatus", json!({}))?;
            let active = st
                .pointer("/responseData/outputActive")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let (ty, word) = if active {
                ("StopRecord", "stopped")
            } else {
                ("StartRecord", "started")
            };
            let r = req(ws, ty, json!({}))?;
            let path = r
                .pointer("/responseData/outputPath")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let success = ok(&r);
            println!("{word} {} {path}", if success { "ok" } else { "FAILED" });
            if success {
                Ok(0)
            } else {
                failed(ty, &r);
                Ok(1)
            }
        }
        "start-record" | "stop-record" => {
            let ty = if cmd == "start-record" {
                "StartRecord"
            } else {
                "StopRecord"
            };
            let r = req(ws, ty, json!({}))?;
            println!("{}", pretty(&r));
            if ok(&r) {
                Ok(0)
            } else {
                failed(ty, &r);
                Ok(1)
            }
        }
        "info" => {
            let kinds = req(ws, "GetInputKindList", json!({}))?;
            if !ok(&kinds) {
                failed("GetInputKindList", &kinds);
                return Ok(1);
            }
            println!(
                "kinds: {}",
                kinds
                    .pointer("/responseData/inputKinds")
                    .map(|v| v.to_string())
                    .unwrap_or_default()
            );
            let sc = req(ws, "GetSceneList", json!({}))?;
            if !ok(&sc) {
                failed("GetSceneList", &sc);
                return Ok(1);
            }
            let cur = sc
                .pointer("/responseData/currentProgramSceneName")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let scenes: Vec<String> = sc
                .pointer("/responseData/scenes")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|s| {
                            s.get("sceneName")
                                .and_then(|x| x.as_str())
                                .map(String::from)
                        })
                        .collect()
                })
                .unwrap_or_default();
            println!("current: {cur} scenes: {scenes:?}");
            Ok(0)
        }
        "list" => {
            let sc = req(ws, "GetSceneList", json!({}))?;
            if !ok(&sc) {
                failed("GetSceneList", &sc);
                return Ok(1);
            }
            for s in sc
                .pointer("/responseData/scenes")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
            {
                let name = s
                    .get("sceneName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let items = req(ws, "GetSceneItemList", json!({"sceneName": name}))?;
                println!("SCENE {name}");
                for it in items
                    .pointer("/responseData/sceneItems")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default()
                {
                    let sn = it.get("sourceName").and_then(|x| x.as_str()).unwrap_or("");
                    let id = it.get("sceneItemId").and_then(|x| x.as_i64()).unwrap_or(0);
                    let t = it.get("sceneItemTransform").cloned().unwrap_or(Value::Null);
                    let n = |k: &str| t.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                    println!(
                        "  {sn} item={id} w={} h={} x={} y={} scale={}",
                        n("width"),
                        n("height"),
                        n("positionX"),
                        n("positionY"),
                        n("scaleX")
                    );
                }
            }
            Ok(0)
        }
        "settings" => {
            let (name, _) = resolve_capture_input(ws, args.get(2).map(String::as_str))?;
            let r = req(ws, "GetInputSettings", json!({"inputName": name}))?;
            if !ok(&r) {
                failed("GetInputSettings", &r);
                return Ok(1);
            }
            let rd = r.get("responseData").cloned().unwrap_or(Value::Null);
            println!("{}", pretty(&rd));
            Ok(0)
        }
        "props" => {
            let (name, _) = resolve_capture_input(ws, args.get(2).map(String::as_str))?;
            let r = req(ws, "OpenInputPropertiesDialog", json!({"inputName": name}))?;
            println!("{}", pretty(&r));
            if ok(&r) {
                Ok(0)
            } else {
                failed("OpenInputPropertiesDialog", &r);
                Ok(1)
            }
        }
        "preview" => {
            let bytes = grab_preview_png(ws, None, 960, 80)?;
            match args.get(2).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                Some(path) => {
                    let out = expand_tilde(path);
                    if let Some(dir) = out.parent() {
                        if !dir.as_os_str().is_empty() {
                            std::fs::create_dir_all(dir)
                                .map_err(|e| format!("create {}: {e}", dir.display()))?;
                        }
                    }
                    std::fs::write(&out, &bytes)
                        .map_err(|e| format!("write {}: {e}", out.display()))?;
                    println!(
                        "{}",
                        json!({
                            "ok": true,
                            "path": out.display().to_string(),
                            "bytes": bytes.len(),
                            "width": png_dimensions(&bytes).0,
                            "height": png_dimensions(&bytes).1,
                        })
                    );
                }
                None => println!("{}", base64(&bytes)),
            }
            Ok(0)
        }
        "chapter" => {
            let label = match args.get(2).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                Some(l) => l.to_string(),
                None => {
                    eprintln!("usage: obs-ws chapter <label>");
                    return Ok(2);
                }
            };
            let r = chapter_action_with(ws, &label)?;
            println!("{}", pretty(&r));
            if ok(&r) {
                Ok(0)
            } else {
                failed("CreateRecordChapter", &r);
                Ok(1)
            }
        }
        "pause" => {
            let r = req(ws, "ToggleRecordPause", json!({}))?;
            println!("{}", pretty(&r));
            if ok(&r) {
                Ok(0)
            } else {
                failed("ToggleRecordPause", &r);
                Ok(1)
            }
        }
        "scene" => match args.get(2).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            None => {
                let r = req(ws, "GetSceneList", json!({}))?;
                println!("{}", pretty(&r));
                if ok(&r) {
                    Ok(0)
                } else {
                    failed("GetSceneList", &r);
                    Ok(1)
                }
            }
            Some(name) => {
                let r = req(ws, "SetCurrentProgramScene", json!({"sceneName": name}))?;
                println!("{}", pretty(&r));
                if ok(&r) {
                    Ok(0)
                } else {
                    failed("SetCurrentProgramScene", &r);
                    Ok(1)
                }
            }
        },
        "req" => {
            let ty = args.get(2).map(String::as_str).unwrap_or("GetVersion");
            let data: Value = match args.get(3) {
                Some(raw) => match serde_json::from_str(raw) {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("obs-ws: invalid JSON argument: {e}");
                        return Ok(2);
                    }
                },
                None => json!({}),
            };
            let r = req(ws, ty, data)?;
            println!("{}", pretty(&r));
            if ok(&r) {
                Ok(0)
            } else {
                failed(ty, &r);
                Ok(1)
            }
        }
        other => {
            eprintln!("obs-ws: unknown cmd {other}");
            Ok(2)
        }
    }
}

/* ---------------- doctor ---------------- */

fn looks_secret(s: &str) -> bool {
    let l = s.to_lowercase();
    [
        "token",
        "password",
        "passwd",
        "secret",
        "credential",
        "cookie",
        "auth",
        "key",
    ]
    .iter()
    .any(|w| l.contains(w))
}

fn newest_obs_log() -> Option<PathBuf> {
    let rd = std::fs::read_dir(obs_config_dir().join("logs")).ok()?;
    rd.flatten()
        .filter(|e| e.path().is_file())
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("txt"))
        .filter_map(|e| {
            let m = e.metadata().and_then(|m| m.modified()).ok()?;
            Some((m, e.path()))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, p)| p)
}

fn read_head(path: &Path, max: usize) -> String {
    let Ok(f) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = f.take(max as u64).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).to_string()
}

/// Strip the `HH:MM:SS.mmm: ` prefix OBS logs prepend to each line.
fn strip_log_ts(line: &str) -> &str {
    match line.split_once(": ") {
        Some((pre, rest)) if pre.len() <= 14 && pre.contains('.') => rest,
        _ => line,
    }
}

fn profile_dir() -> Option<PathBuf> {
    let ini = std::fs::read_to_string(obs_config_dir().join("user.ini")).unwrap_or_default();
    if let Some(name) = ini_get(&ini, "Basic", "ProfileDir").filter(|s| !s.is_empty()) {
        let p = obs_config_dir().join("basic/profiles").join(&name);
        if p.is_dir() {
            return Some(p);
        }
    }
    let rd = std::fs::read_dir(obs_config_dir().join("basic/profiles")).ok()?;
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs.pop()
}

fn encoders_probe() -> Value {
    let Some(dir) = profile_dir() else {
        return json!({"error": "no OBS profile dir"});
    };
    let basic = std::fs::read_to_string(dir.join("basic.ini")).unwrap_or_default();
    let rec = std::fs::read_to_string(dir.join("recordEncoder.json")).unwrap_or_default();
    json!({
        "profile_dir": dir.display().to_string(),
        "record_encoder": ini_get(&basic, "AdvOut", "RecEncoder")
            .or_else(|| ini_get(&basic, "SimpleOutput", "RecEncoder")),
        "stream_encoder": ini_get(&basic, "AdvOut", "Encoder")
            .or_else(|| ini_get(&basic, "SimpleOutput", "StreamEncoder")),
        "record_format": ini_get(&basic, "AdvOut", "RecFormat2")
            .or_else(|| ini_get(&basic, "SimpleOutput", "RecFormat2")),
        "record_encoder_settings": serde_json::from_str::<Value>(&rec).unwrap_or(Value::Null),
    })
}

fn gpu_probe() -> Value {
    let Some(log) = newest_obs_log() else {
        return json!({"error": "no OBS log yet"});
    };
    let text = read_head(&log, 512 * 1024);
    let mut gpu: Vec<String> = Vec::new();
    let mut vaapi: Vec<String> = Vec::new();
    let mut encoders: Vec<String> = Vec::new();
    let mut in_encoders = false;
    for line in text.lines() {
        let l = strip_log_ts(line).trim();
        if l.contains("Loading up OpenGL on adapter")
            || l.contains("Loading up Vulkan on adapter")
            || l.contains("GPU acceleration:")
        {
            gpu.push(l.to_string());
        }
        if l.contains("FFmpeg VAAPI") && l.contains("supported") {
            vaapi.push(l.to_string());
        }
        if l == "Available Encoders:" {
            in_encoders = true;
            continue;
        }
        if in_encoders {
            if l.contains("Audio Encoders") {
                in_encoders = false;
            } else if let Some(e) = l.strip_prefix("- ") {
                encoders.push(e.trim().to_string());
            }
        }
    }
    let clean =
        |v: Vec<String>| -> Vec<String> { v.into_iter().filter(|l| !looks_secret(l)).collect() };
    json!({
        "log": log.display().to_string(),
        "gpu": clean(gpu),
        "vaapi": clean(vaapi),
        "encoders": clean(encoders),
    })
}

fn capture_probe(ws: &mut Ws, arg: Option<&str>) -> Value {
    let (name, source) = match resolve_capture_input(ws, arg) {
        Ok(v) => v,
        Err(e) => return json!({"error": e}),
    };
    let settings = req(ws, "GetInputSettings", json!({"inputName": name})).unwrap_or(Value::Null);
    let mut public = serde_json::Map::new();
    let mut redacted: Vec<String> = Vec::new();
    if let Some(s) = settings
        .pointer("/responseData/inputSettings")
        .and_then(|v| v.as_object())
    {
        for (k, v) in s {
            if looks_secret(k) {
                redacted.push(k.clone());
            } else {
                public.insert(k.clone(), v.clone());
            }
        }
    }
    let mut items = Vec::new();
    if let Ok(sc) = req(ws, "GetSceneList", json!({})) {
        for s in sc
            .pointer("/responseData/scenes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            let scene = s
                .get("sceneName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if let Ok(list) = req(ws, "GetSceneItemList", json!({"sceneName": scene})) {
                for it in list
                    .pointer("/responseData/sceneItems")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default()
                {
                    if it.get("sourceName").and_then(|v| v.as_str()) != Some(name.as_str()) {
                        continue;
                    }
                    let t = it.get("sceneItemTransform").cloned().unwrap_or(Value::Null);
                    items.push(json!({
                        "scene": scene,
                        "scene_item_id": it.get("sceneItemId"),
                        "width": t.get("width"),
                        "height": t.get("height"),
                        "x": t.get("positionX"),
                        "y": t.get("positionY"),
                        "scale": t.get("scaleX"),
                    }));
                }
            }
        }
    }
    json!({
        "name": name,
        "resolved_from": source,
        "kind": settings.pointer("/responseData/inputKind").and_then(|v| v.as_str()),
        "settings": Value::Object(public),
        "redacted_settings_keys": redacted,
        "scene_items": items,
    })
}

fn hypr_probe() -> Value {
    hypr_env();
    let list = hypr_json(&["-j", "monitors"])
        .as_array()
        .cloned()
        .unwrap_or_default();
    let monitors: Vec<Value> = list
        .iter()
        .map(|m| {
            json!({
                "id": m.get("id"),
                "name": m.get("name"),
                "x": m.get("x"),
                "y": m.get("y"),
                "width": m.get("width"),
                "height": m.get("height"),
                "transform": m.get("transform"),
                "focused": m.get("focused"),
                "disabled": m.get("disabled"),
                "active_workspace": m.pointer("/activeWorkspace/id"),
            })
        })
        .collect();
    json!({
        "available": !list.is_empty(),
        "monitor_count": list.len(),
        "monitors": monitors,
    })
}

fn obs_process_probe() -> Value {
    hypr_env();
    let pids = obs_pids();
    json!({
        "running": obs_running(),
        "window_present": obs_window().is_some(),
        "window_address": obs_window_address(),
        "pids": pids,
    })
}

fn env_probe() -> Value {
    hypr_env();
    let mut obj = serde_json::Map::new();
    for k in [
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "DISPLAY",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "XDG_STATE_HOME",
    ] {
        obj.insert(k.to_string(), json!(env_nonempty(k)));
    }
    Value::Object(obj)
}

fn paths_probe() -> Value {
    let cfg = config_path();
    let user_ini = obs_config_dir().join("user.ini");
    let log = state_dir().join("obs-rust.log");
    let rec_state = state_dir().join("obs-rec.state");
    let ws_cfg = obs_ws_config_path();
    let launch = launcher_path();
    json!({
        "config_toml": {"path": cfg.display().to_string(), "exists": cfg.exists()},
        "capture_source_config": config_get("capture_source"),
        "obs_config_dir": obs_config_dir().display().to_string(),
        "obs_websocket_config": {"path": ws_cfg.display().to_string(), "exists": ws_cfg.exists()},
        "user_ini": {"path": user_ini.display().to_string(), "exists": user_ini.exists()},
        "state_dir": state_dir().display().to_string(),
        "obs_rust_log": {"path": log.display().to_string(), "exists": log.exists()},
        "rec_state": {
            "path": rec_state.display().to_string(),
            "value": std::fs::read_to_string(&rec_state).ok().map(|s| s.trim().to_string()),
        },
        "launcher": {"path": launch, "exists": Path::new(&launch).exists()},
    })
}

/// Build the doctor JSON. `ws` is `Some` when a websocket session is available
/// (the caller owns reconnect logic); otherwise `connect_error` explains why not.
fn doctor_json(ws: Option<&mut Ws>, connect_error: Option<String>, input: Option<&str>) -> Value {
    let addr = obs_ws_addr();
    let reachable = ws.is_some();
    let portal = portal_status();

    let mut doc = serde_json::Map::new();
    doc.insert(
        "obs_websocket".into(),
        json!({
            "address": addr,
            "reachable": reachable,
            "error": connect_error,
            "config": obs_ws_public_config(),
        }),
    );
    doc.insert(
        "portal_stale_after_pipewire_restart".into(),
        json!(portal.stale()),
    );
    doc.insert("portal_pid".into(), json!(portal.portal_pid));
    doc.insert("pipewire_pid".into(), json!(portal.pipewire_pid));
    doc.insert("portal".into(), portal.to_json());

    if let Some(ws) = ws {
        if let Ok(v) = req(ws, "GetVersion", json!({})) {
            let rd = v.get("responseData").cloned().unwrap_or(Value::Null);
            let available: Vec<String> = rd
                .get("availableRequests")
                .and_then(|a| a.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            doc.insert(
                "version".into(),
                json!({
                    "obs_version": rd.get("obsVersion"),
                    "obs_websocket_version": rd.get("obsWebSocketVersion"),
                    "available_requests": available.len(),
                    "supports_record_chapter": available.iter().any(|r| r == "CreateRecordChapter"),
                    "supports_toggle_record_pause": available.iter().any(|r| r == "ToggleRecordPause"),
                }),
            );
        }
        if let Ok(v) = req(ws, "GetVideoSettings", json!({})) {
            doc.insert(
                "video".into(),
                v.get("responseData").cloned().unwrap_or(Value::Null),
            );
        }
        if let Ok(v) = req(ws, "GetRecordStatus", json!({})) {
            let rd = v.get("responseData").cloned().unwrap_or(Value::Null);
            doc.insert(
                "record".into(),
                json!({
                    "active": rd.get("outputActive"),
                    "paused": rd.get("outputPaused"),
                    "timecode": rd.get("outputTimecode"),
                    "bytes": rd.get("outputBytes"),
                }),
            );
        }
        doc.insert("capture_source".into(), capture_probe(ws, input));
    }

    doc.insert("encoders".into(), encoders_probe());
    doc.insert("gpu".into(), gpu_probe());
    doc.insert("hyprland".into(), hypr_probe());
    doc.insert("obs_process".into(), obs_process_probe());
    doc.insert("env".into(), env_probe());
    doc.insert("paths".into(), paths_probe());

    Value::Object(doc)
}

fn doctor(input: Option<&str>) -> i32 {
    let value = match Ws::connect() {
        Ok(mut ws) => doctor_json(Some(&mut ws), None, input),
        Err(e) => doctor_json(None, Some(e), input),
    };
    let reachable = value
        .pointer("/obs_websocket/reachable")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    println!("{}", pretty(&value));
    if reachable {
        0
    } else {
        1
    }
}

/* ---------------- preview helper ---------------- */

fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
    if bytes.len() >= 24 && bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w, h);
    }
    (0, 0)
}

/* ---------------- MCP stdio server ---------------- */

const MCP_PROTOCOL: &str = "2024-11-05";
const MCP_SERVER_NAME: &str = "obs-rust-mcp";
const MCP_SERVER_VERSION: &str = "0.2.0";

const OBS_CTL_DESC: &str = "OBS control: status, doctor, repair, record, pause, scene, chapter, preview, window, clip (incl. bundle/captions). Pass arg/args; see obs_help.";
const OBS_HELP_DESC: &str = "Show terse obs_ctl usage and examples.";

const OBS_HELP: &str = "\
obs_ctl — one dispatcher for OBS-Studio-Rust. Args: {op, arg?, args?}
ops:
  status                     JSON snapshot (reachable, record, stats, scene, capture)
  doctor                     diagnostics (portal staleness, capture, GPU, paths)
  repair                     restart stale portal, fit capture, open picker if 0x0
  record [start|stop|toggle] recording control (arg defaults to toggle;
                             args {demo:true} toggles mako DND with the recording)
  pause                      toggle record pause
  scene [name]               switch scene (omit arg to list scenes)
  chapter <label>            insert a recording chapter marker
  preview [out.png]          save 960px PNG of program scene (default state dir obs-preview.png)
  window <action> [value]    open|close|move|hud; size small|medium|large|full|+|-; zoom +|-|0|N
                             (hud launches the obs-studio-hud desktop HUD if installed)
  clip <op> [path]           list|probe|remux|web|vertical|blur|sheet|autocut|trim|bundle|captions
                             args: {op, path?, region? (x:y:w:h for blur), res? (web 720|1080|1440|2160),
                                    start?, end? (trim SS|MM:SS|HH:MM:SS), web? (autocut/trim bool),
                                    vertical? (bundle bool), burn? (captions bool), model? (captions path)}
examples:
  {op:\"status\"}
  {op:\"record\", arg:\"start\"}
  {op:\"scene\", arg:\"Demo\"}
  {op:\"chapter\", arg:\"intro\"}
  {op:\"window\", args:{action:\"size\", value:\"medium\"}}
  {op:\"window\", arg:\"hud\"}
  {op:\"record\", arg:\"start\", args:{demo:true}}
  {op:\"clip\", args:{op:\"web\", path:\"clip.mkv\", res:1080}}
  {op:\"clip\", args:{op:\"autocut\", path:\"clip.mkv\"}}
  {op:\"clip\", args:{op:\"bundle\", path:\"clip.mkv\", vertical:true}}
  {op:\"clip\", args:{op:\"captions\", path:\"clip.mkv\", burn:true}}
  {op:\"clip\", args:{op:\"trim\", path:\"clip.mkv\", start:\"00:05\", end:\"01:10\"}}
--full exposes individual tools: obs_doctor, obs_repair, obs_status, obs_record, obs_scene, obs_chapter, obs_window, obs_clip.
";

fn arg_str(args: &Value, key: &str) -> Option<String> {
    match args.get(key) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        _ => None,
    }
}

/// Persistent obs-websocket session for the MCP loop: lazy connect, reconnect
/// once on a transport error, then retry the operation.
struct McpSession {
    ws: Option<Ws>,
}

impl McpSession {
    fn new() -> Self {
        McpSession { ws: None }
    }

    fn connect(&mut self) -> Result<(), String> {
        let ws = Ws::connect()?;
        eprintln!("obs-ws mcp: ws connected ({})", obs_ws_addr());
        self.ws = Some(ws);
        Ok(())
    }

    fn with_ws<T>(
        &mut self,
        mut op: impl FnMut(&mut Ws) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut retry = true;
        loop {
            if self.ws.is_none() {
                self.connect()?;
            }
            let res = match self.ws.as_mut() {
                Some(ws) => op(ws),
                None => return Err("obs-websocket not connected".into()),
            };
            match res {
                Ok(v) => return Ok(v),
                Err(e) => {
                    if retry && is_transport_error(&e) {
                        retry = false;
                        eprintln!("obs-ws mcp: transport error ({e}); reconnecting once");
                        self.ws = None;
                        continue;
                    }
                    return Err(e);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CtlOp {
    Status,
    Doctor,
    Repair,
    Record,
    Pause,
    Scene,
    Chapter,
    Preview,
    Window,
    Clip,
}

fn ctl_op(op: &str) -> Option<CtlOp> {
    match op.trim().to_lowercase().as_str() {
        "status" => Some(CtlOp::Status),
        "doctor" => Some(CtlOp::Doctor),
        "repair" => Some(CtlOp::Repair),
        "record" => Some(CtlOp::Record),
        "pause" => Some(CtlOp::Pause),
        "scene" => Some(CtlOp::Scene),
        "chapter" => Some(CtlOp::Chapter),
        "preview" => Some(CtlOp::Preview),
        "window" => Some(CtlOp::Window),
        "clip" => Some(CtlOp::Clip),
        _ => None,
    }
}

fn mcp_tools(full: bool) -> Value {
    if full {
        return json!([
            {
                "name": "obs_doctor",
                "description": "Run OBS diagnostics: websocket, portal staleness, capture source, GPU, VAAPI, Hyprland, paths.",
                "inputSchema": {"type": "object", "properties": {}}
            },
            {
                "name": "obs_repair",
                "description": "Restart a stale portal, fit the capture source to the canvas, and open the display picker when the source is 0x0.",
                "inputSchema": {"type": "object", "properties": {}}
            },
            {
                "name": "obs_status",
                "description": "Snapshot OBS state: reachability, recording status, stats, current scene, scenes and capture dimensions.",
                "inputSchema": {"type": "object", "properties": {}}
            },
            {
                "name": "obs_record",
                "description": "Control recording: start, stop, toggle or pause (demo:true toggles mako DND).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": {"type": "string", "enum": ["start", "stop", "toggle", "pause"]},
                        "demo": {"type": "boolean"}
                    }
                }
            },
            {
                "name": "obs_scene",
                "description": "List OBS scenes or switch the current program scene.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"scene": {"type": "string"}}
                }
            },
            {
                "name": "obs_chapter",
                "description": "Create a chapter marker in the current recording.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"label": {"type": "string"}},
                    "required": ["label"]
                }
            },
            {
                "name": "obs_window",
                "description": "Control the OBS window: open, close, move, hud (spawn obs-studio-hud), size (small|medium|large|full|+|-), or zoom OBS UI font (+|-|0|N).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": {"type": "string", "enum": ["open", "close", "move", "hud", "size", "zoom"]},
                        "value": {"type": "string"}
                    },
                    "required": ["action"]
                }
            },
            {
                "name": "obs_clip",
                "description": "Clip post-production: list, probe, remux, web 1080p VAAPI H.264, vertical 9:16, blur region, contact sheet, autocut RETAKE removal, trim, bundle (autocut+web+sheet+chapters), or captions (whisper.cpp).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "op": {"type": "string", "enum": ["list", "probe", "remux", "web", "vertical", "blur", "sheet", "autocut", "trim", "bundle", "captions"]},
                        "path": {"type": "string"},
                        "region": {"type": "string"},
                        "res": {"type": "string"},
                        "start": {"type": "string"},
                        "end": {"type": "string"},
                        "web": {"type": "boolean"},
                        "vertical": {"type": "boolean"},
                        "burn": {"type": "boolean"},
                        "model": {"type": "string"}
                    },
                    "required": ["op"]
                }
            }
        ]);
    }
    json!([
        {
            "name": "obs_ctl",
            "description": OBS_CTL_DESC,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": {
                        "type": "string",
                        "enum": ["status", "doctor", "repair", "record", "pause", "scene", "chapter", "preview", "window", "clip"]
                    },
                    "arg": {"type": "string"},
                    "args": {"type": "object"}
                },
                "required": ["op"]
            }
        },
        {
            "name": "obs_help",
            "description": OBS_HELP_DESC,
            "inputSchema": {"type": "object", "properties": {}}
        }
    ])
}

fn parse_window_args(arg: Option<&str>, args: &Value) -> Result<(String, Option<String>), String> {
    let mut action = arg_str(args, "action");
    let mut value = arg_str(args, "value");
    if let Some(a) = arg.map(str::trim).filter(|s| !s.is_empty()) {
        if action.is_none() {
            let mut parts = a.splitn(2, char::is_whitespace);
            action = parts.next().map(String::from);
            if value.is_none() {
                value = parts
                    .next()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty());
            }
        } else if value.is_none() {
            value = Some(a.to_string());
        }
    }
    let action = action
        .map(|a| a.trim().to_lowercase())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| "window requires an action (open|close|move|hud|size|zoom)".to_string())?;
    Ok((action, value))
}

const CLIP_OPS: [&str; 11] = [
    "list", "probe", "remux", "web", "vertical", "blur", "sheet", "autocut", "trim", "bundle",
    "captions",
];

/// `obs_ctl clip` accepts the op either in `args.op` or as the single `arg`;
/// the rest of the arg building is the shared `clip_action_args`.
fn parse_clip_args(arg: Option<&str>, args: &Value) -> Result<Vec<String>, String> {
    let op = arg_str(args, "op")
        .or_else(|| arg.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
        .unwrap_or_default();
    let op = op.trim().to_lowercase();
    if !CLIP_OPS.contains(&op.as_str()) {
        return Err(format!(
            "clip requires op in list|probe|remux|web|vertical|blur|sheet|autocut|trim|bundle|captions (got {op:?})"
        ));
    }
    let mut body = args.clone();
    if let Some(obj) = body.as_object_mut() {
        obj.insert("op".into(), json!(op));
    } else {
        body = json!({"op": op});
    }
    clip_action_args(&body)
}

fn run_clip(args: &[String]) -> Result<String, String> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    match run_sibling("obs-clip", &refs)? {
        (true, text) => Ok(text),
        (false, text) if text.is_empty() => Err("obs-clip failed".into()),
        (false, text) => Err(text),
    }
}

fn mcp_doctor(session: &mut McpSession) -> String {
    match session.with_ws(|ws| Ok(doctor_json(Some(ws), None, None))) {
        Ok(v) => v.to_string(),
        Err(e) => doctor_json(None, Some(e), None).to_string(),
    }
}

fn mcp_preview(session: &mut McpSession, path: Option<&str>) -> Result<String, String> {
    let bytes = session.with_ws(|ws| grab_preview_png(ws, None, 960, 80))?;
    let out = match path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => expand_tilde(p),
        None => state_dir().join("obs-preview.png"),
    };
    if let Some(dir) = out.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        }
    }
    std::fs::write(&out, &bytes).map_err(|e| format!("write {}: {e}", out.display()))?;
    let (w, h) = png_dimensions(&bytes);
    Ok(json!({
        "ok": true,
        "path": out.display().to_string(),
        "bytes": bytes.len(),
        "width": w,
        "height": h,
    })
    .to_string())
}

fn mcp_window(action: &str, value: Option<&str>) -> Result<String, String> {
    let action = action.trim().to_lowercase();
    match action.as_str() {
        "open" | "focus" => window_open().map(|v| v.to_string()),
        "close" => window_close().map(|v| v.to_string()),
        "move" => window_move().map(|v| v.to_string()),
        "hud" => spawn_hud().map(|v| v.to_string()),
        "resize" | "size" => {
            let preset = value.unwrap_or("medium").trim();
            resize_obs_window(preset, false).map(|v| v.to_string())
        }
        "zoom" => {
            let arg = value.unwrap_or("+").trim();
            zoom_obs_font(arg)
                .map(|msg| json!({"ok": true, "action": "zoom", "detail": msg}).to_string())
        }
        other => Err(format!(
            "unknown window action {other:?} (open|close|move|hud|size|zoom)"
        )),
    }
}

fn mcp_ctl(session: &mut McpSession, args: &Value) -> Result<String, String> {
    let op_raw = arg_str(args, "op").unwrap_or_default();
    let Some(op) = ctl_op(&op_raw) else {
        return Err(format!("unknown obs_ctl op {op_raw:?}; use obs_help"));
    };
    let arg = arg_str(args, "arg");
    let sub = args.get("args").cloned().unwrap_or(Value::Null);
    match op {
        CtlOp::Status => session.with_ws(state_snapshot_with).map(|v| v.to_string()),
        CtlOp::Doctor => Ok(mcp_doctor(session)),
        CtlOp::Repair => session
            .with_ws(|ws| repair_session_with(ws, true))
            .map(|v| v.to_string()),
        CtlOp::Record => {
            let mode = arg_str(&sub, "action")
                .or_else(|| arg_str(&sub, "mode"))
                .or(arg)
                .unwrap_or_else(|| "toggle".into());
            let mode = mode.trim().to_string();
            let demo = demo_dnd_enabled(&sub) || demo_dnd_enabled(args);
            session
                .with_ws(|ws| record_action_with_demo(ws, &mode, demo))
                .map(|v| v.to_string())
        }
        CtlOp::Pause => session
            .with_ws(|ws| record_action_with_demo(ws, "pause", false))
            .map(|v| v.to_string()),
        CtlOp::Scene => {
            let scene = arg_str(&sub, "name")
                .or_else(|| arg_str(&sub, "scene"))
                .or(arg);
            session
                .with_ws(|ws| scene_action_with(ws, scene.as_deref()))
                .map(|v| v.to_string())
        }
        CtlOp::Chapter => {
            let label = arg_str(&sub, "label")
                .or(arg)
                .filter(|l| !l.trim().is_empty())
                .ok_or_else(|| "chapter requires `arg` label".to_string())?;
            let label = label.trim().to_string();
            session
                .with_ws(|ws| chapter_action_with(ws, &label))
                .map(|v| v.to_string())
        }
        CtlOp::Preview => {
            let path = arg.or_else(|| arg_str(&sub, "path"));
            mcp_preview(session, path.as_deref())
        }
        CtlOp::Window => {
            let (action, value) = parse_window_args(arg.as_deref(), &sub)?;
            mcp_window(&action, value.as_deref())
        }
        CtlOp::Clip => {
            let cargs = parse_clip_args(arg.as_deref(), &sub)?;
            run_clip(&cargs)
        }
    }
}

fn mcp_call_tool(session: &mut McpSession, name: &str, args: &Value) -> Result<String, String> {
    match name {
        "obs_help" => Ok(OBS_HELP.to_string()),
        "obs_ctl" => mcp_ctl(session, args),
        "obs_doctor" => Ok(mcp_doctor(session)),
        "obs_repair" => session
            .with_ws(|ws| repair_session_with(ws, true))
            .map(|v| v.to_string()),
        "obs_status" => session.with_ws(state_snapshot_with).map(|v| v.to_string()),
        "obs_record" => {
            let mode = arg_str(args, "action")
                .or_else(|| arg_str(args, "arg"))
                .or_else(|| arg_str(args, "mode"))
                .unwrap_or_else(|| "toggle".into());
            let mode = mode.trim().to_string();
            let demo = demo_dnd_enabled(args);
            session
                .with_ws(|ws| record_action_with_demo(ws, &mode, demo))
                .map(|v| v.to_string())
        }
        "obs_scene" => {
            let scene = arg_str(args, "scene").or_else(|| arg_str(args, "name"));
            session
                .with_ws(|ws| scene_action_with(ws, scene.as_deref()))
                .map(|v| v.to_string())
        }
        "obs_chapter" => {
            let label = arg_str(args, "label")
                .or_else(|| arg_str(args, "arg"))
                .filter(|l| !l.trim().is_empty())
                .ok_or_else(|| "obs_chapter requires `label`".to_string())?;
            let label = label.trim().to_string();
            session
                .with_ws(|ws| chapter_action_with(ws, &label))
                .map(|v| v.to_string())
        }
        "obs_window" => {
            let (action, value) = parse_window_args(None, args)?;
            mcp_window(&action, value.as_deref())
        }
        "obs_clip" => {
            let cargs = parse_clip_args(None, args)?;
            run_clip(&cargs)
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

fn rpc_result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Handle one JSON-RPC object. Notifications (no `id`, or `notifications/...`)
/// return `None` so nothing is written to stdout.
fn mcp_handle_request(msg: &Value, full: bool, session: &mut McpSession) -> Option<Value> {
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let id = msg.get("id").cloned();
    let id = id?;
    if method.starts_with("notifications/") {
        return None;
    }
    match method {
        "initialize" => Some(rpc_result(
            &id,
            json!({
                "protocolVersion": MCP_PROTOCOL,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": MCP_SERVER_NAME, "version": MCP_SERVER_VERSION},
            }),
        )),
        "ping" => Some(rpc_result(&id, json!({}))),
        "tools/list" => Some(rpc_result(&id, json!({"tools": mcp_tools(full)}))),
        "tools/call" => {
            let params = msg.get("params").cloned().unwrap_or(json!({}));
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            let resp = match mcp_call_tool(session, name, &arguments) {
                Ok(text) => rpc_result(&id, json!({"content": [{"type": "text", "text": text}]})),
                Err(e) => rpc_result(
                    &id,
                    json!({"content": [{"type": "text", "text": e}], "isError": true}),
                ),
            };
            Some(resp)
        }
        other => Some(rpc_error(
            &id,
            -32601,
            &format!("Method not found: {other}"),
        )),
    }
}

fn mcp_handle_line(line: &str, full: bool, session: &mut McpSession) -> Option<String> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(line) {
        Ok(v) => {
            let resp = if let Some(arr) = v.as_array() {
                let resps: Vec<Value> = arr
                    .iter()
                    .filter_map(|m| mcp_handle_request(m, full, session))
                    .collect();
                if resps.is_empty() {
                    None
                } else {
                    Some(Value::Array(resps))
                }
            } else {
                mcp_handle_request(&v, full, session)
            };
            resp.map(|r| r.to_string())
        }
        Err(e) => Some(
            json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {"code": -32700, "message": format!("Parse error: {e}")},
            })
            .to_string(),
        ),
    }
}

fn mcp_main(full: bool) -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut session = McpSession::new();
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                if let Some(resp) = mcp_handle_line(&line, full, &mut session) {
                    if writeln!(writer, "{resp}").is_err() {
                        break;
                    }
                    if writer.flush().is_err() {
                        break;
                    }
                }
            }
            Err(e) => {
                eprintln!("obs-ws mcp: stdin read error: {e}");
                break;
            }
        }
    }
    0
}

const USAGE: &str = "usage: obs-ws [info|list|settings [input]|props [input]|toggle-record|\n\
       start-record|stop-record|chapter <label>|pause|scene [name]|req <Type> [json]|doctor|\n\
       repair|preview [out.png]|mcp [--full]]";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("info");
    if cmd == "doctor" {
        std::process::exit(doctor(args.get(2).map(String::as_str)));
    }
    if cmd == "repair" {
        match repair_session(true) {
            Ok(v) => {
                println!("{v}");
                std::process::exit(0);
            }
            Err(e) => {
                println!("{}", json!({"ok": false, "error": e}));
                std::process::exit(1);
            }
        }
    }
    if cmd == "mcp" {
        let full = args.iter().skip(2).any(|a| a == "--full");
        std::process::exit(mcp_main(full));
    }
    if cmd == "-h" || cmd == "--help" {
        println!("{USAGE}");
        return;
    }
    let mut ws = match Ws::connect() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("obs-ws: {e}");
            std::process::exit(1);
        }
    };
    let rc = match run(&mut ws, cmd, &args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("obs-ws: {e}");
            1
        }
    };
    std::process::exit(rc);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_get_is_section_scoped() {
        let ini = "[General]\nName=x\n[AdvOut]\nRecEncoder=hevc_ffmpeg_vaapi_tex\nEncoder=ffmpeg_vaapi_tex\n";
        assert_eq!(
            ini_get(ini, "AdvOut", "RecEncoder").as_deref(),
            Some("hevc_ffmpeg_vaapi_tex")
        );
        assert_eq!(
            ini_get(ini, "AdvOut", "Encoder").as_deref(),
            Some("ffmpeg_vaapi_tex")
        );
        assert_eq!(ini_get(ini, "General", "RecEncoder"), None);
        assert_eq!(ini_get(ini, "Missing", "Encoder"), None);
    }

    #[test]
    fn secret_keys_are_redacted() {
        assert!(looks_secret("RestoreToken"));
        assert!(looks_secret("stream_key"));
        assert!(looks_secret("auth_header"));
        assert!(!looks_secret("show_cursor"));
        assert!(!looks_secret("width"));
    }

    #[test]
    fn log_timestamp_prefix_is_stripped() {
        assert_eq!(
            strip_log_ts("08:21:09.080: Loading up OpenGL on adapter"),
            "Loading up OpenGL on adapter"
        );
        assert_eq!(strip_log_ts("   Video Encoders:"), "   Video Encoders:");
    }

    fn rpc_call(line: &str, full: bool) -> Value {
        let mut session = McpSession::new();
        let out = mcp_handle_line(line, full, &mut session).expect("response expected");
        serde_json::from_str(&out).expect("valid response json")
    }

    #[test]
    fn mcp_initialize_ping_and_notifications() {
        let r = rpc_call(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            false,
        );
        assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(r["result"]["serverInfo"]["name"], "obs-rust-mcp");
        assert_eq!(r["result"]["serverInfo"]["version"], "0.2.0");
        assert!(r["result"]["capabilities"]["tools"].is_object());

        let p = rpc_call(r#"{"jsonrpc":"2.0","id":"p","method":"ping"}"#, false);
        assert_eq!(p["id"], "p");
        assert_eq!(p["result"], json!({}));

        // Notifications produce no stdout response.
        let mut session = McpSession::new();
        assert!(mcp_handle_line(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            false,
            &mut session
        )
        .is_none());

        // Parse error and unknown method.
        let bad = rpc_call("{not json", false);
        assert_eq!(bad["error"]["code"], -32700);
        let unknown = rpc_call(r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#, false);
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[test]
    fn mcp_default_tools_are_lean() {
        let r = rpc_call(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#, false);
        let tools = r["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 2);
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["obs_ctl", "obs_help"]);
        for t in tools {
            let desc = t["description"].as_str().unwrap();
            assert!(
                desc.chars().count() < 180,
                "description too long ({} chars): {desc}",
                desc.chars().count()
            );
        }
        let ctl = &tools[0];
        let props = &ctl["inputSchema"]["properties"];
        assert!(props["op"]["enum"].as_array().unwrap().len() == 10);
        assert!(props["arg"].is_object());
        assert!(props["args"].is_object());
    }

    #[test]
    fn mcp_full_tools_expose_eight() {
        let r = rpc_call(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#, true);
        let tools = r["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 8);
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec![
                "obs_doctor",
                "obs_repair",
                "obs_status",
                "obs_record",
                "obs_scene",
                "obs_chapter",
                "obs_window",
                "obs_clip"
            ]
        );
    }

    #[test]
    fn mcp_obs_help_returns_usage() {
        let mut session = McpSession::new();
        let text = mcp_call_tool(&mut session, "obs_help", &json!({})).unwrap();
        assert!(text.contains("obs_ctl"));
        assert!(text.contains("status"));
        assert!(text.contains("clip"));
        assert!(text.contains("bundle"));
        assert!(text.contains("captions"));
        assert!(text.contains("vertical?"));
        assert!(text.contains("burn?"));
        assert!(text.contains("--full"));
        assert!(text.contains("hud"));
        assert!(text.contains("demo:true"));
        let r = rpc_call(
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"obs_help","arguments":{}}}"#,
            false,
        );
        let t = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(t.contains("obs_ctl"));
        assert!(r.get("isError").is_none());
    }

    #[test]
    fn mcp_obs_ctl_dispatches_every_op() {
        assert_eq!(ctl_op("status"), Some(CtlOp::Status));
        assert_eq!(ctl_op("doctor"), Some(CtlOp::Doctor));
        assert_eq!(ctl_op("repair"), Some(CtlOp::Repair));
        assert_eq!(ctl_op("record"), Some(CtlOp::Record));
        assert_eq!(ctl_op("pause"), Some(CtlOp::Pause));
        assert_eq!(ctl_op("scene"), Some(CtlOp::Scene));
        assert_eq!(ctl_op("chapter"), Some(CtlOp::Chapter));
        assert_eq!(ctl_op("preview"), Some(CtlOp::Preview));
        assert_eq!(ctl_op("window"), Some(CtlOp::Window));
        assert_eq!(ctl_op("clip"), Some(CtlOp::Clip));
        assert_eq!(ctl_op(" STATUS "), Some(CtlOp::Status));
        assert_eq!(ctl_op("bogus"), None);

        let mut session = McpSession::new();
        let err = mcp_ctl(&mut session, &json!({"op": "bogus"})).unwrap_err();
        assert!(err.contains("obs_help"));
        let err = mcp_ctl(&mut session, &json!({"op": "chapter"})).unwrap_err();
        assert!(err.contains("label"));
        let err = mcp_ctl(&mut session, &json!({"op": "clip", "arg": "nope"})).unwrap_err();
        assert!(err.contains("clip requires op"));
        let err = mcp_ctl(
            &mut session,
            &json!({"op": "clip", "args": {"op": "probe"}}),
        )
        .unwrap_err();
        assert!(err.contains("requires `path`"));
        let err = mcp_ctl(&mut session, &json!({"op": "window", "arg": "bogus"})).unwrap_err();
        assert!(err.contains("unknown window action"));
        assert!(err.contains("hud"));
        // `demo` is read from the nested args object (or config); demo:true always enables it.
        let call = json!({"op": "record", "args": {"demo": true}});
        let sub = call.get("args").cloned().unwrap();
        assert!(demo_dnd_enabled(&sub));
        assert!(demo_dnd_enabled(&json!({"demo": true})));

        // Unknown tool call surfaces as isError result.
        let r = rpc_call(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#,
            false,
        );
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unknown tool"));
    }

    #[test]
    fn mcp_arg_parsers() {
        assert_eq!(
            parse_window_args(Some("size medium"), &json!({})).unwrap(),
            ("size".to_string(), Some("medium".to_string()))
        );
        assert_eq!(
            parse_window_args(None, &json!({"action": "size", "value": "large"})).unwrap(),
            ("size".to_string(), Some("large".to_string()))
        );
        assert_eq!(
            parse_window_args(Some("zoom +"), &json!({})).unwrap(),
            ("zoom".to_string(), Some("+".to_string()))
        );
        assert_eq!(
            parse_window_args(Some("hud"), &json!({})).unwrap(),
            ("hud".to_string(), None)
        );
        assert_eq!(
            parse_window_args(None, &json!({"action": "hud"})).unwrap(),
            ("hud".to_string(), None)
        );
        assert!(parse_window_args(None, &json!({})).is_err());

        assert_eq!(
            parse_clip_args(None, &json!({"op": "list"})).unwrap(),
            vec!["list".to_string()]
        );
        assert_eq!(
            parse_clip_args(None, &json!({"op": "web", "path": "a.mkv", "res": 1080})).unwrap(),
            vec![
                "web".to_string(),
                "a.mkv".to_string(),
                "--res".to_string(),
                "1080".to_string()
            ]
        );
        assert_eq!(
            parse_clip_args(
                None,
                &json!({"op": "blur", "path": "a.mkv", "region": "1:2:3:4"})
            )
            .unwrap(),
            vec![
                "blur".to_string(),
                "a.mkv".to_string(),
                "1:2:3:4".to_string()
            ]
        );
        assert!(parse_clip_args(None, &json!({"op": "blur", "path": "a.mkv"})).is_err());
        assert!(parse_clip_args(None, &json!({"op": "vertical"})).is_err());
        assert_eq!(
            parse_clip_args(None, &json!({"op": "autocut", "path": "a.mkv"})).unwrap(),
            vec!["autocut".to_string(), "a.mkv".to_string()]
        );
        assert_eq!(
            parse_clip_args(
                None,
                &json!({"op": "autocut", "path": "a.mkv", "web": true})
            )
            .unwrap(),
            vec![
                "autocut".to_string(),
                "a.mkv".to_string(),
                "--web".to_string()
            ]
        );
        assert_eq!(
            parse_clip_args(
                None,
                &json!({"op": "trim", "path": "a.mkv", "start": "00:05", "end": 70})
            )
            .unwrap(),
            vec![
                "trim".to_string(),
                "a.mkv".to_string(),
                "00:05".to_string(),
                "70".to_string()
            ]
        );
        assert_eq!(
            parse_clip_args(
                None,
                &json!({"op": "trim", "path": "a.mkv", "start": "10", "end": "20", "web": "true"})
            )
            .unwrap(),
            vec![
                "trim".to_string(),
                "a.mkv".to_string(),
                "10".to_string(),
                "20".to_string(),
                "--web".to_string()
            ]
        );
        assert!(parse_clip_args(None, &json!({"op": "trim", "path": "a.mkv"})).is_err());
        assert!(
            parse_clip_args(None, &json!({"op": "trim", "path": "a.mkv", "start": "10"})).is_err()
        );

        // bundle / captions wired through obs_ctl clip.
        assert_eq!(
            parse_clip_args(None, &json!({"op": "bundle", "path": "a.mkv"})).unwrap(),
            vec!["bundle".to_string(), "a.mkv".to_string()]
        );
        assert_eq!(
            parse_clip_args(
                None,
                &json!({"op": "bundle", "path": "a.mkv", "vertical": true})
            )
            .unwrap(),
            vec![
                "bundle".to_string(),
                "a.mkv".to_string(),
                "--vertical".to_string()
            ]
        );
        assert_eq!(
            parse_clip_args(
                None,
                &json!({"op": "bundle", "path": "a.mkv", "vertical": false})
            )
            .unwrap(),
            vec!["bundle".to_string(), "a.mkv".to_string()]
        );
        assert_eq!(
            parse_clip_args(None, &json!({"op": "captions", "path": "a.mkv"})).unwrap(),
            vec!["captions".to_string(), "a.mkv".to_string()]
        );
        assert_eq!(
            parse_clip_args(
                None,
                &json!({"op": "captions", "path": "a.mkv", "burn": true})
            )
            .unwrap(),
            vec![
                "captions".to_string(),
                "a.mkv".to_string(),
                "--burn".to_string()
            ]
        );
        assert_eq!(
            parse_clip_args(
                None,
                &json!({"op": "captions", "path": "a.mkv", "burn": "true", "model": "/m/ggml.bin"})
            )
            .unwrap(),
            vec![
                "captions".to_string(),
                "a.mkv".to_string(),
                "--burn".to_string(),
                "--model".to_string(),
                "/m/ggml.bin".to_string()
            ]
        );
        assert!(parse_clip_args(None, &json!({"op": "bundle"})).is_err());
        assert!(parse_clip_args(None, &json!({"op": "captions"})).is_err());
    }

    #[test]
    fn png_dimensions_reads_ihdr() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&960u32.to_be_bytes());
        png.extend_from_slice(&540u32.to_be_bytes());
        assert_eq!(png_dimensions(&png), (960, 540));
        assert_eq!(png_dimensions(b"not a png"), (0, 0));
    }
}
