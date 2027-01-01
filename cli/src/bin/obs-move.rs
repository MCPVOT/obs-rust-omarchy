//! obs-move — cycle the OBS-Studio-Rust window across Hyprland monitors,
//! re-centring it on the target monitor (transform-aware, any layout).
//!
//! Order: `left_monitor`/`right_monitor` from config.toml when both name live
//! monitors, otherwise every monitor sorted left-to-right by `(x, y, id)`.
//! Workspace: the target monitor's active workspace, or `dock_workspace` from
//! config.toml when landing on the left/dock monitor.
use obs_rust_cli::{config_get, hypr_dispatch, hypr_env, hypr_json, OBS_CLASS};
use serde_json::Value;
use std::time::Duration;

fn name_of(m: &Value) -> &str {
    m.get("name").and_then(|v| v.as_str()).unwrap_or("")
}

fn id_of(m: &Value) -> i64 {
    m.get("id").and_then(|v| v.as_i64()).unwrap_or(-1)
}

/// Monitors in cycling order: the configured left/right pair when both exist,
/// else all monitors sorted left-to-right.
fn order_monitors(mons: Vec<Value>, left: Option<&str>, right: Option<&str>) -> Vec<Value> {
    if let (Some(l), Some(r)) = (left, right) {
        let (l, r) = (l.trim(), r.trim());
        if !l.is_empty() && !r.is_empty() && l != r {
            let lm = mons.iter().find(|m| name_of(m) == l).cloned();
            let rm = mons.iter().find(|m| name_of(m) == r).cloned();
            if let (Some(lm), Some(rm)) = (lm, rm) {
                return vec![lm, rm];
            }
        }
    }
    let mut v = mons;
    v.sort_by_key(|m| {
        (
            m.get("x").and_then(|x| x.as_i64()).unwrap_or(0),
            m.get("y").and_then(|x| x.as_i64()).unwrap_or(0),
            id_of(m),
        )
    });
    v
}

fn next_index(len: usize, current: usize) -> usize {
    if len == 0 {
        0
    } else {
        (current + 1) % len
    }
}

/// Workspace to move to: `dock_workspace` when landing on the left/dock monitor
/// (and configured), otherwise the target's active workspace.
fn target_workspace(target: &Value, dock: &str, dock_ws: Option<&str>) -> String {
    match (name_of(target) == dock, dock_ws) {
        (true, Some(dw)) => dw.to_string(),
        _ => target
            .pointer("/activeWorkspace/id")
            .and_then(|v| v.as_i64())
            .map(|i| i.to_string())
            .unwrap_or_else(|| "1".to_string()),
    }
}

