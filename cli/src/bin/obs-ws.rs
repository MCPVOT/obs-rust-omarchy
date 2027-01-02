//! obs-ws — obs-websocket v5 CLI for OBS-Studio-Rust (localhost, auth from plugin config).
//! Usage: obs-ws [info|list|settings [input]|props [input]|toggle-record|start-record|
//!        stop-record|chapter <label>|pause|scene [name]|mute [input] [--on|--off]|
//!        req <Type> [json]|doctor|selftest|repair|preview [out.png]|mcp [--full]]
//!
//! Every subcommand prints the full JSON response and exits non-zero when the
//! request fails (`requestStatus.result == false`, transport error, bad JSON).
use obs_rust_cli::{
    apply_profile, audio_inputs, base64, chapter_action_with, clip_action_args, config_get,
    config_path, cover_action_with, current_scene_name, demo_dnd_apply, demo_dnd_enabled,
    disk_free_gb, disk_low, dnd_backend, dnd_is_on, dnd_supported, env_nonempty, expand_tilde,
    find_scene_source, grab_preview_png, hypr_env, hypr_json, ini_get, is_transport_error,
    launcher_path, mako_dnd, obs_config_dir, obs_ok as ok, obs_pids, obs_req as req, obs_running,
    obs_window, obs_window_address, obs_ws_addr, obs_ws_config_path, obs_ws_public_config,
    parse_cover_mode, portal_status, record_action_with_demo_force, record_action_with_force,
    record_dir_ok, record_output_dir, repair_offline_message, repair_portal, repair_session,
    repair_session_with_portal, replay_action_with, resize_obs_window, resolve_capture_input,
    run_sibling, scene_action_with, scene_sources, set_source_enabled, spawn_hud, state_dir,
    state_snapshot_status_offline, state_snapshot_status_with, stream_action_with,
    toggle_input_mute, truncate_chars, truthy_value, window_close, window_move, window_open,
    zoom_obs_font, Ws,
};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
}

/// Log the failed request status on stderr; the caller turns it into exit 1.
fn failed(ty: &str, r: &Value) {
    let st = r.get("requestStatus").cloned().unwrap_or(Value::Null);
    eprintln!("obs-ws: {ty} failed: {st}");
}

/// Parse `obs-ws cover [on|off|toggle|status] [--pause]`.
fn parse_cover_cli(args: &[String]) -> Result<(String, bool), String> {
    let mut mode: Option<String> = None;
    let mut pause = false;
    for a in args {
        match a.as_str() {
            "--pause" => pause = true,
            other if other.starts_with('-') => return Err(format!("unknown cover flag {other}")),
            other => {
                if mode.is_some() {
                    return Err(format!("unexpected cover argument {other:?}"));
                }
                mode = Some(other.to_string());
            }
        }
    }
    let mode = parse_cover_mode(mode.as_deref())?;
    Ok((mode, pause))
}

