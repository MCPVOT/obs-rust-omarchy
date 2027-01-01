//! obs-size — instant OBS-Studio-Rust window resize + re-center (no restart).
//! Usage: obs-size [--dry] small|medium|large|full|+|-|--help
//!
//! Finds the OBS window via `hyprctl -j clients` and its monitor via
//! `hyprctl -j monitors`, transform-aware (swaps width/height when the monitor
//! transform is odd). Presets are fractions of the logical monitor size:
//! small ~45%x42%, medium ~65%x60%, large ~88%x82%, full ~96%x90% (toggles
//! back to medium when already full); `+`/`-` grow/shrink the current window
//! by 12%, clamped to the monitor.
use obs_rust_cli::resize_obs_window;

const USAGE: &str = "usage: obs-size [--dry] <small|medium|large|full|+|->\n\
  resizes + re-centers the OBS window on its Hyprland monitor (transform-aware)\n\
  presets vs logical monitor: small 45%x42%, medium 65%x60%, large 88%x82%, full 96%x90% (toggles to medium)\n\
  +/- grow or shrink the current window by 12%, clamped to the monitor\n\
  --dry   print the computed JSON without dispatching hyprctl";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    if args
        .iter()
        .any(|a| a == "-h" || a == "--help" || a == "help")
    {
        println!("{USAGE}");
        return;
    }
    let dry = args.iter().any(|a| a == "--dry");
    let Some(preset) = args.iter().find(|a| a.as_str() != "--dry") else {
        eprintln!("obs-size: missing preset\n{USAGE}");
        std::process::exit(2);
    };
    match resize_obs_window(preset, dry) {
        Ok(v) => println!("{v}"),
        Err(e) => {
            eprintln!("obs-size: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use obs_rust_cli::{centered_pos, monitor_logical_size, size_preset_dims};
    use serde_json::json;

    #[test]
    fn presets_against_logical_monitor() {
        let mon = json!({
            "id": 0, "name": "DP-1", "x": 0, "y": 0,
            "width": 2560, "height": 1440, "transform": 0
        });
        let (mw, mh) = monitor_logical_size(&mon);
        assert_eq!((mw, mh), (2560, 1440));
        assert_eq!(
            size_preset_dims("small", mw, mh, 1000, 800).unwrap(),
            ("small".to_string(), 1152, 605)
        );
        assert_eq!(
            size_preset_dims("medium", mw, mh, 1000, 800).unwrap(),
            ("medium".to_string(), 1664, 864)
        );
        assert_eq!(
            size_preset_dims("large", mw, mh, 1000, 800).unwrap(),
            ("large".to_string(), 2253, 1181)
        );
        assert_eq!(
            size_preset_dims("full", mw, mh, 1000, 800).unwrap(),
            ("full".to_string(), 2458, 1296)
        );
        // full is a toggle: at full size it returns medium.
        assert_eq!(
            size_preset_dims("full", mw, mh, 2458, 1296).unwrap(),
            ("medium".to_string(), 1664, 864)
        );
    }

    #[test]
    fn rotated_monitor_swaps_axes_and_centers() {
        let mon = json!({
            "id": 0, "name": "HDMI-A-1", "x": 0, "y": 0,
            "width": 2560, "height": 1440, "transform": 1
        });
        let (mw, mh) = monitor_logical_size(&mon);
        assert_eq!((mw, mh), (1440, 2560));
        let (_, w, h) = size_preset_dims("medium", mw, mh, 1220, 900).unwrap();
        assert_eq!((w, h), (936, 1536));
        assert_eq!(centered_pos(0, 0, mw, mh, w, h), (252, 512));
        // Even transforms do not swap; odd transforms swap.
        let t2 = json!({"width": 1920, "height": 1080, "transform": 2});
        assert_eq!(monitor_logical_size(&t2), (1920, 1080));
        let t3 = json!({"width": 1920, "height": 1080, "transform": 3});
        assert_eq!(monitor_logical_size(&t3), (1080, 1920));
    }

    #[test]
    fn plus_minus_step_is_clamped() {
        let (_, w, h) = size_preset_dims("+", 2560, 1440, 1000, 800).unwrap();
        assert_eq!((w, h), (1120, 896));
        let (_, w, h) = size_preset_dims("-", 2560, 1440, 1000, 800).unwrap();
        assert_eq!((w, h), (880, 704));
        // Cannot grow past the monitor.
        let (_, w, h) = size_preset_dims("+", 1000, 800, 950, 760).unwrap();
        assert_eq!((w, h), (1000, 800));
        // Cannot shrink below the 320x200 floor.
        let (_, w, h) = size_preset_dims("-", 2560, 1440, 100, 100).unwrap();
        assert_eq!((w, h), (320, 200));
        assert!(size_preset_dims("huge", 2560, 1440, 1, 1).is_err());
    }
}