fn main() {
    hypr_env();
    let clients = hypr_json(&["-j", "clients"]);
    let obs = clients
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|c| c.get("class").and_then(|v| v.as_str()) == Some(OBS_CLASS))
        })
        .cloned();
    let obs = match obs {
        Some(o) => o,
        None => {
            println!("obs-move: OBS not running");
            std::process::exit(1);
        }
    };
    let addr = obs
        .get("address")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let cur_mon = obs.get("monitor").and_then(|v| v.as_i64()).unwrap_or(-1);

    let left = config_get("left_monitor");
    let right = config_get("right_monitor");
    let dock_ws = config_get("dock_workspace");
    let mons = hypr_json(&["-j", "monitors"])
        .as_array()
        .cloned()
        .unwrap_or_default();
    let ordered = order_monitors(mons, left.as_deref(), right.as_deref());
    if ordered.len() < 2 {
        println!(
            "obs-move: need at least 2 monitors (found {})",
            ordered.len()
        );
        std::process::exit(1);
    }
    let idx = ordered
        .iter()
        .position(|m| id_of(m) == cur_mon)
        .unwrap_or(0);
    let target = &ordered[next_index(ordered.len(), idx)];
    let target_id = id_of(target);
    let target_name = name_of(target).to_string();
    let dock = left
        .clone()
        .unwrap_or_else(|| name_of(&ordered[0]).to_string());
    let ws = target_workspace(target, &dock, dock_ws.as_deref());

    let mut tw = target
        .get("width")
        .and_then(|v| v.as_f64())
        .unwrap_or(1920.0);
    let mut th = target
        .get("height")
        .and_then(|v| v.as_f64())
        .unwrap_or(1080.0);
    let tr = target
        .get("transform")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if tr % 2 != 0 {
        std::mem::swap(&mut tw, &mut th);
    }
    let size = obs
        .get("size")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let w = size.first().and_then(|v| v.as_f64()).unwrap_or(tw * 0.5);
    let h = size.get(1).and_then(|v| v.as_f64()).unwrap_or(th * 0.5);
    let tx = (target.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) + ((tw - w) / 2.0).max(0.0))
        as i64;
    let ty = (target.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) + ((th - h) / 2.0).max(0.0))
        as i64;

    hypr_dispatch(&format!(
        "hl.dsp.window.move({{ workspace = \"{ws}\", follow = false, window = \"address:{addr}\" }})"
    ));
    std::thread::sleep(Duration::from_millis(250));
    hypr_dispatch(&format!(
        "hl.dsp.window.move({{ x = {tx}, y = {ty}, window = \"address:{addr}\" }})"
    ));
    hypr_dispatch(&format!("hl.dsp.focus({{ window = \"address:{addr}\" }})"));
    println!(
        "obs-move: {cur_mon} -> {target_id} ({target_name}) ws={ws} at {tx},{ty} size {w}x{h}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mon(id: i64, name: &str, x: i64, y: i64, ws: i64) -> Value {
        json!({
            "id": id, "name": name, "x": x, "y": y,
            "width": 1920, "height": 1080, "transform": 0,
            "activeWorkspace": {"id": ws},
        })
    }

    fn names(v: &[Value]) -> Vec<String> {
        v.iter().map(|m| name_of(m).to_string()).collect()
    }

    #[test]
    fn order_sorts_left_to_right() {
        let mons = vec![
            mon(1, "DP-2", 1920, 0, 5),
            mon(0, "HDMI-A-1", 0, 0, 3),
            mon(2, "DP-3", -1920, 0, 7),
        ];
        assert_eq!(
            names(&order_monitors(mons, None, None)),
            vec!["DP-3", "HDMI-A-1", "DP-2"]
        );
    }

    #[test]
    fn order_prefers_configured_pair() {
        let mons = vec![
            mon(0, "HDMI-A-1", 0, 0, 32),
            mon(1, "DP-1", 1440, 0, 14),
            mon(2, "DP-2", 2880, 0, 9),
        ];
        assert_eq!(
            names(&order_monitors(
                mons.clone(),
                Some("HDMI-A-1"),
                Some("DP-1")
            )),
            vec!["HDMI-A-1", "DP-1"]
        );
        // Unknown plant names fall back to the sorted full list.
        assert_eq!(
            order_monitors(mons.clone(), Some("nope"), Some("DP-1")).len(),
            3
        );
        // Same monitor twice is ignored (no point cycling to itself).
        assert_eq!(
            names(&order_monitors(mons, Some("DP-1"), Some("DP-1"))),
            vec!["HDMI-A-1", "DP-1", "DP-2"]
        );
    }

    #[test]
    fn cycling_wraps_around() {
        assert_eq!(next_index(2, 0), 1);
        assert_eq!(next_index(2, 1), 0);
        assert_eq!(next_index(3, 2), 0);
        assert_eq!(next_index(3, 0), 1);
        assert_eq!(next_index(0, 0), 0);
    }

    #[test]
    fn workspace_uses_dock_override_only_on_dock_monitor() {
        let left = mon(0, "HDMI-A-1", 0, 0, 32);
        let right = mon(1, "DP-1", 1440, 0, 14);
        assert_eq!(target_workspace(&left, "HDMI-A-1", Some("32")), "32");
        assert_eq!(target_workspace(&left, "HDMI-A-1", None), "32");
        assert_eq!(target_workspace(&right, "HDMI-A-1", Some("32")), "14");
        assert_eq!(target_workspace(&left, "HDMI-A-1", Some("99")), "99");
    }
}