fn run(ws: &mut Ws, cmd: &str, args: &[String]) -> Result<i32, String> {
    match cmd {
        "toggle-record" => {
            let force = args.iter().skip(2).any(|a| a == "--force");
            let demo = args.iter().skip(2).any(|a| a == "--demo");
            let r = record_action_with_force(ws, "toggle", force)?;
            let ty = r
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("StartRecord");
            let word = if ty == "StartRecord" {
                "started"
            } else {
                "stopped"
            };
            let path = r.get("outputPath").and_then(|v| v.as_str()).unwrap_or("");
            let success = ok(&r);
            if success {
                if let Some(add) = demo_dnd_apply(demo, ty) {
                    mako_dnd(add);
                }
            }
            println!("{word} {} {path}", if success { "ok" } else { "FAILED" });
            if success {
                Ok(0)
            } else {
                failed(ty, &r);
                Ok(1)
            }
        }
        "start-record" | "stop-record" => {
            let mode = if cmd == "start-record" {
                "start"
            } else {
                "stop"
            };
            let force = args.iter().skip(2).any(|a| a == "--force");
            let demo = args.iter().skip(2).any(|a| a == "--demo");
            let r = record_action_with_force(ws, mode, force)?;
            let ty = r.get("action").and_then(|v| v.as_str()).unwrap_or("");
            let success = ok(&r);
            if success {
                if let Some(add) = demo_dnd_apply(demo, ty) {
                    mako_dnd(add);
                }
            }
            println!("{}", pretty(&r));
            if success {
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
            let (redacted_rd, _keys) = redact_input_settings_response(&rd);
            println!("{}", pretty(&redacted_rd));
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
        "sources" => {
            let scene = match args.get(2).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                Some(s) => s.to_string(),
                None => current_scene_name(ws)?,
            };
            let items = scene_sources(ws, &scene)?;
            println!("{}", pretty(&json!(items)));
            Ok(0)
        }
        "source-toggle" => {
            let mut id: Option<i64> = None;
            let mut on = false;
            let mut off = false;
            for a in args.iter().skip(2) {
                match a.as_str() {
                    "--on" => on = true,
                    "--off" => off = true,
                    other if other.starts_with("--") => {
                        eprintln!("obs-ws: unknown source-toggle flag {other}");
                        return Ok(2);
                    }
                    other => {
                        if id.is_some() {
                            eprintln!("obs-ws: source-toggle takes at most one item id");
                            return Ok(2);
                        }
                        match other.parse::<i64>() {
                            Ok(v) if v >= 0 => id = Some(v),
                            _ => {
                                eprintln!(
                                    "obs-ws: source-toggle item id must be a non-negative integer"
                                );
                                return Ok(2);
                            }
                        }
                    }
                }
            }
            if on && off {
                eprintln!("obs-ws: source-toggle --on and --off are mutually exclusive");
                return Ok(2);
            }
            let Some(item_id) = id else {
                eprintln!("usage: obs-ws source-toggle <item_id> [--on|--off]");
                return Ok(2);
            };
            let scene = current_scene_name(ws)?;
            let items = scene_sources(ws, &scene)?;
            let Some((name, current)) = find_scene_source(&items, item_id) else {
                return Err(format!("scene item {item_id} not found in scene {scene}"));
            };
            let enabled = if on {
                true
            } else if off {
                false
            } else {
                !current
            };
            let mut r = set_source_enabled(ws, &scene, item_id, enabled)?;
            let detail = format!("{} {name}", if enabled { "Shown" } else { "Hidden" });
            if let Some(obj) = r.as_object_mut() {
                obj.insert("name".into(), json!(name));
                obj.insert("detail".into(), json!(detail));
            }
            println!("{}", pretty(&r));
            if ok(&r) {
                Ok(0)
            } else {
                failed("SetSceneItemEnabled", &r);
                Ok(1)
            }
        }
        "mute" => {
            let mut input: Option<String> = None;
            let mut on = false;
            let mut off = false;
            for a in args.iter().skip(2) {
                match a.as_str() {
                    "--on" => on = true,
                    "--off" => off = true,
                    other if other.starts_with('-') => {
                        eprintln!("obs-ws: unknown mute flag {other}");
                        return Ok(2);
                    }
                    other => {
                        if input.is_some() {
                            eprintln!("obs-ws: mute takes at most one input name");
                            return Ok(2);
                        }
                        input = Some(other.to_string());
                    }
                }
            }
            if on && off {
                eprintln!("obs-ws: mute --on and --off are mutually exclusive");
                return Ok(2);
            }
            match input {
                None => {
                    if on || off {
                        eprintln!("obs-ws: mute --on/--off requires an input name");
                        return Ok(2);
                    }
                    let audio = audio_inputs(ws)?;
                    println!("{}", pretty(&json!(audio)));
                    Ok(0)
                }
                Some(name) => {
                    let muted = if on {
                        Some(true)
                    } else if off {
                        Some(false)
                    } else {
                        None
                    };
                    let r = toggle_input_mute(ws, &name, muted)?;
                    println!("{}", pretty(&r));
                    if ok(&r) {
                        Ok(0)
                    } else {
                        failed("mute", &r);
                        Ok(1)
                    }
                }
            }
        }
        "stream" => {
            let mode = args.get(2).map(String::as_str).unwrap_or("state");
            if let Err(e) = obs_rust_cli::parse_stream_mode(Some(mode)) {
                eprintln!("obs-ws: {e}");
                return Ok(2);
            }
            match stream_action_with(ws, mode) {
                Ok(v) => {
                    println!("{}", pretty(&v));
                    if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(true) {
                        Ok(0)
                    } else {
                        failed("stream", &v);
                        Ok(1)
                    }
                }
                Err(e) => {
                    eprintln!("obs-ws: {e}");
                    Ok(1)
                }
            }
        }
        "replay" => {
            let mode = args.get(2).map(String::as_str).unwrap_or("state");
            if let Err(e) = obs_rust_cli::parse_replay_mode(Some(mode)) {
                eprintln!("obs-ws: {e}");
                return Ok(2);
            }
            match replay_action_with(ws, mode) {
                Ok(v) => {
                    println!("{}", pretty(&v));
                    if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(true) {
                        if mode.trim().eq_ignore_ascii_case("save") {
                            obs_rust_cli::notify_replay_saved(
                                v.get("saved_path").and_then(|x| x.as_str()),
                            );
                        }
                        Ok(0)
                    } else {
                        failed("replay", &v);
                        Ok(1)
                    }
                }
                Err(e) => {
                    eprintln!("obs-ws: {e}");
                    Ok(1)
                }
            }
        }
        "cover" => {
            let (mode, pause) = match parse_cover_cli(args.get(2..).unwrap_or(&[])) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("obs-ws: {e}");
                    return Ok(2);
                }
            };
            match cover_action_with(ws, &mode, pause) {
                Ok(v) => {
                    println!("{}", pretty(&v));
                    if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(true) {
                        Ok(0)
                    } else {
                        failed("cover", &v);
                        Ok(1)
                    }
                }
                Err(e) => Err(e),
            }
        }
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

/// Split an input-settings map into public keys and redacted secret keys
/// (shared by `doctor` capture_probe and `obs-ws settings`).
fn redact_settings_map(
    s: &serde_json::Map<String, Value>,
) -> (serde_json::Map<String, Value>, Vec<String>) {
    let mut public = serde_json::Map::new();
    let mut redacted = Vec::new();
    for (k, v) in s {
        if looks_secret(k) {
            redacted.push(k.clone());
        } else {
            public.insert(k.clone(), v.clone());
        }
    }
    (public, redacted)
}

/// Apply the doctor-style redaction to a `GetInputSettings` `responseData`
/// object: secrets (e.g. Wayland `RestoreToken`) are dropped and their key
/// names are listed in `redacted_settings_keys`.
fn redact_input_settings_response(rd: &Value) -> (Value, Vec<String>) {
    let mut out = rd.clone();
    let mut redacted = Vec::new();
    if let Some(input) = rd.get("inputSettings").and_then(|v| v.as_object()) {
        let (public, keys) = redact_settings_map(input);
        redacted = keys;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("inputSettings".into(), Value::Object(public));
            obj.insert("redacted_settings_keys".into(), json!(redacted));
        }
    }
    (out, redacted)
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
    let (public, redacted) = match settings
        .pointer("/responseData/inputSettings")
        .and_then(|v| v.as_object())
    {
        Some(s) => redact_settings_map(s),
        None => (serde_json::Map::new(), Vec::new()),
    };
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
    let free_gb = disk_free_gb();
    doc.insert("disk_free_gb".into(), json!(free_gb));
    doc.insert("disk_low".into(), json!(disk_low(free_gb)));
    doc.insert(
        "dnd".into(),
        json!({
            "supported": dnd_supported(),
            "active": dnd_is_on().unwrap_or(false),
            "backend": dnd_backend(),
        }),
    );
    doc.insert("record_dir".into(), json!(record_output_dir()));
    doc.insert("record_dir_ok".into(), json!(record_dir_ok()));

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

/* ---------------- selftest ---------------- */

const HUD_HTTP_PORT: u16 = 4456;
const MCP_SCHEMA_LIMIT: usize = 900;

/// Count LISTEN sockets (state `0A`) bound to `port` in /proc/net/tcp[6] text.
pub fn count_listening_port(proc_net_tcp: &str, port: u16) -> usize {
    let hex_port = format!("{port:04X}");
    proc_net_tcp
        .lines()
        .skip(1)
        .filter(|line| {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 4 || !cols[3].eq_ignore_ascii_case("0A") {
                return false;
            }
            cols[1]
                .rsplit_once(':')
                .is_some_and(|(_, p)| p.eq_ignore_ascii_case(&hex_port))
        })
        .count()
}

/// Listening sockets on the HUD HTTP port (:4456) across tcp + tcp6.
pub fn hud_listening_sockets() -> usize {
    ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .map(|text| count_listening_port(&text, HUD_HTTP_PORT))
        .sum()
}

struct SelftestCheck {
    name: &'static str,
    ok: bool,
    detail: String,
}

fn selftest_scorecard(
    checks: &[SelftestCheck],
    mcp_schema_bytes: Option<usize>,
    disk_free_gb: Option<f64>,
    zero_hud_ports: bool,
) -> Value {
    let ok = !checks.is_empty() && checks.iter().all(|c| c.ok);
    let list: Vec<Value> = checks
        .iter()
        .map(|c| json!({"name": c.name, "ok": c.ok, "detail": c.detail}))
        .collect();
    json!({
        "ok": ok,
        "checks": list,
        "mcp_schema_bytes": mcp_schema_bytes,
        "disk_free_gb": disk_free_gb,
        "zero_hud_ports": zero_hud_ports,
    })
}

fn check_setup_dry_run() -> Result<String, String> {
    let (success, text) = run_sibling("obs-rust", &["setup", "--dry-run"])?;
    if !success {
        return Err(format!(
            "obs-rust setup --dry-run exited non-zero: {}",
            truncate_chars(&text, 160)
        ));
    }
    let v: Value = serde_json::from_str(text.trim()).map_err(|e| format!("invalid JSON: {e}"))?;
    for key in ["portal_dropin_active", "hud_binary_present", "mcp_ready"] {
        if !v.get(key).is_some_and(|x| x.is_boolean()) {
            return Err(format!("missing boolean `{key}`"));
        }
    }
    Ok(format!(
        "portal_dropin_active={} hud_binary_present={} mcp_ready={}",
        v["portal_dropin_active"], v["hud_binary_present"], v["mcp_ready"]
    ))
}

struct McpProbe {
    schema_bytes: usize,
    tool_count: usize,
    has_ctl: bool,
    has_help: bool,
    initialized: bool,
    help_ok: bool,
}

fn probe_mcp_stdio() -> Result<McpProbe, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let mut child = Command::new(&exe)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn {} mcp: {e}", exe.display()))?;
    let input = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"obs_help\",\"arguments\":{}}}\n"
    );
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|e| format!("mcp stdin write: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("mcp wait: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut probe = McpProbe {
        schema_bytes: 0,
        tool_count: 0,
        has_ctl: false,
        has_help: false,
        initialized: false,
        help_ok: false,
    };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let v: Value =
            serde_json::from_str(line).map_err(|e| format!("mcp returned non-JSON line: {e}"))?;
        match v.get("id").and_then(|x| x.as_u64()) {
            Some(1) => {
                probe.initialized = v
                    .pointer("/result/serverInfo/name")
                    .and_then(|x| x.as_str())
                    == Some(MCP_SERVER_NAME);
            }
            Some(2) => {
                probe.schema_bytes = line.len();
                if let Some(tools) = v.pointer("/result/tools").and_then(|x| x.as_array()) {
                    probe.tool_count = tools.len();
                    for t in tools {
                        match t.get("name").and_then(|x| x.as_str()) {
                            Some("obs_ctl") => probe.has_ctl = true,
                            Some("obs_help") => probe.has_help = true,
                            _ => {}
                        }
                    }
                }
            }
            Some(3) => {
                let t = v
                    .pointer("/result/content/0/text")
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                probe.help_ok = v.get("error").is_none() && t.contains("obs_ctl");
            }
            _ => {}
        }
    }
    Ok(probe)
}

fn selftest() -> i32 {
    let mut checks: Vec<SelftestCheck> = Vec::new();

    // 1. obs-rust setup --dry-run
    let (ok1, detail1) = match check_setup_dry_run() {
        Ok(d) => (true, d),
        Err(e) => (false, e),
    };
    checks.push(SelftestCheck {
        name: "setup_dry_run",
        ok: ok1,
        detail: detail1,
    });

    // 2. obs-ws mcp piped initialize + tools/list + obs_help
    let mut mcp_schema_bytes: Option<usize> = None;
    let (ok2, detail2) = match probe_mcp_stdio() {
        Ok(p) => {
            mcp_schema_bytes = Some(p.schema_bytes);
            let mut errs: Vec<String> = Vec::new();
            if !p.initialized {
                errs.push("initialize failed".into());
            }
            if p.tool_count != 2 {
                errs.push(format!("tool count {} != 2", p.tool_count));
            }
            if p.schema_bytes >= MCP_SCHEMA_LIMIT {
                errs.push(format!(
                    "tools/list {} bytes >= {MCP_SCHEMA_LIMIT}",
                    p.schema_bytes
                ));
            }
            if !p.has_ctl || !p.has_help {
                errs.push("missing obs_ctl/obs_help".into());
            }
            if !p.help_ok {
                errs.push("obs_help failed".into());
            }
            if errs.is_empty() {
                (
                    true,
                    format!("2 tools, tools/list {} bytes, obs_help ok", p.schema_bytes),
                )
            } else {
                (false, errs.join("; "))
            }
        }
        Err(e) => (false, e),
    };
    checks.push(SelftestCheck {
        name: "mcp_stdio",
        ok: ok2,
        detail: detail2,
    });

    // 3. obs-clip list
    let (ok3, detail3) = match run_sibling("obs-clip", &["list"]) {
        Ok((true, text)) => match serde_json::from_str::<Value>(text.trim()) {
            Ok(_) => (true, "exit 0, JSON valid".to_string()),
            Err(e) => (false, format!("invalid JSON: {e}")),
        },
        Ok((false, text)) => (
            false,
            format!(
                "obs-clip list exited non-zero: {}",
                truncate_chars(&text, 160)
            ),
        ),
        Err(e) => (false, e),
    };
    checks.push(SelftestCheck {
        name: "clip_list",
        ok: ok3,
        detail: detail3,
    });

    // 4. disk_free_gb readable
    let disk = disk_free_gb();
    let (ok4, detail4) = match disk {
        Some(gb) => (
            true,
            format!("{gb:.1} GiB free (low={})", disk_low(Some(gb))),
        ),
        None => (false, "df -PB1 failed or unparseable".to_string()),
    };
    checks.push(SelftestCheck {
        name: "disk_free",
        ok: ok4,
        detail: detail4,
    });

    // 5. zero listening HUD HTTP sockets on :4456
    let hud_sockets = hud_listening_sockets();
    let zero_hud_ports = hud_sockets == 0;
    checks.push(SelftestCheck {
        name: "hud_port_free",
        ok: zero_hud_ports,
        detail: format!("{hud_sockets} listening socket(s) on :{HUD_HTTP_PORT}"),
    });

    let card = selftest_scorecard(&checks, mcp_schema_bytes, disk, zero_hud_ports);
    let all_ok = card["ok"].as_bool().unwrap_or(false);
    println!("{card}");
    if all_ok {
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

const OBS_CTL_DESC: &str = "OBS control: status, audio, doctor, repair, record, pause, cover, stream, replay, scene, chapter, preview, window, clip (incl. bundle/captions). Pass arg/args; see obs_help.";
const OBS_HELP_DESC: &str = "Show terse obs_ctl usage and examples.";

const OBS_HELP: &str = "\
obs_ctl — one dispatcher for OBS-Studio-Rust. Args: {op, arg?, args?}
ops:
  status                     JSON snapshot (reachable, record, stats, scene, capture, audio, disk)
  audio [name]               list audio inputs + mute states (omit arg); mute/unmute input
                             (arg) with args {muted:true|false}, omitted toggles
  doctor                     diagnostics (portal staleness, capture, GPU, paths, disk)
  repair                     restart stale portal, fit capture, open picker if 0x0
  record [start|stop|toggle] recording control (arg defaults to toggle;
                             args {demo:true} toggles mako DND + demo-dnd.active marker;
                             args {force:true} bypasses the <10 GiB low-disk guard)
  pause                      toggle record pause
  cover [on|off|toggle|status] privacy cover: snapshot scene + audio mutes, switch to
                             black Cover scene, mute all audio (recording keeps rolling;
                             args {pause:true} also pauses an active recording); off/status
                             restores the saved scene + exact mute states
  stream [start|stop|toggle|state] stream control (default state: outputActive,
                             outputReconnecting, outputTimecode, outputDuration,
                             outputCongestion, outputBytes, outputSkippedFrames, outputTotalFrames)
  replay [start|stop|toggle|save|state|last] replay buffer control (state: {outputActive} from
                             GetReplayBufferStatus; save returns saved_path from GetLastReplayBufferReplay)
  scene [name]               switch scene (omit arg to list scenes); args {list_sources:true}
                             lists sources of current/scene arg as [{id,name,enabled}];
                             args {toggle_item_id:N, enabled?:bool} shows/hides a scene item
  chapter <label>            insert a recording chapter marker
  preview [out.png]          save 960px PNG of program scene (default state dir obs-preview.png)
  window <action> [value]    open|close|move|hud; size small|medium|large|full|+|-; zoom +|-|0|N
                             (hud launches the obs-studio-hud desktop HUD if installed)
  clip <op> [path]           list|probe|remux|web|vertical|blur|sheet|autocut|trim|bundle|captions
                             args: {op, path?, region? (x:y:w:h for blur), res? (web 720|1080|1440|2160),
                                    start?, end? (trim SS|MM:SS|HH:MM:SS), web? (autocut/trim bool),
                                    vertical? (bundle bool), burn? (captions bool), model? (captions path)}
  apply_profile [preset]     write encoder preset vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440
                             (default x264-1080 gameplay-safe; vaapi-hevc = no-game iGPU path;
                             x264-1440 = desktop/demo 1440p capture on a quiet machine)
                             into the active profile; args {preset?, dry_run?}; refuses while OBS runs
examples:
  {op:\"status\"}
  {op:\"audio\"}
  {op:\"audio\", arg:\"Mic/Aux\", args:{muted:true}}
  {op:\"record\", arg:\"start\"}
  {op:\"cover\", arg:\"toggle\"}
  {op:\"cover\", arg:\"on\", args:{pause:true}}
  {op:\"cover\", arg:\"status\"}
  {op:\"stream\", arg:\"state\"}
  {op:\"replay\", arg:\"save\"}
  {op:\"scene\", arg:\"Demo\"}
  {op:\"scene\", args:{list_sources:true}}
  {op:\"scene\", args:{toggle_item_id:4, enabled:false}}
  {op:\"chapter\", arg:\"intro\"}
  {op:\"window\", args:{action:\"size\", value:\"medium\"}}
  {op:\"window\", arg:\"hud\"}
  {op:\"record\", arg:\"start\", args:{demo:true}}
  {op:\"clip\", args:{op:\"web\", path:\"clip.mkv\", res:1080}}
  {op:\"clip\", args:{op:\"autocut\", path:\"clip.mkv\"}}
  {op:\"clip\", args:{op:\"bundle\", path:\"clip.mkv\", vertical:true}}
  {op:\"clip\", args:{op:\"captions\", path:\"clip.mkv\", burn:true}}
  {op:\"clip\", args:{op:\"trim\", path:\"clip.mkv\", start:\"00:05\", end:\"01:10\"}}
  {op:\"apply_profile\", args:{preset:\"vaapi-hevc\", dry_run:true}}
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

/// Optional boolean flag for mute ops: absent/null -> None (toggle).
fn parse_mute_arg(v: &Value, key: &str) -> Result<Option<bool>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(Value::String(s)) => Ok(Some(matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes" | "on"
        ))),
        Some(Value::Number(n)) => Ok(Some(n.as_i64() == Some(1))),
        Some(_) => Err(format!("`{key}` must be a boolean")),
    }
}

/// Lenient boolean flag (`true`/`"true"`/`1`), false when absent.
fn arg_bool(args: &Value, key: &str) -> bool {
    match args.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => truthy_value(s),
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        _ => false,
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
    Audio,
    Doctor,
    Repair,
    Record,
    Pause,
    Cover,
    Stream,
    Replay,
    Scene,
    Chapter,
    Preview,
    Window,
    Clip,
    ApplyProfile,
}

fn ctl_op(op: &str) -> Option<CtlOp> {
    match op.trim().to_lowercase().as_str() {
        "status" => Some(CtlOp::Status),
        "audio" => Some(CtlOp::Audio),
        "doctor" => Some(CtlOp::Doctor),
        "repair" => Some(CtlOp::Repair),
        "record" => Some(CtlOp::Record),
        "pause" => Some(CtlOp::Pause),
        "cover" => Some(CtlOp::Cover),
        "stream" => Some(CtlOp::Stream),
        "replay" => Some(CtlOp::Replay),
        "scene" => Some(CtlOp::Scene),
        "chapter" => Some(CtlOp::Chapter),
        "preview" => Some(CtlOp::Preview),
        "window" => Some(CtlOp::Window),
        "clip" => Some(CtlOp::Clip),
        "apply_profile" | "apply-profile" => Some(CtlOp::ApplyProfile),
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
                        "enum": ["status", "audio", "doctor", "repair", "record", "pause", "cover", "stream", "replay", "scene", "chapter", "preview", "window", "clip", "apply_profile"]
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

/// MCP repair: run `repair_portal(true)` (which calls `ensure_portal_fresh()`)
/// BEFORE the WS connect attempt; when OBS is offline return the clean
/// portal-aware `repair_offline_message(restarted)` instead of a raw transport error.
fn mcp_repair(session: &mut McpSession) -> Result<String, String> {
    let portal = repair_portal(true);
    match session.with_ws(|ws| repair_session_with_portal(ws, &portal)) {
        Ok(v) => Ok(v.to_string()),
        Err(e) if is_transport_error(&e) || e.contains("obs-websocket connect failed") => {
            Err(repair_offline_message(portal.restarted).to_string())
        }
        Err(e) => Err(e),
    }
}

/// MCP status: full HUD `get_state` 1:1 telemetry (audio, disk_free_gb,
/// disk_low, profile, encoder, whisper_ready); offline returns the same schema.
fn mcp_status(session: &mut McpSession) -> Result<String, String> {
    match session.with_ws(state_snapshot_status_with) {
        Ok(v) => Ok(v.to_string()),
        Err(e) if is_transport_error(&e) || e.contains("obs-websocket connect failed") => {
            Ok(state_snapshot_status_offline().to_string())
        }
        Err(e) => Err(e),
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

/// `obs_ctl scene` modes: list/switch scenes (default), list sources of a
/// scene, or show/hide a source item in the current scene.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SceneCtl {
    Switch {
        scene: Option<String>,
    },
    ListSources {
        scene: Option<String>,
    },
    ToggleSource {
        item_id: i64,
        enabled: Option<bool>,
        name: Option<String>,
    },
}

fn parse_scene_ctl(sub: &Value, arg: Option<&str>) -> Result<SceneCtl, String> {
    let scene_arg = arg_str(sub, "name")
        .or_else(|| arg_str(sub, "scene"))
        .or_else(|| arg.map(str::to_string))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if arg_bool(sub, "list_sources") {
        return Ok(SceneCtl::ListSources { scene: scene_arg });
    }
    if let Some(v) = sub.get("toggle_item_id") {
        let item_id = match v {
            Value::Number(n) => n.as_i64().filter(|i| *i >= 0),
            Value::String(s) => s.trim().parse::<i64>().ok().filter(|i| *i >= 0),
            _ => None,
        }
        .ok_or_else(|| "scene toggle_item_id must be a non-negative integer".to_string())?;
        let enabled = parse_mute_arg(sub, "enabled")?;
        let name = arg_str(sub, "name")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        return Ok(SceneCtl::ToggleSource {
            item_id,
            enabled,
            name,
        });
    }
    Ok(SceneCtl::Switch { scene: scene_arg })
}

fn mcp_scene(session: &mut McpSession, sub: &Value, arg: Option<&str>) -> Result<String, String> {
    match parse_scene_ctl(sub, arg)? {
        SceneCtl::Switch { scene } => session
            .with_ws(|ws| scene_action_with(ws, scene.as_deref()))
            .map(|v| v.to_string()),
        SceneCtl::ListSources { scene } => session
            .with_ws(|ws| {
                let scene = match scene.as_deref() {
                    Some(s) => s.to_string(),
                    None => current_scene_name(ws)?,
                };
                let items = scene_sources(ws, &scene)?;
                Ok(json!({"ok": true, "scene": scene, "sources": items}))
            })
            .map(|v| v.to_string()),
        SceneCtl::ToggleSource {
            item_id,
            enabled,
            name,
        } => session
            .with_ws(|ws| {
                let scene = current_scene_name(ws)?;
                let items = scene_sources(ws, &scene)?;
                let (listed_name, current) = find_scene_source(&items, item_id)
                    .ok_or_else(|| format!("scene item {item_id} not found in scene {scene}"))?;
                let target = enabled.unwrap_or(!current);
                let name = name.clone().unwrap_or(listed_name);
                let mut val = set_source_enabled(ws, &scene, item_id, target)?;
                let detail = format!("{} {name}", if target { "Shown" } else { "Hidden" });
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("scene".into(), json!(scene));
                    obj.insert("name".into(), json!(name));
                    obj.insert("detail".into(), json!(detail));
                }
                Ok(val)
            })
            .map(|v| v.to_string()),
    }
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
        CtlOp::Status => mcp_status(session),
        CtlOp::Audio => match arg.filter(|a| !a.trim().is_empty()) {
            None => session.with_ws(audio_inputs).map(|v| json!(v).to_string()),
            Some(name) => {
                let muted = parse_mute_arg(&sub, "muted")?;
                session
                    .with_ws(|ws| toggle_input_mute(ws, &name, muted))
                    .map(|v| v.to_string())
            }
        },
        CtlOp::Doctor => Ok(mcp_doctor(session)),
        CtlOp::Repair => mcp_repair(session),
        CtlOp::Record => {
            let mode = arg_str(&sub, "action")
                .or_else(|| arg_str(&sub, "mode"))
                .or(arg)
                .unwrap_or_else(|| "toggle".into());
            let mode = mode.trim().to_string();
            let demo = demo_dnd_enabled(&sub) || demo_dnd_enabled(args);
            let force = arg_bool(&sub, "force") || arg_bool(args, "force");
            session
                .with_ws(|ws| record_action_with_demo_force(ws, &mode, demo, force))
                .map(|v| v.to_string())
        }
        CtlOp::Pause => session
            .with_ws(|ws| record_action_with_demo_force(ws, "pause", false, false))
            .map(|v| v.to_string()),
        CtlOp::Cover => {
            let mode = arg_str(&sub, "action")
                .or_else(|| arg_str(&sub, "mode"))
                .or(arg)
                .unwrap_or_else(|| "status".into());
            let mode = mode.trim().to_string();
            parse_cover_mode(Some(&mode))?;
            let pause = arg_bool(&sub, "pause") || arg_bool(args, "pause");
            session
                .with_ws(|ws| cover_action_with(ws, &mode, pause))
                .map(|v| v.to_string())
        }
        CtlOp::Stream => {
            let mode = arg_str(&sub, "action")
                .or_else(|| arg_str(&sub, "mode"))
                .or(arg)
                .unwrap_or_else(|| "state".into());
            let mode = mode.trim().to_string();
            session
                .with_ws(|ws| stream_action_with(ws, &mode))
                .map(|v| v.to_string())
        }
        CtlOp::Replay => {
            let mode = arg_str(&sub, "action")
                .or_else(|| arg_str(&sub, "mode"))
                .or(arg)
                .unwrap_or_else(|| "state".into());
            let mode = mode.trim().to_string();
            session
                .with_ws(|ws| replay_action_with(ws, &mode))
                .map(|v| v.to_string())
        }
        CtlOp::Scene => mcp_scene(session, &sub, arg.as_deref()),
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
        CtlOp::ApplyProfile => {
            let preset = arg_str(&sub, "preset")
                .or_else(|| arg_str(args, "preset"))
                .or(arg)
                .unwrap_or_default();
            let dry_run = arg_bool(&sub, "dry_run") || arg_bool(args, "dry_run");
            apply_profile(preset.trim(), dry_run).map(|v| v.to_string())
        }
    }
}

fn mcp_call_tool(session: &mut McpSession, name: &str, args: &Value) -> Result<String, String> {
    match name {
        "obs_help" => Ok(OBS_HELP.to_string()),
        "obs_ctl" => mcp_ctl(session, args),
        "obs_doctor" => Ok(mcp_doctor(session)),
        "obs_repair" => mcp_repair(session),
        "obs_status" => mcp_status(session),
        "obs_record" => {
            let mode = arg_str(args, "action")
                .or_else(|| arg_str(args, "arg"))
                .or_else(|| arg_str(args, "mode"))
                .unwrap_or_else(|| "toggle".into());
            let mode = mode.trim().to_string();
            let demo = demo_dnd_enabled(args);
            let force = arg_bool(args, "force");
            session
                .with_ws(|ws| record_action_with_demo_force(ws, &mode, demo, force))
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
       start-record|stop-record|chapter <label>|pause|stream [start|stop|toggle|state]|\n\
       replay [start|stop|toggle|save|state|last]|cover [on|off|toggle|status] [--pause]|scene [name]|sources [scene]|source-toggle <item_id> [--on|--off]|\n\
       mute [input] [--on|--off]|req <Type> [json]|doctor|selftest|repair|preview [out.png]|mcp [--full]]";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("info");
    if cmd == "doctor" {
        std::process::exit(doctor(args.get(2).map(String::as_str)));
    }
    if cmd == "selftest" {
        std::process::exit(selftest());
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
    fn cover_cli_arg_parsing() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        assert_eq!(
            parse_cover_cli(&s(&[])).unwrap(),
            ("status".to_string(), false)
        );
        assert_eq!(
            parse_cover_cli(&s(&["on"])).unwrap(),
            ("on".to_string(), false)
        );
        assert_eq!(
            parse_cover_cli(&s(&["toggle", "--pause"])).unwrap(),
            ("toggle".to_string(), true)
        );
        assert_eq!(
            parse_cover_cli(&s(&["--pause", "off"])).unwrap(),
            ("off".to_string(), true)
        );
        assert_eq!(
            parse_cover_cli(&s(&["status"])).unwrap(),
            ("status".to_string(), false)
        );
        assert!(parse_cover_cli(&s(&["bogus"])).is_err());
        assert!(parse_cover_cli(&s(&["on", "off"])).is_err());
        assert!(parse_cover_cli(&s(&["--nope"])).is_err());
        assert!(OBS_HELP.contains("cover"));
    }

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
    fn settings_redaction_drops_restore_token() {
        let rd = json!({
            "inputKind": "pipewire-screen-capture-source",
            "inputSettings": {
                "RestoreToken": "dummy-restore-value-123",
                "ShowCursor": true,
                "RestorePolicy": "1"
            }
        });
        let (safe, keys) = redact_input_settings_response(&rd);
        let printed = safe.to_string();
        assert!(
            !printed.contains("dummy-restore-value-123"),
            "secret value leaked: {printed}"
        );
        assert!(safe["inputSettings"].get("RestoreToken").is_none());
        assert_eq!(keys, vec!["RestoreToken".to_string()]);
        assert_eq!(safe["redacted_settings_keys"][0], "RestoreToken");
        assert_eq!(safe["inputSettings"]["ShowCursor"], true);
        assert_eq!(safe["inputSettings"]["RestorePolicy"], "1");

        // Non-secret settings are unchanged.
        let clean = json!({"inputSettings": {"ShowCursor": false}});
        let (safe2, keys2) = redact_input_settings_response(&clean);
        assert!(keys2.is_empty());
        assert_eq!(safe2["inputSettings"]["ShowCursor"], false);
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
        assert!(props["op"]["enum"].as_array().unwrap().len() == 15);
        assert!(props["op"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("cover")));
        assert!(props["op"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("audio")));
        assert!(props["op"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("stream")));
        assert!(props["op"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("replay")));
        assert!(props["op"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("apply_profile")));
        assert!(props["arg"].is_object());
        assert!(props["args"].is_object());

        let raw = mcp_handle_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            false,
            &mut McpSession::new(),
        )
        .unwrap();
        assert!(
            raw.len() < 900,
            "tools/list response is {} bytes (limit 900)",
            raw.len()
        );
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
        assert!(text.contains("default x264-1080"), "{text}");
        assert!(text.contains("vaapi-hevc = no-game iGPU path"), "{text}");
        assert!(text.contains("x264-1080|x264-1440"), "{text}");
        assert!(
            text.contains("x264-1440 = desktop/demo 1440p capture on a quiet machine"),
            "{text}"
        );
        assert!(text.contains("stream [start|stop|toggle|state]"), "{text}");
        assert!(
            text.contains("replay [start|stop|toggle|save|state|last]"),
            "{text}"
        );
        assert!(text.contains("saved_path"), "{text}");
        assert!(USAGE.contains("stream [start|stop|toggle|state]"));
        assert!(USAGE.contains("replay [start|stop|toggle|save|state|last]"));
        assert!(!text.contains("default vaapi-hevc"), "{text}");
        let r = rpc_call(
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"obs_help","arguments":{}}}"#,
            false,
        );
        let t = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(t.contains("obs_ctl"));
        assert!(r.get("isError").is_none());
    }

    #[test]
    fn mcp_scene_ctl_parses_sources_and_toggles() {
        assert_eq!(
            parse_scene_ctl(&json!({}), None).unwrap(),
            SceneCtl::Switch { scene: None }
        );
        assert_eq!(
            parse_scene_ctl(&json!({}), Some("Demo")).unwrap(),
            SceneCtl::Switch {
                scene: Some("Demo".into())
            }
        );
        assert_eq!(
            parse_scene_ctl(&json!({"name": "Game"}), None).unwrap(),
            SceneCtl::Switch {
                scene: Some("Game".into())
            }
        );
        assert_eq!(
            parse_scene_ctl(&json!({"list_sources": true}), None).unwrap(),
            SceneCtl::ListSources { scene: None }
        );
        assert_eq!(
            parse_scene_ctl(&json!({"list_sources": "true", "scene": "Demo"}), None).unwrap(),
            SceneCtl::ListSources {
                scene: Some("Demo".into())
            }
        );
        assert_eq!(
            parse_scene_ctl(&json!({"list_sources": true}), Some("Main")).unwrap(),
            SceneCtl::ListSources {
                scene: Some("Main".into())
            }
        );
        assert_eq!(
            parse_scene_ctl(&json!({"toggle_item_id": 4}), None).unwrap(),
            SceneCtl::ToggleSource {
                item_id: 4,
                enabled: None,
                name: None
            }
        );
        assert_eq!(
            parse_scene_ctl(
                &json!({"toggle_item_id": "7", "enabled": false, "name": " Webcam "}),
                None
            )
            .unwrap(),
            SceneCtl::ToggleSource {
                item_id: 7,
                enabled: Some(false),
                name: Some("Webcam".into())
            }
        );
        assert_eq!(
            parse_scene_ctl(&json!({"toggle_item_id": 1, "enabled": "on"}), None).unwrap(),
            SceneCtl::ToggleSource {
                item_id: 1,
                enabled: Some(true),
                name: None
            }
        );

        for bad in [
            json!({"toggle_item_id": -1}),
            json!({"toggle_item_id": "x"}),
            json!({"toggle_item_id": 1.5}),
        ] {
            assert!(parse_scene_ctl(&bad, None).is_err(), "{bad} should fail");
        }
        assert!(
            parse_scene_ctl(&json!({"toggle_item_id": 2, "enabled": {"bad": 1}}), None).is_err()
        );

        // Validation errors surface through obs_ctl before any websocket connect.
        let mut session = McpSession::new();
        let err = mcp_ctl(
            &mut session,
            &json!({"op": "scene", "args": {"toggle_item_id": -1}}),
        )
        .unwrap_err();
        assert!(err.contains("non-negative"), "{err}");
        let err = mcp_ctl(
            &mut session,
            &json!({"op": "scene", "args": {"toggle_item_id": 2, "enabled": {"bad": 1}}}),
        )
        .unwrap_err();
        assert!(err.contains("boolean"), "{err}");

        assert!(OBS_HELP.contains("list_sources"));
        assert!(OBS_HELP.contains("toggle_item_id"));
    }

    #[test]
    fn mcp_obs_ctl_dispatches_every_op() {
        assert_eq!(ctl_op("status"), Some(CtlOp::Status));
        assert_eq!(ctl_op("audio"), Some(CtlOp::Audio));
        assert_eq!(ctl_op("doctor"), Some(CtlOp::Doctor));
        assert_eq!(ctl_op("repair"), Some(CtlOp::Repair));
        assert_eq!(ctl_op("record"), Some(CtlOp::Record));
        assert_eq!(ctl_op("pause"), Some(CtlOp::Pause));
        assert_eq!(ctl_op("stream"), Some(CtlOp::Stream));
        assert_eq!(ctl_op("replay"), Some(CtlOp::Replay));
        assert_eq!(ctl_op(" STREAM "), Some(CtlOp::Stream));
        assert_eq!(ctl_op("scene"), Some(CtlOp::Scene));
        assert_eq!(ctl_op("chapter"), Some(CtlOp::Chapter));
        assert_eq!(ctl_op("preview"), Some(CtlOp::Preview));
        assert_eq!(ctl_op("window"), Some(CtlOp::Window));
        assert_eq!(ctl_op("clip"), Some(CtlOp::Clip));
        assert_eq!(ctl_op("apply_profile"), Some(CtlOp::ApplyProfile));
        assert_eq!(ctl_op("apply-profile"), Some(CtlOp::ApplyProfile));
        assert_eq!(ctl_op(" APPLY_PROFILE "), Some(CtlOp::ApplyProfile));
        assert_eq!(ctl_op(" STATUS "), Some(CtlOp::Status));
        assert_eq!(ctl_op("bogus"), None);

        // apply_profile is wired: unknown presets fail validation before any
        // filesystem work; boolean flags parse leniently.
        let mut apply_session = McpSession::new();
        let err = mcp_ctl(
            &mut apply_session,
            &json!({"op": "apply_profile", "args": {"preset": "bogus", "dry_run": true}}),
        )
        .unwrap_err();
        assert!(err.contains("unknown preset"), "{err}");
        let err = mcp_ctl(
            &mut apply_session,
            &json!({"op": "apply-profile", "arg": "nope"}),
        )
        .unwrap_err();
        assert!(err.contains("unknown preset"), "{err}");
        assert!(arg_bool(&json!({"dry_run": true}), "dry_run"));
        assert!(arg_bool(&json!({"dry_run": "true"}), "dry_run"));
        assert!(arg_bool(&json!({"dry_run": 1}), "dry_run"));
        assert!(!arg_bool(&json!({"dry_run": false}), "dry_run"));
        assert!(!arg_bool(&json!({}), "dry_run"));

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
        let err = mcp_ctl(
            &mut session,
            &json!({"op": "audio", "arg": "Mic/Aux", "args": {"muted": {"bad": 1}}}),
        )
        .unwrap_err();
        assert!(err.contains("must be a boolean"));
        assert_eq!(
            parse_mute_arg(&json!({"muted": true}), "muted").unwrap(),
            Some(true)
        );
        assert_eq!(
            parse_mute_arg(&json!({"muted": "off"}), "muted").unwrap(),
            Some(false)
        );
        assert_eq!(
            parse_mute_arg(&json!({"muted": 0}), "muted").unwrap(),
            Some(false)
        );
        assert_eq!(parse_mute_arg(&json!({}), "muted").unwrap(), None);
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

    #[test]
    fn proc_net_tcp_parser_counts_listening_port() {
        let sample = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1168 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 100 1 0000000000000000 100 0 0 10 0
   1: 0100007F:1168 00000000:0000 01 00000000:00000000 00:00000000 00000000  1000        0 101 1 0000000000000000 100 0 0 10 0
   2: 0100007F:1169 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 102 1 0000000000000000 100 0 0 10 0
   3: 00000000000000000000000000000000:1168 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 103 1 0000000000000000 100 0 0 10 0
";
        // 0x1168 == 4456: one IPv4 + one IPv6 LISTEN socket; state 01 is not listening.
        assert_eq!(count_listening_port(sample, 4456), 2);
        assert_eq!(count_listening_port(sample, 4457), 1);
        assert_eq!(count_listening_port(sample, 4455), 0);
        assert_eq!(count_listening_port("", 4456), 0);
        assert_eq!(count_listening_port("header\n", 4456), 0);
        assert_eq!(HUD_HTTP_PORT, 4456);
        assert_eq!(format!("{:04X}", HUD_HTTP_PORT), "1168");
    }

    #[test]
    fn selftest_scorecard_aggregates_checks() {
        let mk = |name: &'static str, ok: bool| SelftestCheck {
            name,
            ok,
            detail: String::new(),
        };
        let all_ok = selftest_scorecard(
            &[mk("a", true), mk("b", true)],
            Some(589),
            Some(1436.2),
            true,
        );
        assert_eq!(all_ok["ok"], true);
        assert_eq!(all_ok["checks"].as_array().unwrap().len(), 2);
        assert_eq!(all_ok["mcp_schema_bytes"], 589);
        assert_eq!(all_ok["disk_free_gb"], 1436.2);
        assert_eq!(all_ok["zero_hud_ports"], true);

        let failed = selftest_scorecard(&[mk("a", true), mk("b", false)], Some(1200), None, false);
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["checks"][0]["ok"], true);
        assert_eq!(failed["checks"][1]["ok"], false);
        assert_eq!(failed["checks"][1]["name"], "b");
        assert_eq!(failed["disk_free_gb"], Value::Null);
        assert_eq!(failed["zero_hud_ports"], false);

        let empty = selftest_scorecard(&[], None, None, true);
        assert_eq!(empty["ok"], false);
    }
}
