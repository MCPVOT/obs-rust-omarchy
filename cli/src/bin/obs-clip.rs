//! obs-clip — VAAPI post-production helper for OBS-Studio-Rust recordings.
//! Usage: obs-clip list | probe <file> | remux <file> | web <file> [--res 1080] [--max-mb N] [--copy] |
//!        gif <file> [--fps 15] [--width 960] [--start S] [--end E] [--copy] |
//!        vertical <file> | blur <file> [<x:y:w:h>] [--box x:y:w:h[@start-end]]... [--pick] | sheet <file> |
//!        autocut <file> [--web] | trim <file> <start> <end> [--web] |
//!        bundle <file> [--vertical] | captions <file> [--burn] [--model <path>] |
//!        replay-quick [--last 20] [--max-mb 8] [--copy]
//!
//! Heavy VAAPI transcodes refuse to start when the CPU package temperature is
//! within 2 °C of `thermal_guard_c` (config.toml, default 87 °C).
use obs_rust_cli::{
    config_get, copy_to_clipboard, declared_model, discover_whisper_bin, env_nonempty,
    expand_tilde, list_clips, load_chapters_sidecar, path_dirs_from, replay_action_with, tctl_c,
    videos_dir, Ws,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

const USAGE: &str =
    "usage: obs-clip <list|probe|remux|web|gif|vertical|blur|sheet|autocut|trim|bundle|captions|replay-quick> ...\n\
  list                        JSON listing of clips in videos_dir (newest first)\n\
  probe <file>                ffprobe JSON (-show_format -show_streams)\n\
  remux <file>                lossless -c copy -> <stem>.mp4 (faststart)\n\
  web <file> [--res 1080] [--max-mb N] [--copy]\n\
                              h264_vaapi 1080p (720|1080|1440|2160) -> <stem>-web.mp4\n\
                              --max-mb N: size-capped bitrate from ffprobe duration\n\
  gif <file> [--fps 15] [--width 960] [--start S] [--end E] [--copy]\n\
                              2-pass palettegen/paletteuse GIF -> <stem>.gif\n\
  vertical <file>             9:16 center crop, h264_vaapi 1080x1920 -> <stem>-vertical.mp4\n\
  blur <file> [<x:y:w:h>] [--box x:y:w:h[@start-end]]... [--pick]
                              boxblur=16:2 overlay(s) + h264_vaapi -> <stem>-redacted.mp4\n\
  sheet <file>                contact sheet fps=1/10,scale=480:-1,tile=4x3 -> <stem>-sheet.png\n\
  autocut <file> [--web]      drop RETAKE takes (chapters from <stem>.chapters.json or\n\
                              ffprobe); lossless -c copy -> <stem>-clean.mkv\n\
                              (--web: h264_vaapi 1080p -> <stem>-clean-web.mp4)\n\
  trim <file> <start> <end> [--web]\n\
                              lossless stream-copy trim -> <stem>-trim.mp4\n\
                              (--web: h264_vaapi 1080p -> <stem>-trim-web.mp4)\n\
                              timestamps: SS | MM:SS | HH:MM:SS with optional .ms\n\
  bundle <file> [--vertical]  one-command showcase publisher: autocuts RETAKEs, then\n\
                              <stem>-web.mp4 + <stem>-sheet.png + rebased <stem>-chapters.md\n\
                              (--vertical also -> <stem>-vertical.mp4); prints JSON manifest\n\
  captions <file> [--burn] [--model <path>]\n\
                              whisper.cpp -> <stem>.srt; --burn also -> <stem>-captioned.mp4\n\
  replay-quick [--last 20] [--max-mb 8] [--copy]\n\
                              replay save -> trim last N s -> size-capped MP4 -> path\n\
  --copy (web/gif/replay-quick): explicit wl-copy -t text/uri-list of the output path";

const VAAPI_DEVICE: &str = "/dev/dri/renderD128";
/// Audio bitrate budget used by `--max-mb` size-cap math (AAC 192 kbps).
const AUDIO_KBPS: u32 = 192;

const GIF_HELP: &str =
    "usage: obs-clip gif <file> [--fps 15] [--width 960] [--start S] [--end E] [--copy]\n\
  two-pass palettegen/paletteuse GIF -> <stem>.gif (thermal_guard_c checked)\n\
  --copy: also copy the output file:// URI to the clipboard (wl-copy -t text/uri-list)";

const REPLAY_QUICK_HELP: &str = "usage: obs-clip replay-quick [--last 20] [--max-mb 8] [--copy]\n\
  replay save -> trim last N s -> size-capped 1080p H.264 MP4 -> prints the final path\n\
  --copy: also copy the output file:// URI to the clipboard (wl-copy -t text/uri-list)";

fn fail_json(op: &str, msg: &str) -> i32 {
    println!("{}", json!({"ok": false, "op": op, "error": msg}));
    1
}

fn tail(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.trim().chars().collect();
    if chars.len() <= max {
        return s.trim().to_string();
    }
    chars[chars.len() - max..]
        .iter()
        .collect::<String>()
        .trim()
        .to_string()
}

fn resolve_input(arg: Option<&str>) -> Result<PathBuf, String> {
    let Some(raw) = arg.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err("missing clip path".to_string());
    };
    let direct = expand_tilde(raw);
    if direct.is_file() {
        return Ok(direct);
    }
    let joined = videos_dir().join(raw);
    if joined.is_file() {
        return Ok(joined);
    }
    Err(format!("clip not found: {raw}"))
}

fn output_path(input: &Path, suffix: &str, ext: &str) -> PathBuf {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    let parent = input.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!("{stem}{suffix}.{ext}"))
}

fn thermal_guard_c() -> f64 {
    config_get("thermal_guard_c")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .unwrap_or(87.0)
}

/// Refuse a heavy transcode when the current temperature is within 2 °C of the
/// configured guard ceiling.
fn thermal_refusal(temp_c: Option<f64>, guard_c: f64) -> bool {
    matches!(temp_c, Some(t) if t >= guard_c - 2.0)
}

fn heavy_gate_named(op: &str, heavy: bool) -> Option<i32> {
    if !heavy {
        return None;
    }
    let guard = thermal_guard_c();
    let temp = tctl_c();
    if thermal_refusal(temp, guard) {
        let t = temp.unwrap_or(0.0);
        let limit = guard - 2.0;
        return Some(fail_json(
            op,
            &format!("thermal guard: {t:.1} C >= {limit:.1} C (thermal_guard_c {guard:.0})"),
        ));
    }
    None
}

fn heavy_gate(op: &str) -> Option<i32> {
    heavy_gate_named(op, matches!(op, "web" | "vertical" | "blur" | "sheet"))
}

/// Captions always pay the thermal gate before whisper is invoked, whether or
/// not `--burn` was requested (`--burn` only decides whether to transcode after).
fn captions_heavy_gate(_burn: bool) -> bool {
    true
}

/// Parse and validate `x:y:w:h` blur coordinates (non-negative integers, w,h > 0).
fn parse_region(s: &str) -> Result<(u32, u32, u32, u32), String> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 4 {
        return Err(format!("invalid region {s:?}: expected x:y:w:h"));
    }
    let mut vals = [0u32; 4];
    for (i, part) in parts.iter().enumerate() {
        let p = part.trim();
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            return Err(format!(
                "invalid region {s:?}: {p:?} is not a non-negative integer"
            ));
        }
        vals[i] = p
            .parse::<u32>()
            .map_err(|_| format!("invalid region {s:?}: {p:?} out of range"))?;
    }
    if vals[2] == 0 || vals[3] == 0 {
        return Err(format!(
            "invalid region {s:?}: width and height must be > 0"
        ));
    }
    Ok((vals[0], vals[1], vals[2], vals[3]))
}

/// One blur box: `x:y:w:h` with optional timed enable window `@start-end`.
#[derive(Clone, Debug, PartialEq)]
struct BlurBox {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    start: Option<f64>,
    end: Option<f64>,
}

fn parse_seconds(raw: &str) -> Result<f64, String> {
    let t = raw.trim();
    let v: f64 = t
        .parse()
        .map_err(|_| format!("invalid blur time {t:?}: expected seconds"))?;
    if !v.is_finite() || v < 0.0 {
        return Err(format!(
            "invalid blur time {t:?}: must be a non-negative number"
        ));
    }
    Ok(v)
}

/// Parse `x:y:w:h[@start-end]` into a [`BlurBox`].
fn parse_blur_box(s: &str) -> Result<BlurBox, String> {
    let s = s.trim();
    let (region, timing) = match s.split_once('@') {
        Some((r, t)) => (r.trim(), Some(t.trim())),
        None => (s, None),
    };
    let (x, y, w, h) = parse_region(region)?;
    let (start, end) = match timing {
        None => (None, None),
        Some(t) => {
            let (a, b) = t
                .split_once('-')
                .ok_or_else(|| format!("invalid blur timing @{t}: expected @start-end"))?;
            let start = parse_seconds(a)?;
            let end = parse_seconds(b)?;
            if start >= end {
                return Err(format!(
                    "invalid blur timing @{t}: start must be before end"
                ));
            }
            (Some(start), Some(end))
        }
    };
    Ok(BlurBox {
        x,
        y,
        w,
        h,
        start,
        end,
    })
}

#[derive(Clone, Debug, PartialEq)]
struct BlurArgs {
    file: String,
    boxes: Vec<BlurBox>,
    pick: bool,
}

/// Parse `obs-clip blur` args: `<file> [<x:y:w:h>] [--box x:y:w:h[@start-end]]... [--pick]`.
fn parse_blur_args(args: &[String]) -> Result<BlurArgs, String> {
    let mut file: Option<String> = None;
    let mut boxes: Vec<BlurBox> = Vec::new();
    let mut pick = false;
    let mut positional_region = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--pick" {
            pick = true;
            i += 1;
            continue;
        }
        if a == "--box" {
            let val = args
                .get(i + 1)
                .ok_or_else(|| "--box requires x:y:w:h[@start-end]".to_string())?;
            boxes.push(parse_blur_box(val)?);
            i += 2;
            continue;
        }
        if let Some(v) = a.strip_prefix("--box=") {
            boxes.push(parse_blur_box(v)?);
            i += 1;
            continue;
        }
        if a.starts_with("--") {
            return Err(format!("unknown blur flag {a}"));
        }
        if file.is_none() {
            file = Some(a.to_string());
        } else if !positional_region {
            boxes.push(parse_blur_box(a)?);
            positional_region = true;
        } else {
            return Err(format!("unexpected blur argument {a:?}"));
        }
        i += 1;
    }
    let file = file.ok_or_else(|| {
        "usage: obs-clip blur <file> [<x:y:w:h>] [--box x:y:w:h[@start-end]]... [--pick]"
            .to_string()
    })?;
    if boxes.is_empty() && !pick {
        return Err(
            "blur requires a region: <x:y:w:h>, --box x:y:w:h[@start-end], or --pick".into(),
        );
    }
    Ok(BlurArgs { file, boxes, pick })
}

fn fmt_secs(v: f64) -> String {
    if (v.fract()).abs() < 1e-9 {
        format!("{}", v as i64)
    } else {
        let s = format!("{v:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Compile one or more blur boxes into an FFmpeg `-filter_complex` graph.
/// A single untimed box keeps the legacy single-overlay filtergraph exactly.
fn blur_filtergraph(boxes: &[BlurBox]) -> String {
    if boxes.len() == 1 {
        let b = &boxes[0];
        if b.start.is_none() && b.end.is_none() {
            return format!(
                "[0:v]split=2[base][tmp];[tmp]crop={w}:{h}:{x}:{y},boxblur=16:2[blur];[base][blur]overlay={x}:{y},format=nv12,hwupload[v]",
                w = b.w,
                h = b.h,
                x = b.x,
                y = b.y
            );
        }
    }
    let n = boxes.len();
    let mut fc = format!("[0:v]split={}[base]", n + 1);
    for i in 0..n {
        fc.push_str(&format!("[t{i}]"));
    }
    fc.push(';');
    for (i, b) in boxes.iter().enumerate() {
        fc.push_str(&format!(
            "[t{i}]crop={}:{}:{}:{},boxblur=16:2[b{i}];",
            b.w, b.h, b.x, b.y
        ));
    }
    let mut prev = "base".to_string();
    for (i, b) in boxes.iter().enumerate() {
        let enable = match (b.start, b.end) {
            (Some(s), Some(e)) => format!(":enable='between(t,{},{})'", fmt_secs(s), fmt_secs(e)),
            _ => String::new(),
        };
        fc.push_str(&format!(
            "[{prev}][b{i}]overlay={}:{}{enable}[v{i}];",
            b.x, b.y
        ));
        prev = format!("v{i}");
    }
    fc.push_str(&format!("[{prev}]format=nv12,hwupload[v]"));
    fc
}

fn slurp_box_with(bin: &Path) -> Result<BlurBox, String> {
    let out = match Command::new(bin).args(["-f", "%x:%y:%w:%h"]).output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "slurp not found at {}: install slurp (Hyprland region picker) or pass an explicit region",
                bin.display()
            ));
        }
        Err(e) => return Err(format!("slurp failed: {e}")),
    };
    if !out.status.success() {
        return Err("slurp cancelled or failed: no region selected".into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_blur_box(text.trim())
}

fn slurp_box() -> Result<BlurBox, String> {
    slurp_box_with(Path::new("slurp"))
}

fn web_dims(res: u32) -> Result<(u32, u32), String> {
    match res {
        720 => Ok((1280, 720)),
        1080 => Ok((1920, 1080)),
        1440 => Ok((2560, 1440)),
        2160 => Ok((3840, 2160)),
        other => Err(format!(
            "unsupported --res {other} (expected 720|1080|1440|2160)"
        )),
    }
}

fn parse_max_mb_value(raw: &str) -> Result<f64, String> {
    let v: f64 = raw
        .trim()
        .parse()
        .map_err(|_| format!("invalid --max-mb value {raw:?}"))?;
    if !v.is_finite() || v <= 0.0 {
        return Err(format!("--max-mb must be a positive number (got {raw:?})"));
    }
    Ok(v)
}

/// Target video bitrate (kbps) for a total size cap:
/// `((max_mb * 8192 * 0.92) / duration_s) - audio_kbps`.
fn max_mb_video_kbps(max_mb: f64, duration_s: f64, audio_kbps: u32) -> Result<u32, String> {
    if !max_mb.is_finite() || max_mb <= 0.0 {
        return Err(format!("--max-mb must be a positive number (got {max_mb})"));
    }
    if !duration_s.is_finite() || duration_s <= 0.0 {
        return Err("clip duration unknown (ffprobe returned <= 0 s)".to_string());
    }
    let total_kbps = max_mb * 8192.0 * 0.92 / duration_s;
    let video_kbps = total_kbps - audio_kbps as f64;
    if video_kbps < 1.0 {
        return Err(format!(
            "--max-mb {max_mb} too small for {duration_s:.1}s (target video bitrate {video_kbps:.0} kbps <= 0)"
        ));
    }
    Ok(video_kbps.floor() as u32)
}

#[derive(Debug, Clone, PartialEq)]
struct WebArgs {
    file: String,
    res: u32,
    max_mb: Option<f64>,
    copy: bool,
}

fn parse_web_args(args: &[String]) -> Result<WebArgs, String> {
    let mut file: Option<String> = None;
    let mut res: u32 = 1080;
    let mut max_mb: Option<f64> = None;
    let mut copy = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].trim();
        if a == "--res" {
            let v = args.get(i + 1).ok_or("--res requires a value")?;
            res = v
                .trim()
                .parse::<u32>()
                .map_err(|_| format!("invalid --res value {v:?}"))?;
            i += 2;
        } else if let Some(v) = a.strip_prefix("--res=") {
            res = v
                .trim()
                .parse::<u32>()
                .map_err(|_| format!("invalid --res value {v:?}"))?;
            i += 1;
        } else if a == "--max-mb" {
            let v = args.get(i + 1).ok_or("--max-mb requires a value")?;
            max_mb = Some(parse_max_mb_value(v)?);
            i += 2;
        } else if let Some(v) = a.strip_prefix("--max-mb=") {
            max_mb = Some(parse_max_mb_value(v)?);
            i += 1;
        } else if a == "--copy" {
            copy = true;
            i += 1;
        } else if a.starts_with('-') {
            return Err(format!("unknown option {a:?}"));
        } else if file.is_none() {
            file = Some(a.to_string());
            i += 1;
        } else {
            return Err(format!("unexpected argument {a:?}"));
        }
    }
    let file = file.ok_or("missing clip path")?;
    Ok(WebArgs {
        file,
        res,
        max_mb,
        copy,
    })
}

#[derive(Debug, Clone, PartialEq)]
struct GifArgs {
    file: String,
    fps: u32,
    width: u32,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    copy: bool,
}

impl GifArgs {
    fn start_ms_or_zero(&self) -> u64 {
        self.start_ms.unwrap_or(0)
    }
    fn duration_ms(&self) -> Option<u64> {
        match (self.start_ms, self.end_ms) {
            (Some(s), Some(e)) => Some(e - s),
            (None, Some(e)) => Some(e),
            _ => None,
        }
    }
}

fn parse_bounded_u32(flag: &str, raw: &str, min: u32, max: u32) -> Result<u32, String> {
    let v: u32 = raw
        .trim()
        .parse()
        .map_err(|_| format!("invalid {flag} value {raw:?}"))?;
    if v < min || v > max {
        return Err(format!("{flag} must be between {min} and {max} (got {v})"));
    }
    Ok(v)
}

fn parse_gif_args(args: &[String]) -> Result<GifArgs, String> {
    let mut file: Option<String> = None;
    let mut fps: u32 = 15;
    let mut width: u32 = 960;
    let mut start_raw: Option<String> = None;
    let mut end_raw: Option<String> = None;
    let mut copy = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].trim();
        match a {
            "--copy" => {
                copy = true;
                i += 1;
            }
            "--fps" | "--width" | "--start" | "--end" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| format!("{a} requires a value"))?
                    .trim()
                    .to_string();
                match a {
                    "--fps" => fps = parse_bounded_u32("--fps", &v, 1, 60)?,
                    "--width" => width = parse_bounded_u32("--width", &v, 16, 3840)?,
                    "--start" => start_raw = Some(v),
                    _ => end_raw = Some(v),
                }
                i += 2;
            }
            other if other.starts_with("--fps=") => {
                fps = parse_bounded_u32("--fps", &other[6..], 1, 60)?;
                i += 1;
            }
            other if other.starts_with("--width=") => {
                width = parse_bounded_u32("--width", &other[8..], 16, 3840)?;
                i += 1;
            }
            other if other.starts_with("--start=") => {
                start_raw = Some(other[8..].trim().to_string());
                i += 1;
            }
            other if other.starts_with("--end=") => {
                end_raw = Some(other[6..].trim().to_string());
                i += 1;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option {other:?}"));
            }
            other if file.is_none() => {
                file = Some(other.to_string());
                i += 1;
            }
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }
    let file = file.ok_or("missing clip path")?;
    let start_ms = start_raw.as_deref().map(parse_timestamp_ms).transpose()?;
    let end_ms = end_raw.as_deref().map(parse_timestamp_ms).transpose()?;
    if let (Some(s), Some(e)) = (start_ms, end_ms) {
        if s >= e {
            return Err(format!(
                "invalid range: --start ({s} ms) must be before --end ({e} ms)"
            ));
        }
    }
    Ok(GifArgs {
        file,
        fps,
        width,
        start_ms,
        end_ms,
        copy,
    })
}

fn gif_scale_filter(fps: u32, width: u32) -> String {
    format!("fps={fps},scale={width}:-1:flags=lanczos")
}

fn gif_palette_filter(fps: u32, width: u32) -> String {
    format!(
        "{},palettegen=stats_mode=diff",
        gif_scale_filter(fps, width)
    )
}

fn gif_paletteuse_filter(fps: u32, width: u32) -> String {
    format!(
        "[0:v]{}[x];[x][1:v]paletteuse=dither=bayer:bayer_scale=3",
        gif_scale_filter(fps, width)
    )
}

#[derive(Debug, Clone, PartialEq)]
struct ReplayQuickArgs {
    last_s: f64,
    max_mb: f64,
    copy: bool,
}

fn parse_replay_quick_args(args: &[String]) -> Result<ReplayQuickArgs, String> {
    let parse_pos = |flag: &str, raw: &str| -> Result<f64, String> {
        let v: f64 = raw
            .trim()
            .parse()
            .map_err(|_| format!("invalid {flag} value {raw:?}"))?;
        if !v.is_finite() || v <= 0.0 {
            return Err(format!("{flag} must be a positive number (got {raw:?})"));
        }
        Ok(v)
    };
    let mut last_s: f64 = 20.0;
    let mut max_mb: f64 = 8.0;
    let mut copy = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].trim();
        match a {
            "--copy" => {
                copy = true;
                i += 1;
            }
            "--last" | "--max-mb" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| format!("{a} requires a value"))?
                    .trim()
                    .to_string();
                if a == "--last" {
                    last_s = parse_pos("--last", &v)?;
                } else {
                    max_mb = parse_pos("--max-mb", &v)?;
                }
                i += 2;
            }
            other if other.starts_with("--last=") => {
                last_s = parse_pos("--last", &other[7..])?;
                i += 1;
            }
            other if other.starts_with("--max-mb=") => {
                max_mb = parse_pos("--max-mb", &other[9..])?;
                i += 1;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option {other:?}"));
            }
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }
    Ok(ReplayQuickArgs {
        last_s,
        max_mb,
        copy,
    })
}

fn ffmpeg_base(input: &Path) -> Vec<String> {
    vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostats".into(),
        "-i".into(),
        input.display().to_string(),
    ]
}

fn vaapi_base(input: &Path) -> Vec<String> {
    vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostats".into(),
        "-vaapi_device".into(),
        VAAPI_DEVICE.into(),
        "-i".into(),
        input.display().to_string(),
    ]
}

fn push_audio(args: &mut Vec<String>) {
    for s in ["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"] {
        args.push(s.into());
    }
}

fn ffmpeg_run(args: &[String]) -> Result<(), String> {
    let out = Command::new("ffmpeg")
        .args(args)
        .output()
        .map_err(|e| format!("spawn ffmpeg: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let err = if stderr.trim().is_empty() {
        stdout.to_string()
    } else {
        stderr.to_string()
    };
    Err(format!(
        "ffmpeg exited {}: {}",
        out.status,
        tail(&err, 1200)
    ))
}

fn print_receipt(op: &str, input: &Path, output: &Path, extra: Value) -> i32 {
    let size = std::fs::metadata(output).map(|m| m.len()).unwrap_or(0);
    let mut receipt = json!({
        "ok": true,
        "op": op,
        "input": input.display().to_string(),
        "output": output.display().to_string(),
        "size": size,
    });
    if let (Some(dst), Value::Object(src)) = (receipt.as_object_mut(), extra) {
        for (k, v) in src {
            dst.insert(k, v);
        }
    }
    println!("{receipt}");
    0
}

fn op_probe(arg: Option<&str>) -> i32 {
    let input = match resolve_input(arg) {
        Ok(p) => p,
        Err(e) => return fail_json("probe", &e),
    };
    let out = match Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(&input)
        .output()
    {
        Ok(o) => o,
        Err(e) => return fail_json("probe", &format!("spawn ffprobe: {e}")),
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    if out.status.success() && !stdout.trim().is_empty() {
        println!("{}", stdout.trim());
        0
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        fail_json("probe", &format!("ffprobe failed: {}", tail(&stderr, 800)))
    }
}

fn op_remux(arg: Option<&str>) -> i32 {
    let input = match resolve_input(arg) {
        Ok(p) => p,
        Err(e) => return fail_json("remux", &e),
    };
    let is_mp4 = input
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("mp4"))
        .unwrap_or(false);
    if is_mp4 {
        return fail_json("remux", "input is already .mp4");
    }
    let output = output_path(&input, "", "mp4");
    let mut args = ffmpeg_base(&input);
    for s in ["-c", "copy", "-movflags", "+faststart"] {
        args.push(s.into());
    }
    args.push(output.display().to_string());
    if let Err(e) = ffmpeg_run(&args) {
        return fail_json("remux", &e);
    }
    print_receipt("remux", &input, &output, json!({}))
}

fn op_web(args_in: &[String]) -> i32 {
    let parsed = match parse_web_args(args_in) {
        Ok(v) => v,
        Err(e) => return fail_json("web", &e),
    };
    let (w, h) = match web_dims(parsed.res) {
        Ok(v) => v,
        Err(e) => return fail_json("web", &e),
    };
    let input = match resolve_input(Some(&parsed.file)) {
        Ok(p) => p,
        Err(e) => return fail_json("web", &e),
    };
    let mut extra = json!({
        "res": parsed.res,
        "width": w,
        "height": h,
        "copied": false,
    });
    let video_kbps = match parsed.max_mb {
        Some(mb) => {
            let probe = match ffprobe_media(&input) {
                Ok(p) => p,
                Err(e) => return fail_json("web", &e),
            };
            let dur_ms = media_duration_ms(&probe).unwrap_or(0);
            if dur_ms == 0 {
                return fail_json("web", "cannot determine clip duration for --max-mb");
            }
            let dur_s = dur_ms as f64 / 1000.0;
            let kbps = match max_mb_video_kbps(mb, dur_s, AUDIO_KBPS) {
                Ok(k) => k,
                Err(e) => return fail_json("web", &e),
            };
            extra["max_mb"] = json!(mb);
            extra["duration_s"] = json!((dur_s * 1000.0).round() / 1000.0);
            extra["video_kbps"] = json!(kbps);
            Some(kbps)
        }
        None => None,
    };
    if let Some(code) = heavy_gate("web") {
        return code;
    }
    let output = output_path(&input, "-web", "mp4");
    let mut args = vaapi_base(&input);
    args.push("-vf".into());
    args.push(format!("format=nv12,hwupload,scale_vaapi=w={w}:h={h}"));
    match video_kbps {
        Some(k) => {
            for s in [
                "-c:v".to_string(),
                "h264_vaapi".into(),
                "-b:v".into(),
                format!("{k}k"),
                "-maxrate".into(),
                format!("{k}k"),
                "-bufsize".into(),
                format!("{}k", k * 2),
            ] {
                args.push(s);
            }
        }
        None => {
            for s in ["-c:v", "h264_vaapi", "-qp", "20"] {
                args.push(s.into());
            }
        }
    }
    push_audio(&mut args);
    args.push(output.display().to_string());
    if let Err(e) = ffmpeg_run(&args) {
        return fail_json("web", &e);
    }
    if parsed.copy {
        match copy_to_clipboard(&output) {
            Ok(()) => extra["copied"] = json!(true),
            Err(e) => extra["copy_error"] = json!(e),
        }
    }
    print_receipt("web", &input, &output, extra)
}

fn op_gif(args_in: &[String]) -> i32 {
    if args_in.iter().any(|a| a == "-h" || a == "--help") {
        println!("{GIF_HELP}");
        return 0;
    }
    let parsed = match parse_gif_args(args_in) {
        Ok(v) => v,
        Err(e) => return fail_json("gif", &e),
    };
    let input = match resolve_input(Some(&parsed.file)) {
        Ok(p) => p,
        Err(e) => return fail_json("gif", &e),
    };
    if let Some(code) = heavy_gate_named("gif", true) {
        return code;
    }
    let output = output_path(&input, "", "gif");
    let tmp = temp_work_dir("gif");
    if let Err(e) = std::fs::create_dir_all(&tmp) {
        return fail_json("gif", &format!("create {}: {e}", tmp.display()));
    }
    let palette = tmp.join("palette.png");
    let start = parsed.start_ms_or_zero();
    let dur = parsed.duration_ms();
    let add_time_args = |args: &mut Vec<String>| {
        if parsed.start_ms.is_some() {
            args.push("-ss".into());
            args.push(secs(start));
        }
        if let Some(d) = dur {
            args.push("-t".into());
            args.push(secs(d));
        }
    };
    let outcome: Result<(), String> = (|| {
        // Pass 1: palettegen (palette PNG).
        let mut p1: Vec<String> = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-nostats".into(),
        ];
        add_time_args(&mut p1);
        p1.push("-i".into());
        p1.push(input.display().to_string());
        p1.push("-vf".into());
        p1.push(gif_palette_filter(parsed.fps, parsed.width));
        p1.push("-frames:v".into());
        p1.push("1".into());
        p1.push(palette.display().to_string());
        ffmpeg_run(&p1)?;
        // Pass 2: paletteuse -> GIF.
        let mut p2: Vec<String> = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-nostats".into(),
        ];
        add_time_args(&mut p2);
        p2.push("-i".into());
        p2.push(input.display().to_string());
        p2.push("-i".into());
        p2.push(palette.display().to_string());
        p2.push("-lavfi".into());
        p2.push(gif_paletteuse_filter(parsed.fps, parsed.width));
        p2.push("-loop".into());
        p2.push("0".into());
        p2.push(output.display().to_string());
        ffmpeg_run(&p2)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    if let Err(e) = outcome {
        return fail_json("gif", &e);
    }
    let mut extra = json!({
        "fps": parsed.fps,
        "width": parsed.width,
        "copied": false,
    });
    if let Some(ms) = parsed.start_ms {
        extra["start_ms"] = json!(ms);
    }
    if let Some(ms) = parsed.end_ms {
        extra["end_ms"] = json!(ms);
    }
    if parsed.copy {
        match copy_to_clipboard(&output) {
            Ok(()) => extra["copied"] = json!(true),
            Err(e) => extra["copy_error"] = json!(e),
        }
    }
    print_receipt("gif", &input, &output, extra)
}

fn op_replay_quick(args_in: &[String]) -> i32 {
    if args_in.iter().any(|a| a == "-h" || a == "--help") {
        println!("{REPLAY_QUICK_HELP}");
        return 0;
    }
    let parsed = match parse_replay_quick_args(args_in) {
        Ok(v) => v,
        Err(e) => return fail_json("replay-quick", &e),
    };
    if let Some(code) = heavy_gate_named("replay-quick", true) {
        return code;
    }
    let mut ws = match Ws::connect() {
        Ok(w) => w,
        Err(e) => return fail_json("replay-quick", &e),
    };
    let save = match replay_action_with(&mut ws, "save") {
        Ok(v) => v,
        Err(e) => return fail_json("replay-quick", &e),
    };
    if save.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return fail_json(
            "replay-quick",
            &format!(
                "replay save failed: {}",
                save.get("requestStatus").cloned().unwrap_or(Value::Null)
            ),
        );
    }
    let mut saved_path = save
        .get("saved_path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if saved_path.is_none() {
        if let Ok(last) = replay_action_with(&mut ws, "last") {
            saved_path = last
                .get("saved_path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
    }
    let Some(saved_path) = saved_path else {
        return fail_json(
            "replay-quick",
            "replay saved but OBS did not report saved_path",
        );
    };
    let input = PathBuf::from(&saved_path);
    if !input.is_file() {
        return fail_json(
            "replay-quick",
            &format!("saved replay not found: {saved_path}"),
        );
    }
    let probe = match ffprobe_media(&input) {
        Ok(p) => p,
        Err(e) => return fail_json("replay-quick", &e),
    };
    let dur_ms = media_duration_ms(&probe).unwrap_or(0);
    if dur_ms == 0 {
        return fail_json("replay-quick", "cannot determine saved replay duration");
    }
    let dur_s = dur_ms as f64 / 1000.0;
    let trim_s = parsed.last_s.min(dur_s);
    let start_s = (dur_s - trim_s).max(0.0);
    let kbps = match max_mb_video_kbps(parsed.max_mb, trim_s, AUDIO_KBPS) {
        Ok(k) => k,
        Err(e) => return fail_json("replay-quick", &e),
    };
    let output = output_path(&input, "-quick", "mp4");
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostats".into(),
        "-vaapi_device".into(),
        VAAPI_DEVICE.into(),
    ];
    if start_s > 0.0 {
        args.push("-ss".into());
        args.push(format!("{start_s:.3}"));
    }
    args.push("-i".into());
    args.push(input.display().to_string());
    args.push("-t".into());
    args.push(format!("{trim_s:.3}"));
    args.push("-vf".into());
    args.push("format=nv12,hwupload,scale_vaapi=w=1920:h=1080".into());
    for s in [
        "-c:v".to_string(),
        "h264_vaapi".into(),
        "-b:v".into(),
        format!("{kbps}k"),
        "-maxrate".into(),
        format!("{kbps}k"),
        "-bufsize".into(),
        format!("{}k", kbps * 2),
    ] {
        args.push(s);
    }
    push_audio(&mut args);
    args.push(output.display().to_string());
    if let Err(e) = ffmpeg_run(&args) {
        return fail_json("replay-quick", &e);
    }
    let mut extra = json!({
        "saved_path": saved_path,
        "path": output.display().to_string(),
        "last_s": parsed.last_s,
        "trimmed_s": (trim_s * 1000.0).round() / 1000.0,
        "start_s": (start_s * 1000.0).round() / 1000.0,
        "max_mb": parsed.max_mb,
        "video_kbps": kbps,
        "copied": false,
    });
    if parsed.copy {
        match copy_to_clipboard(&output) {
            Ok(()) => extra["copied"] = json!(true),
            Err(e) => extra["copy_error"] = json!(e),
        }
    }
    print_receipt("replay-quick", &input, &output, extra)
}

fn op_vertical(arg: Option<&str>) -> i32 {
    let input = match resolve_input(arg) {
        Ok(p) => p,
        Err(e) => return fail_json("vertical", &e),
    };
    if let Some(code) = heavy_gate("vertical") {
        return code;
    }
    let output = output_path(&input, "-vertical", "mp4");
    let mut args = vaapi_base(&input);
    args.push("-vf".into());
    args.push(
        "crop=trunc(ih*9/16/2)*2:trunc(ih/2)*2:(iw-trunc(ih*9/16/2)*2)/2:0,format=nv12,hwupload,scale_vaapi=w=1080:h=1920"
            .into(),
    );
    for s in ["-c:v", "h264_vaapi", "-qp", "20"] {
        args.push(s.into());
    }
    push_audio(&mut args);
    args.push(output.display().to_string());
    if let Err(e) = ffmpeg_run(&args) {
        return fail_json("vertical", &e);
    }
    print_receipt(
        "vertical",
        &input,
        &output,
        json!({"width": 1080, "height": 1920}),
    )
}

fn op_blur(args_in: &[String]) -> i32 {
    let parsed = match parse_blur_args(args_in) {
        Ok(p) => p,
        Err(e) => return fail_json("blur", &e),
    };
    let input = match resolve_input(Some(parsed.file.as_str())) {
        Ok(p) => p,
        Err(e) => return fail_json("blur", &e),
    };
    if let Some(code) = heavy_gate("blur") {
        return code;
    }
    let mut boxes = parsed.boxes.clone();
    if parsed.pick {
        match slurp_box() {
            Ok(b) => boxes.push(b),
            Err(e) => return fail_json("blur", &e),
        }
    }
    if boxes.is_empty() {
        return fail_json("blur", "blur requires at least one region");
    }
    let output = output_path(&input, "-redacted", "mp4");
    let fc = blur_filtergraph(&boxes);
    let mut args = vaapi_base(&input);
    args.push("-filter_complex".into());
    args.push(fc);
    for s in [
        "-map",
        "[v]",
        "-map",
        "0:a?",
        "-c:v",
        "h264_vaapi",
        "-qp",
        "20",
    ] {
        args.push(s.into());
    }
    push_audio(&mut args);
    args.push(output.display().to_string());
    if let Err(e) = ffmpeg_run(&args) {
        return fail_json("blur", &e);
    }
    let first = &boxes[0];
    let boxes_json: Vec<Value> = boxes
        .iter()
        .map(|b| {
            let mut o = json!({
                "x": b.x,
                "y": b.y,
                "w": b.w,
                "h": b.h,
                "region": format!("{}:{}:{}:{}", b.x, b.y, b.w, b.h),
            });
            if let (Some(s), Some(e)) = (b.start, b.end) {
                o["start"] = json!(s);
                o["end"] = json!(e);
                o["enable"] = json!(format!("between(t,{},{})", fmt_secs(s), fmt_secs(e)));
            }
            o
        })
        .collect();
    print_receipt(
        "blur",
        &input,
        &output,
        json!({
            "region": format!("{}:{}:{}:{}", first.x, first.y, first.w, first.h),
            "boxes": boxes_json,
            "box_count": boxes.len(),
            "pick": parsed.pick,
        }),
    )
}

fn op_sheet(arg: Option<&str>) -> i32 {
    let input = match resolve_input(arg) {
        Ok(p) => p,
        Err(e) => return fail_json("sheet", &e),
    };
    if let Some(code) = heavy_gate("sheet") {
        return code;
    }
    let output = output_path(&input, "-sheet", "png");
    let mut args = ffmpeg_base(&input);
    for s in ["-vf", "fps=1/10,scale=480:-1,tile=4x3", "-frames:v", "1"] {
        args.push(s.into());
    }
    args.push(output.display().to_string());
    if let Err(e) = ffmpeg_run(&args) {
        return fail_json("sheet", &e);
    }
    print_receipt("sheet", &input, &output, json!({}))
}

/* ---------------- autocut (RETAKE remover) / trim ---------------- */

fn secs(ms: u64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

/// Parse `SS`, `MM:SS`, or `HH:MM:SS` with optional `.ms` fraction into milliseconds.
fn parse_timestamp_ms(raw: &str) -> Result<u64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("empty timestamp".into());
    }
    let fields: Vec<&str> = s.split(':').collect();
    if fields.len() > 3 {
        return Err(format!(
            "invalid timestamp {raw:?}: expected SS, MM:SS or HH:MM:SS"
        ));
    }
    if fields.iter().any(|f| f.is_empty()) {
        return Err(format!("invalid timestamp {raw:?}: empty field"));
    }
    let last = fields[fields.len() - 1];
    let (sec_part, ms) = match last.split_once('.') {
        Some((sec, frac)) => {
            if frac.is_empty() || frac.len() > 3 || !frac.chars().all(|c| c.is_ascii_digit()) {
                return Err(format!(
                    "invalid timestamp {raw:?}: milliseconds must be 1-3 digits"
                ));
            }
            let mut padded = frac.to_string();
            while padded.len() < 3 {
                padded.push('0');
            }
            let ms = padded
                .parse::<u64>()
                .map_err(|_| format!("invalid timestamp {raw:?}: bad milliseconds"))?;
            (sec, ms)
        }
        None => (last, 0),
    };
    if sec_part.is_empty() || !sec_part.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("invalid timestamp {raw:?}: seconds must be digits"));
    }
    let secs_val = sec_part
        .parse::<u64>()
        .map_err(|_| format!("invalid timestamp {raw:?}: out of range"))?;
    if fields.len() >= 2 && secs_val >= 60 {
        return Err(format!("invalid timestamp {raw:?}: seconds must be < 60"));
    }
    let parse_field = |field: &str| -> Result<u64, String> {
        if field.is_empty() || !field.chars().all(|c| c.is_ascii_digit()) {
            return Err(format!(
                "invalid timestamp {raw:?}: {field:?} is not a number"
            ));
        }
        field
            .parse::<u64>()
            .map_err(|_| format!("invalid timestamp {raw:?}: out of range"))
    };
    let total_secs = match fields.len() {
        1 => secs_val,
        2 => {
            let mins = parse_field(fields[0])?;
            mins.checked_mul(60)
                .and_then(|v| v.checked_add(secs_val))
                .ok_or_else(|| format!("invalid timestamp {raw:?}: out of range"))?
        }
        3 => {
            let mins = parse_field(fields[1])?;
            if mins >= 60 {
                return Err(format!("invalid timestamp {raw:?}: minutes must be < 60"));
            }
            let hours = parse_field(fields[0])?;
            hours
                .checked_mul(3600)
                .and_then(|v| mins.checked_mul(60).and_then(|m| v.checked_add(m)))
                .and_then(|v| v.checked_add(secs_val))
                .ok_or_else(|| format!("invalid timestamp {raw:?}: out of range"))?
        }
        _ => return Err(format!("invalid timestamp {raw:?}")),
    };
    total_secs
        .checked_mul(1000)
        .and_then(|v| v.checked_add(ms))
        .ok_or_else(|| format!("invalid timestamp {raw:?}: out of range"))
}

fn parse_trim_range(start_raw: &str, end_raw: &str) -> Result<(u64, u64), String> {
    let start = parse_timestamp_ms(start_raw)?;
    let end = parse_timestamp_ms(end_raw)?;
    if start >= end {
        return Err(format!(
            "invalid trim range: start ({start} ms) must be before end ({end} ms)"
        ));
    }
    Ok((start, end))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Chapter {
    ts_ms: u64,
    label: String,
}

type Range = (u64, u64);
type AutocutPlan = (Vec<Range>, Vec<Range>, u64);

fn is_retake(label: &str) -> bool {
    label.trim().to_ascii_lowercase().starts_with("retake")
}

fn merge_ranges(ranges: &mut Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_by_key(|r| (r.0, r.1));
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (a, b) in ranges.drain(..) {
        if a >= b {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if a <= last.1 {
                last.1 = last.1.max(b);
                continue;
            }
        }
        out.push((a, b));
    }
    out
}

fn complement_ranges(dropped: &[(u64, u64)], total_ms: u64) -> Vec<(u64, u64)> {
    let mut kept = Vec::new();
    let mut cursor = 0u64;
    for &(a, b) in dropped {
        let a = a.min(total_ms);
        let b = b.min(total_ms);
        if a > cursor {
            kept.push((cursor, a));
        }
        cursor = cursor.max(b);
    }
    if cursor < total_ms {
        kept.push((cursor, total_ms));
    }
    kept
}

/// For each RETAKE chapter drop `[previous chapter ts (or 0), retake ts]`,
/// keeping everything before and after; returns (dropped, kept, saved_ms).
fn autocut_ranges(chapters: &[Chapter], total_ms: u64) -> AutocutPlan {
    let mut sorted: Vec<&Chapter> = chapters.iter().collect();
    sorted.sort_by_key(|c| c.ts_ms);
    let mut drops: Vec<(u64, u64)> = Vec::new();
    for (i, ch) in sorted.iter().enumerate() {
        if !is_retake(&ch.label) {
            continue;
        }
        let start = if i == 0 { 0 } else { sorted[i - 1].ts_ms };
        let end = ch.ts_ms.min(total_ms);
        let start = start.min(end);
        drops.push((start, end));
    }
    let dropped = merge_ranges(&mut drops);
    let kept = complement_ranges(&dropped, total_ms);
    let saved: u64 = dropped.iter().map(|(a, b)| b - a).sum();
    (dropped, kept, saved)
}

fn ranges_json(ranges: &[(u64, u64)]) -> Value {
    Value::Array(ranges.iter().map(|(a, b)| json!([a, b])).collect())
}

fn ffprobe_media(input: &Path) -> Result<Value, String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_chapters",
            "-show_streams",
        ])
        .arg(input)
        .output()
        .map_err(|e| format!("spawn ffprobe: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ffprobe failed: {}",
            tail(&String::from_utf8_lossy(&out.stderr), 600)
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe json: {e}"))
}

fn media_duration_ms(probe: &Value) -> Option<u64> {
    let secs = probe
        .pointer("/format/duration")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())?;
    Some((secs.max(0.0) * 1000.0).round() as u64)
}

fn has_audio_stream(probe: &Value) -> bool {
    probe
        .get("streams")
        .and_then(|s| s.as_array())
        .map(|arr| {
            arr.iter()
                .any(|s| s.get("codec_type").and_then(|t| t.as_str()) == Some("audio"))
        })
        .unwrap_or(false)
}

fn parse_ffprobe_chapters(probe: &Value) -> Vec<Chapter> {
    probe
        .get("chapters")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let start_s = c
                        .get("start_time")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse::<f64>().ok())?;
                    let label = c
                        .get("tags")
                        .and_then(|t| t.as_object())
                        .and_then(|map| {
                            map.iter()
                                .find(|(k, _)| k.eq_ignore_ascii_case("title"))
                                .and_then(|(_, v)| v.as_str())
                        })
                        .unwrap_or("")
                        .to_string();
                    Some(Chapter {
                        ts_ms: (start_s.max(0.0) * 1000.0).round() as u64,
                        label,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn escape_concat_path(path: &Path) -> String {
    path.display().to_string().replace('\'', "'\\''")
}

fn build_autocut_web_filter(kept: &[(u64, u64)], has_audio: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if kept.len() == 1 {
        let (s, e) = kept[0];
        let (start, end) = (secs(s), secs(e));
        parts.push(format!(
            "[0:v]trim=start={start}:end={end},setpts=PTS-STARTPTS,format=nv12,hwupload,scale_vaapi=w=1920:h=1080[vout]"
        ));
        if has_audio {
            parts.push(format!(
                "[0:a]atrim=start={start}:end={end},asetpts=PTS-STARTPTS[aout]"
            ));
        }
        return parts.join(";");
    }
    let mut concat_inputs = String::new();
    for (i, &(s, e)) in kept.iter().enumerate() {
        let (start, end) = (secs(s), secs(e));
        parts.push(format!(
            "[0:v]trim=start={start}:end={end},setpts=PTS-STARTPTS[v{i}]"
        ));
        concat_inputs.push_str(&format!("[v{i}]"));
        if has_audio {
            parts.push(format!(
                "[0:a]atrim=start={start}:end={end},asetpts=PTS-STARTPTS[a{i}]"
            ));
            concat_inputs.push_str(&format!("[a{i}]"));
        }
    }
    let n = kept.len();
    if has_audio {
        parts.push(format!("{concat_inputs}concat=n={n}:v=1:a=1[vc][aout]"));
    } else {
        parts.push(format!("{concat_inputs}concat=n={n}:v=1:a=0[vc]"));
    }
    parts.push("[vc]format=nv12,hwupload,scale_vaapi=w=1920:h=1080[vout]".into());
    parts.join(";")
}

fn autocut_lossless(input: &Path, output: &Path, kept: &[(u64, u64)]) -> Result<(), String> {
    let tmp = std::env::temp_dir().join(format!("obs-clip-autocut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
    let result = (|| -> Result<(), String> {
        let mut segs: Vec<PathBuf> = Vec::new();
        for (i, &(s, e)) in kept.iter().enumerate() {
            let seg = tmp.join(format!("seg-{i:04}.mkv"));
            let args: Vec<String> = vec![
                "-y".into(),
                "-hide_banner".into(),
                "-loglevel".into(),
                "error".into(),
                "-nostats".into(),
                "-i".into(),
                input.display().to_string(),
                "-ss".into(),
                secs(s),
                "-t".into(),
                secs(e.saturating_sub(s)),
                "-c".into(),
                "copy".into(),
                "-avoid_negative_ts".into(),
                "make_zero".into(),
                seg.display().to_string(),
            ];
            ffmpeg_run(&args)?;
            segs.push(seg);
        }
        let list_path = tmp.join("concat.txt");
        let mut body = String::new();
        for seg in &segs {
            body.push_str(&format!("file '{}'\n", escape_concat_path(seg)));
        }
        std::fs::write(&list_path, body)
            .map_err(|e| format!("write {}: {e}", list_path.display()))?;
        let args: Vec<String> = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-nostats".into(),
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            list_path.display().to_string(),
            "-c".into(),
            "copy".into(),
            output.display().to_string(),
        ];
        ffmpeg_run(&args)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

const AUTOCUT_HELP: &str = "usage: obs-clip autocut <file> [--web]\n\
  Drop RETAKE takes using <stem>.chapters.json (or ffprobe chapters).\n\
  Any chapter label starting with RETAKE (case-insensitive) drops the range\n\
  from the previous chapter ts (or 0) up to the RETAKE ts; repeated/adjacent\n\
  RETAKEs merge. Prints JSON {input, output, dropped_ranges, kept_ranges, duration_saved_ms}.\n\
  default: lossless -c copy -> <stem>-clean.mkv\n\
  --web:   h264_vaapi 1080p -> <stem>-clean-web.mp4 (thermal_guard_c checked)";

fn op_autocut(args_in: &[String]) -> i32 {
    if args_in.iter().any(|a| a == "-h" || a == "--help") {
        println!("{AUTOCUT_HELP}");
        return 0;
    }
    let mut file: Option<String> = None;
    let mut web = false;
    for a in args_in {
        match a.trim() {
            "--web" => web = true,
            other if other.starts_with('-') => {
                return fail_json("autocut", &format!("unknown option {other:?}"));
            }
            other => {
                if file.is_none() {
                    file = Some(other.to_string());
                } else {
                    return fail_json("autocut", &format!("unexpected argument {other:?}"));
                }
            }
        }
    }
    let input = match resolve_input(file.as_deref()) {
        Ok(p) => p,
        Err(e) => return fail_json("autocut", &e),
    };
    if let Some(code) = heavy_gate_named("autocut", web) {
        return code;
    }
    let probe = match ffprobe_media(&input) {
        Ok(v) => v,
        Err(e) => return fail_json("autocut", &e),
    };
    let total_ms = match media_duration_ms(&probe) {
        Some(d) if d > 0 => d,
        _ => return fail_json("autocut", "could not read media duration from ffprobe"),
    };
    let (chapters, source): (Vec<Chapter>, &str) = match load_chapters_sidecar(&input) {
        Some(list) => (
            list.into_iter()
                .map(|(ts_ms, label)| Chapter { ts_ms, label })
                .collect(),
            "sidecar",
        ),
        None => (parse_ffprobe_chapters(&probe), "ffprobe"),
    };
    let (dropped, kept, saved) = autocut_ranges(&chapters, total_ms);
    if dropped.is_empty() {
        println!(
            "{}",
            json!({
                "ok": true,
                "op": "autocut",
                "input": input.display().to_string(),
                "output": Value::Null,
                "dropped_ranges": ranges_json(&dropped),
                "kept_ranges": ranges_json(&kept),
                "duration_saved_ms": saved,
                "total_ms": total_ms,
                "chapters_source": source,
                "message": "no RETAKE chapters; nothing to cut",
            })
        );
        return 0;
    }
    if kept.is_empty() {
        return fail_json(
            "autocut",
            "all content is inside RETAKE ranges; nothing would remain",
        );
    }
    let has_audio = has_audio_stream(&probe);
    let (output, mut extra) = if web {
        let output = output_path(&input, "-clean-web", "mp4");
        let filter = build_autocut_web_filter(&kept, has_audio);
        let mut args = vaapi_base(&input);
        args.push("-filter_complex".into());
        args.push(filter);
        for s in ["-map", "[vout]"] {
            args.push(s.into());
        }
        if has_audio {
            for s in ["-map", "[aout]", "-c:a", "aac", "-b:a", "192k"] {
                args.push(s.into());
            }
        }
        for s in ["-c:v", "h264_vaapi", "-qp", "20", "-movflags", "+faststart"] {
            args.push(s.into());
        }
        args.push(output.display().to_string());
        if let Err(e) = ffmpeg_run(&args) {
            return fail_json("autocut", &e);
        }
        (output, json!({"web": true, "width": 1920, "height": 1080}))
    } else {
        let output = output_path(&input, "-clean", "mkv");
        if let Err(e) = autocut_lossless(&input, &output, &kept) {
            return fail_json("autocut", &e);
        }
        (output, json!({"web": false}))
    };
    extra["dropped_ranges"] = ranges_json(&dropped);
    extra["kept_ranges"] = ranges_json(&kept);
    extra["duration_saved_ms"] = json!(saved);
    extra["total_ms"] = json!(total_ms);
    extra["chapters_source"] = json!(source);
    print_receipt("autocut", &input, &output, extra)
}

const TRIM_HELP: &str = "usage: obs-clip trim <file> <start> <end> [--web]\n\
  Trim [start, end) with lossless stream copy -> <stem>-trim.mp4\n\
  --web: h264_vaapi 1080p -> <stem>-trim-web.mp4 (thermal_guard_c checked)\n\
  timestamps: SS | MM:SS | HH:MM:SS, optional .ms (start must be before end)";

fn op_trim(args_in: &[String]) -> i32 {
    if args_in.iter().any(|a| a == "-h" || a == "--help") {
        println!("{TRIM_HELP}");
        return 0;
    }
    let mut positional: Vec<String> = Vec::new();
    let mut web = false;
    for a in args_in {
        match a.trim() {
            "--web" => web = true,
            other if other.starts_with('-') => {
                return fail_json("trim", &format!("unknown option {other:?}"));
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 3 {
        return fail_json(
            "trim",
            &format!(
                "expected <file> <start> <end> (got {} args)",
                positional.len()
            ),
        );
    }
    let input = match resolve_input(Some(&positional[0])) {
        Ok(p) => p,
        Err(e) => return fail_json("trim", &e),
    };
    let (start_ms, end_ms) = match parse_trim_range(&positional[1], &positional[2]) {
        Ok(v) => v,
        Err(e) => return fail_json("trim", &e),
    };
    if let Some(code) = heavy_gate_named("trim", web) {
        return code;
    }
    let dur = end_ms - start_ms;
    let extra = json!({
        "start_ms": start_ms,
        "end_ms": end_ms,
        "duration_ms": dur,
        "web": web,
    });
    let (output, result) = if web {
        let output = output_path(&input, "-trim-web", "mp4");
        let mut args: Vec<String> = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-nostats".into(),
            "-vaapi_device".into(),
            VAAPI_DEVICE.into(),
            "-ss".into(),
            secs(start_ms),
            "-i".into(),
            input.display().to_string(),
            "-t".into(),
            secs(dur),
            "-vf".into(),
            "format=nv12,hwupload,scale_vaapi=w=1920:h=1080".into(),
            "-c:v".into(),
            "h264_vaapi".into(),
            "-qp".into(),
            "20".into(),
        ];
        push_audio(&mut args);
        args.push(output.display().to_string());
        (output, ffmpeg_run(&args))
    } else {
        let output = output_path(&input, "-trim", "mp4");
        let args: Vec<String> = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-nostats".into(),
            "-i".into(),
            input.display().to_string(),
            "-ss".into(),
            secs(start_ms),
            "-t".into(),
            secs(dur),
            "-c".into(),
            "copy".into(),
            "-movflags".into(),
            "+faststart".into(),
            output.display().to_string(),
        ];
        (output, ffmpeg_run(&args))
    };
    if let Err(e) = result {
        return fail_json("trim", &e);
    }
    print_receipt("trim", &input, &output, extra)
}

/* ---------------- bundle (one-command showcase publisher) ---------------- */

/// `00:00` under an hour, `HH:MM:SS` from an hour up (floor to whole seconds).
fn format_chapter_ts(ms: u64) -> String {
    let total_s = ms / 1000;
    let h = total_s / 3600;
    let m = (total_s % 3600) / 60;
    let s = total_s % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Map a timestamp (ms) from the original timeline into the cleaned timeline by
/// subtracting the total dropped duration before it. `None` when `ts_ms` falls
/// inside a dropped range `[a, b)` (the chapter's content was cut away).
fn rebase_timestamp(ts_ms: u64, dropped: &[(u64, u64)]) -> Option<u64> {
    let mut removed = 0u64;
    for &(a, b) in dropped {
        if ts_ms >= a && ts_ms < b {
            return None;
        }
        if ts_ms >= b {
            removed += b - a;
        }
    }
    Some(ts_ms.saturating_sub(removed))
}

/// Clean chapter list for the published cut: RETAKE chapters (and chapters that
/// fall inside a dropped range) are omitted, remaining timestamps rebased.
fn rebase_chapters(chapters: &[Chapter], dropped: &[(u64, u64)]) -> Vec<Chapter> {
    let mut sorted: Vec<&Chapter> = chapters.iter().collect();
    sorted.sort_by_key(|c| c.ts_ms);
    let mut out = Vec::new();
    for c in sorted {
        if is_retake(&c.label) {
            continue;
        }
        let Some(ts) = rebase_timestamp(c.ts_ms, dropped) else {
            continue;
        };
        let label = c.label.trim();
        let label = if label.is_empty() { "Chapter" } else { label };
        out.push(Chapter {
            ts_ms: ts,
            label: label.to_string(),
        });
    }
    out
}

/// Markdown chapter list (`00:00 Intro`, `01:14 Pipeline demo`, ...).
fn render_chapters_md(chapters: &[Chapter], dropped: &[(u64, u64)]) -> String {
    let rebased = rebase_chapters(chapters, dropped);
    let mut out = String::from("# Chapters\n");
    if !rebased.is_empty() {
        out.push('\n');
        for ch in &rebased {
            out.push_str(&format!("{} {}\n", format_chapter_ts(ch.ts_ms), ch.label));
        }
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
struct BundlePaths {
    input: PathBuf,
    cleaned: Option<PathBuf>,
    web_mp4: PathBuf,
    sheet_png: PathBuf,
    chapters_md: PathBuf,
    vertical_mp4: Option<PathBuf>,
}

/// All bundle output paths derive from the original input stem, including the
/// `-clean.mkv` intermediate when RETAKEs were dropped.
fn bundle_paths(input: &Path, cleaned: bool, vertical: bool) -> BundlePaths {
    BundlePaths {
        input: input.to_path_buf(),
        cleaned: cleaned.then(|| output_path(input, "-clean", "mkv")),
        web_mp4: output_path(input, "-web", "mp4"),
        sheet_png: output_path(input, "-sheet", "png"),
        chapters_md: output_path(input, "-chapters", "md"),
        vertical_mp4: vertical.then(|| output_path(input, "-vertical", "mp4")),
    }
}

/// Compact `obs-clip bundle` manifest; `vertical_mp4` appears only for --vertical.
fn bundle_manifest(
    paths: &BundlePaths,
    duration_ms: Option<u64>,
    size_bytes: u64,
    codec: &str,
) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("input".into(), json!(paths.input.display().to_string()));
    m.insert(
        "cleaned".into(),
        match &paths.cleaned {
            Some(p) => json!(p.display().to_string()),
            None => Value::Null,
        },
    );
    m.insert("web_mp4".into(), json!(paths.web_mp4.display().to_string()));
    m.insert(
        "sheet_png".into(),
        json!(paths.sheet_png.display().to_string()),
    );
    m.insert(
        "chapters_md".into(),
        json!(paths.chapters_md.display().to_string()),
    );
    if let Some(v) = &paths.vertical_mp4 {
        m.insert("vertical_mp4".into(), json!(v.display().to_string()));
    }
    let duration_s = duration_ms
        .map(|ms| ((ms as f64) / 1000.0 * 1000.0).round() / 1000.0)
        .unwrap_or(0.0);
    m.insert(
        "probe".into(),
        json!({"duration_s": duration_s, "size_bytes": size_bytes, "codec": codec}),
    );
    Value::Object(m)
}

fn video_codec_name(probe: &Value) -> String {
    probe
        .get("streams")
        .and_then(|s| s.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|s| s.get("codec_type").and_then(|t| t.as_str()) == Some("video"))
        })
        .and_then(|s| s.get("codec_name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

const BUNDLE_HELP: &str = "usage: obs-clip bundle <file> [--vertical]\n\
  One-command showcase publisher (thermal_guard_c checked first).\n\
  If RETAKE chapters exist (<stem>.chapters.json or ffprobe chapters), autocuts\n\
  them losslessly into <stem>-clean.mkv first; otherwise works from <file>.\n\
  Exports 1080p VAAPI H.264 <stem>-web.mp4, 4x3 <stem>-sheet.png and\n\
  <stem>-chapters.md (clean chapter list rebased after dropped RETAKE ranges).\n\
  --vertical   also exports 9:16 VAAPI <stem>-vertical.mp4\n\
  Prints one-line JSON manifest:\n\
  {input, cleaned, web_mp4, sheet_png, chapters_md, vertical_mp4?, probe:{duration_s,size_bytes,codec}}\n\
  (cleaned is the <stem>-clean.mkv path when RETAKEs were cut, else null)";

fn parse_bundle_args(args: &[String]) -> Result<(String, bool), String> {
    let mut file: Option<String> = None;
    let mut vertical = false;
    for raw in args {
        let a = raw.trim();
        match a {
            "--vertical" => vertical = true,
            other if other.starts_with('-') => {
                return Err(format!("unknown option {other:?}"));
            }
            other => {
                if file.is_none() {
                    file = Some(other.to_string());
                } else {
                    return Err(format!("unexpected argument {other:?}"));
                }
            }
        }
    }
    let file = file.ok_or("missing clip path")?;
    Ok((file, vertical))
}

fn op_bundle(args_in: &[String]) -> i32 {
    if args_in.iter().any(|a| a == "-h" || a == "--help") {
        println!("{BUNDLE_HELP}");
        return 0;
    }
    let (file, vertical) = match parse_bundle_args(args_in) {
        Ok(v) => v,
        Err(e) => return fail_json("bundle", &e),
    };
    let input = match resolve_input(Some(&file)) {
        Ok(p) => p,
        Err(e) => return fail_json("bundle", &e),
    };
    // Thermal gate first: bundle always performs VAAPI transcodes.
    if let Some(code) = heavy_gate_named("bundle", true) {
        return code;
    }
    let probe = match ffprobe_media(&input) {
        Ok(v) => v,
        Err(e) => return fail_json("bundle", &e),
    };
    let total_ms = match media_duration_ms(&probe) {
        Some(d) if d > 0 => d,
        _ => return fail_json("bundle", "could not read media duration from ffprobe"),
    };
    let chapters: Vec<Chapter> = match load_chapters_sidecar(&input) {
        Some(list) => list
            .into_iter()
            .map(|(ts_ms, label)| Chapter { ts_ms, label })
            .collect(),
        None => parse_ffprobe_chapters(&probe),
    };
    let (dropped, kept, _saved) = autocut_ranges(&chapters, total_ms);
    let cleaned = if dropped.is_empty() {
        None
    } else {
        if kept.is_empty() {
            return fail_json(
                "bundle",
                "all content is inside RETAKE ranges; nothing would remain",
            );
        }
        let clean_path = output_path(&input, "-clean", "mkv");
        if let Err(e) = autocut_lossless(&input, &clean_path, &kept) {
            return fail_json("bundle", &e);
        }
        Some(clean_path)
    };
    let work: &Path = cleaned.as_deref().unwrap_or(&input);
    let paths = bundle_paths(&input, cleaned.is_some(), vertical);

    // 1080p VAAPI H.264 web export.
    let mut args = vaapi_base(work);
    args.push("-vf".into());
    args.push("format=nv12,hwupload,scale_vaapi=w=1920:h=1080".into());
    for s in ["-c:v", "h264_vaapi", "-qp", "20"] {
        args.push(s.into());
    }
    push_audio(&mut args);
    args.push(paths.web_mp4.display().to_string());
    if let Err(e) = ffmpeg_run(&args) {
        return fail_json("bundle", &e);
    }

    // 4x3 contact sheet.
    let mut args = ffmpeg_base(work);
    for s in ["-vf", "fps=1/10,scale=480:-1,tile=4x3", "-frames:v", "1"] {
        args.push(s.into());
    }
    args.push(paths.sheet_png.display().to_string());
    if let Err(e) = ffmpeg_run(&args) {
        return fail_json("bundle", &e);
    }

    // Rebased chapters.md.
    let md = render_chapters_md(&chapters, &dropped);
    if let Err(e) = std::fs::write(&paths.chapters_md, md) {
        return fail_json(
            "bundle",
            &format!("write {}: {e}", paths.chapters_md.display()),
        );
    }

    // Optional 9:16 vertical export.
    if let Some(vout) = &paths.vertical_mp4 {
        let mut args = vaapi_base(work);
        args.push("-vf".into());
        args.push(
            "crop=trunc(ih*9/16/2)*2:trunc(ih/2)*2:(iw-trunc(ih*9/16/2)*2)/2:0,format=nv12,hwupload,scale_vaapi=w=1080:h=1920"
                .into(),
        );
        for s in ["-c:v", "h264_vaapi", "-qp", "20"] {
            args.push(s.into());
        }
        push_audio(&mut args);
        args.push(vout.display().to_string());
        if let Err(e) = ffmpeg_run(&args) {
            return fail_json("bundle", &e);
        }
    }

    let out_probe = ffprobe_media(&paths.web_mp4).ok();
    let duration_ms = out_probe.as_ref().and_then(media_duration_ms);
    let codec = out_probe.as_ref().map(video_codec_name).unwrap_or_default();
    let size_bytes = std::fs::metadata(&paths.web_mp4)
        .map(|m| m.len())
        .unwrap_or(0);
    println!(
        "{}",
        bundle_manifest(&paths, duration_ms, size_bytes, &codec)
    );
    0
}

/* ---------------- captions (local whisper.cpp subtitles) ---------------- */

const CAPTIONS_HELP: &str = "usage: obs-clip captions <file> [--burn] [--model <path>]\n\
  Local subtitle generator using whisper.cpp (hardware-agnostic).\n\
  Whisper binary discovery: OBS_WHISPER_BIN env, then whisper_bin in config.toml,\n\
  then whisper-cli / whisper-cpp / main on PATH.\n\
  Model: --model <ggml-*.bin>, else OBS_WHISPER_MODEL env, else whisper_model in config.toml.\n\
  Extracts 16 kHz mono WAV into a scratch temp dir, writes <stem>.srt next to the\n\
  clip, deletes the temp WAV. Missing binary/model prints an actionable JSON error\n\
  {\"ok\":false,\"error\":...,\"hint\":...} and exits 1 (never crashes).\n\
  --burn  also burn subtitles into <stem>-captioned.mp4 via h264_vaapi
  (thermal_guard_c is checked before whisper/captions runs, with or without --burn)";

#[derive(Debug, PartialEq, Eq)]
struct CaptionsArgs {
    file: String,
    burn: bool,
    model: Option<String>,
}

fn parse_captions_args(args: &[String]) -> Result<CaptionsArgs, String> {
    let mut file: Option<String> = None;
    let mut burn = false;
    let mut model: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].trim();
        if a == "--burn" {
            burn = true;
            i += 1;
        } else if a == "--model" {
            let v = args
                .get(i + 1)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or("--model requires a path")?;
            model = Some(v.to_string());
            i += 2;
        } else if let Some(v) = a.strip_prefix("--model=") {
            let v = v.trim();
            if v.is_empty() {
                return Err("--model requires a path".into());
            }
            model = Some(v.to_string());
            i += 1;
        } else if a.starts_with('-') {
            return Err(format!("unknown option {a:?}"));
        } else if file.is_none() {
            file = Some(a.to_string());
            i += 1;
        } else {
            return Err(format!("unexpected argument {a:?}"));
        }
    }
    let file = file.ok_or("missing clip path")?;
    Ok(CaptionsArgs { file, burn, model })
}

/// `<parent>/<stem>.srt` next to the source clip.
fn srt_path_for(input: &Path) -> PathBuf {
    output_path(input, "", "srt")
}

/// whisper.cpp CLI args writing `<prefix>.srt` next to the clip.
fn whisper_args(model: &Path, wav: &Path, srt: &Path) -> Vec<String> {
    vec![
        "-m".into(),
        model.display().to_string(),
        "-f".into(),
        wav.display().to_string(),
        "-osrt".into(),
        "-of".into(),
        srt.with_extension("").display().to_string(),
    ]
}

/// Single-quote a path for an ffmpeg filtergraph option (`'` -> `'\''`).
fn escape_subtitles_path(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

fn burn_subtitles(input: &Path, srt: &Path, output: &Path) -> Result<(), String> {
    let filter = format!(
        "subtitles={},format=nv12,hwupload",
        escape_subtitles_path(&srt.display().to_string())
    );
    let mut args = vaapi_base(input);
    args.push("-vf".into());
    args.push(filter);
    for s in ["-c:v", "h264_vaapi", "-qp", "20"] {
        args.push(s.into());
    }
    push_audio(&mut args);
    args.push(output.display().to_string());
    ffmpeg_run(&args)
}

fn temp_work_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("obs-clip-{tag}-{}-{nanos}", std::process::id()))
}

fn op_captions(args_in: &[String]) -> i32 {
    if args_in.iter().any(|a| a == "-h" || a == "--help") {
        println!("{CAPTIONS_HELP}");
        return 0;
    }
    let parsed = match parse_captions_args(args_in) {
        Ok(v) => v,
        Err(e) => return fail_json("captions", &e),
    };
    let input = match resolve_input(Some(&parsed.file)) {
        Ok(p) => p,
        Err(e) => return fail_json("captions", &e),
    };
    // Whisper transcription is CPU/GPU heavy: always enforce the thermal guard
    // before invoking whisper (not only for --burn).
    if captions_heavy_gate(parsed.burn) {
        if let Some(code) = heavy_gate_named("captions", true) {
            return code;
        }
    }
    let path_dirs = path_dirs_from(env_nonempty("PATH").as_deref());
    let whisper_bin = discover_whisper_bin(
        env_nonempty("OBS_WHISPER_BIN").as_deref(),
        config_get("whisper_bin").as_deref(),
        &path_dirs,
    );
    let Some(whisper_bin) = whisper_bin else {
        println!(
            "{}",
            json!({
                "ok": false,
                "error": "whisper binary not found",
                "hint": "Install whisper.cpp (whisper-cli) or set OBS_WHISPER_BIN and whisper_model in config.toml"
            })
        );
        return 1;
    };
    let model_raw = declared_model(
        parsed.model.as_deref(),
        env_nonempty("OBS_WHISPER_MODEL").as_deref(),
        config_get("whisper_model").as_deref(),
    );
    let Some(model_raw) = model_raw else {
        println!(
            "{}",
            json!({
                "ok": false,
                "error": "whisper model not found",
                "hint": "Pass --model <ggml-*.bin> or set whisper_model in config.toml"
            })
        );
        return 1;
    };
    let model = expand_tilde(&model_raw);
    if !model.is_file() {
        println!(
            "{}",
            json!({
                "ok": false,
                "error": format!("whisper model not found: {}", model.display()),
                "hint": "Pass --model <ggml-*.bin> or set whisper_model in config.toml"
            })
        );
        return 1;
    }
    let srt = srt_path_for(&input);
    let tmp = temp_work_dir("captions");
    if let Err(e) = std::fs::create_dir_all(&tmp) {
        return fail_json("captions", &format!("create {}: {e}", tmp.display()));
    }
    let wav = tmp.join("audio.wav");
    let outcome: Result<Option<PathBuf>, String> = (|| {
        let extract_args: Vec<String> = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-nostats".into(),
            "-i".into(),
            input.display().to_string(),
            "-vn".into(),
            "-ac".into(),
            "1".into(),
            "-ar".into(),
            "16000".into(),
            "-c:a".into(),
            "pcm_s16le".into(),
            wav.display().to_string(),
        ];
        ffmpeg_run(&extract_args)?;
        let wargs = whisper_args(&model, &wav, &srt);
        let out = Command::new(&whisper_bin)
            .args(&wargs)
            .output()
            .map_err(|e| format!("spawn {}: {e}", whisper_bin.display()))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let msg = if stderr.trim().is_empty() {
                stdout.to_string()
            } else {
                stderr.to_string()
            };
            return Err(format!(
                "{} exited {}: {}",
                whisper_bin.display(),
                out.status,
                tail(&msg, 800)
            ));
        }
        if !srt.is_file() {
            return Err(format!("whisper did not produce {}", srt.display()));
        }
        if parsed.burn {
            let captured = output_path(&input, "-captioned", "mp4");
            burn_subtitles(&input, &srt, &captured)?;
            return Ok(Some(captured));
        }
        Ok(None)
    })();
    let _ = std::fs::remove_file(&wav);
    let _ = std::fs::remove_dir_all(&tmp);
    match outcome {
        Ok(captured) => {
            let mut receipt = json!({
                "ok": true,
                "op": "captions",
                "input": input.display().to_string(),
                "srt": srt.display().to_string(),
                "model": model.display().to_string(),
                "whisper_bin": whisper_bin.display().to_string(),
                "burn": parsed.burn,
            });
            if let Some(c) = captured {
                let size = std::fs::metadata(&c).map(|m| m.len()).unwrap_or(0);
                receipt["captioned_mp4"] = json!(c.display().to_string());
                receipt["size"] = json!(size);
            }
            println!("{receipt}");
            0
        }
        Err(e) => fail_json("captions", &e),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let op = args.first().map(String::as_str).unwrap_or("");
    let code = match op {
        "" | "-h" | "--help" | "help" => {
            println!("{USAGE}");
            0
        }
        "list" => {
            println!("{}", list_clips());
            0
        }
        "probe" => op_probe(args.get(1).map(String::as_str)),
        "remux" => op_remux(args.get(1).map(String::as_str)),
        "web" => op_web(&args[1..]),
        "gif" => op_gif(&args[1..]),
        "vertical" => op_vertical(args.get(1).map(String::as_str)),
        "blur" => op_blur(&args[1..]),
        "sheet" => op_sheet(args.get(1).map(String::as_str)),
        "autocut" => op_autocut(&args[1..]),
        "trim" => op_trim(&args[1..]),
        "bundle" => op_bundle(&args[1..]),
        "captions" => op_captions(&args[1..]),
        "replay-quick" => op_replay_quick(&args[1..]),
        other => {
            eprintln!("obs-clip: unknown subcommand {other}\n{USAGE}");
            2
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obs_rust_cli::is_executable_file;

    #[test]
    fn blur_region_validation() {
        assert_eq!(parse_region("10:20:300:400").unwrap(), (10, 20, 300, 400));
        assert_eq!(parse_region("0:0:1:1").unwrap(), (0, 0, 1, 1));
        assert_eq!(parse_region(" 5 : 6 : 7 : 8 ").unwrap(), (5, 6, 7, 8));
        // Wrong arity.
        assert!(parse_region("1:2:3").is_err());
        assert!(parse_region("1:2:3:4:5").is_err());
        assert!(parse_region("").is_err());
        // Non-integers, negatives, decimals, plus signs, empty fields.
        assert!(parse_region("a:b:c:d").is_err());
        assert!(parse_region("-1:2:3:4").is_err());
        assert!(parse_region("1.5:2:3:4").is_err());
        assert!(parse_region("+1:2:3:4").is_err());
        assert!(parse_region("1::3:4").is_err());
        assert!(parse_region("1:2:3:").is_err());
        // Zero width/height is rejected.
        assert!(parse_region("1:2:0:4").is_err());
        assert!(parse_region("1:2:3:0").is_err());
        // Overflow is rejected.
        assert!(parse_region("1:2:3:99999999999999999999").is_err());
    }

    #[test]
    fn blur_box_timing_validation() {
        let b = parse_blur_box("10:20:300:400").unwrap();
        assert_eq!((b.x, b.y, b.w, b.h), (10, 20, 300, 400));
        assert_eq!((b.start, b.end), (None, None));
        let b = parse_blur_box(" 10:20:300:400 @ 1.5 - 3.25 ").unwrap();
        assert_eq!((b.start, b.end), (Some(1.5), Some(3.25)));
        let b = parse_blur_box("0:0:1:1@0-2").unwrap();
        assert_eq!((b.start, b.end), (Some(0.0), Some(2.0)));
        for bad in [
            "10:20:300:400@",
            "10:20:300:400@5",
            "10:20:300:400@5-5",
            "10:20:300:400@5-3",
            "10:20:300:400@-1-2",
            "10:20:300:400@1-",
            "10:20:300:400@a-b",
            "10:20:300:400@1-2-3",
            "1:2:0:4@1-2",
        ] {
            assert!(parse_blur_box(bad).is_err(), "{bad} should fail");
        }
    }

    #[test]
    fn blur_arg_parsing_keeps_positional_and_adds_repeatable_box() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let a = parse_blur_args(&s(&["clip.mkv", "10:20:300:400"])).unwrap();
        assert_eq!(a.file, "clip.mkv");
        assert_eq!(a.boxes.len(), 1);
        assert_eq!(
            (a.boxes[0].x, a.boxes[0].y, a.boxes[0].w, a.boxes[0].h),
            (10, 20, 300, 400)
        );
        assert!(!a.pick);

        let a =
            parse_blur_args(&s(&["clip.mkv", "--box", "1:2:3:4", "--box=5:6:7:8@2-4.5"])).unwrap();
        assert_eq!(a.boxes.len(), 2);
        assert_eq!((a.boxes[1].start, a.boxes[1].end), (Some(2.0), Some(4.5)));

        let a = parse_blur_args(&s(&["--pick", "clip.mkv"])).unwrap();
        assert!(a.pick);
        assert!(a.boxes.is_empty());

        let a = parse_blur_args(&s(&["clip.mkv", "1:2:3:4", "--pick"])).unwrap();
        assert!(a.pick);
        assert_eq!(a.boxes.len(), 1);

        assert!(parse_blur_args(&s(&["clip.mkv"])).is_err());
        assert!(parse_blur_args(&s(&[])).is_err());
        assert!(parse_blur_args(&s(&["clip.mkv", "--box"])).is_err());
        assert!(parse_blur_args(&s(&["clip.mkv", "--box", "bad"])).is_err());
        assert!(parse_blur_args(&s(&["clip.mkv", "--nope"])).is_err());
        assert!(parse_blur_args(&s(&["clip.mkv", "1:2:3:4", "5:6:7:8"])).is_err());
        assert!(parse_blur_args(&s(&["clip.mkv", "1:2:3:4", "5:6:7:8", "--pick"])).is_err());
    }

    #[test]
    fn blur_filtergraph_single_matches_legacy_and_multi_is_chained() {
        let box1 = parse_blur_box("10:20:300:400").unwrap();
        let legacy = blur_filtergraph(std::slice::from_ref(&box1));
        assert_eq!(
            legacy,
            "[0:v]split=2[base][tmp];[tmp]crop=300:400:10:20,boxblur=16:2[blur];[base][blur]overlay=10:20,format=nv12,hwupload[v]"
        );

        let box2 = parse_blur_box("100:200:50:60@2-4.5").unwrap();
        let multi = blur_filtergraph(&[box1, box2]);
        assert!(multi.starts_with("[0:v]split=3[base][t0][t1];"), "{multi}");
        assert!(multi.contains("[t0]crop=300:400:10:20,boxblur=16:2[b0];"));
        assert!(multi.contains("[t1]crop=50:60:100:200,boxblur=16:2[b1];"));
        assert!(multi.contains("[base][b0]overlay=10:20[v0];"));
        assert!(
            multi.contains("[v0][b1]overlay=100:200:enable='between(t,2,4.5)'[v1];"),
            "{multi}"
        );
        assert!(multi.ends_with("[v1]format=nv12,hwupload[v]"), "{multi}");

        // A single timed box uses the generalized graph (no legacy shortcut).
        let timed = parse_blur_box("10:20:300:400@1-2").unwrap();
        let single_timed = blur_filtergraph(&[timed]);
        assert!(single_timed.starts_with("[0:v]split=2[base][t0];"));
        assert!(single_timed.contains("overlay=10:20:enable='between(t,1,2)'[v0];"));
        assert!(single_timed.ends_with("[v0]format=nv12,hwupload[v]"));
    }

    #[test]
    fn blur_pick_without_slurp_reports_clear_error() {
        let dir = temp_fixture("slurp-missing");
        let missing = dir.join("no-such-slurp");
        let err = slurp_box_with(&missing).unwrap_err();
        assert!(err.contains("slurp not found"), "{err}");
        assert!(err.contains("--pick") || err.contains("region"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn blur_pick_parses_slurp_output() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_fixture("slurp-ok");
        let bin = dir.join("slurp");
        std::fs::write(&bin, b"#!/bin/sh\nprintf '12:34:56:78\\n'\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let b = slurp_box_with(&bin).unwrap();
        assert_eq!((b.x, b.y, b.w, b.h), (12, 34, 56, 78));
        assert_eq!((b.start, b.end), (None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn web_export_dimensions() {
        assert_eq!(web_dims(720).unwrap(), (1280, 720));
        assert_eq!(web_dims(1080).unwrap(), (1920, 1080));
        assert_eq!(web_dims(1440).unwrap(), (2560, 1440));
        assert_eq!(web_dims(2160).unwrap(), (3840, 2160));
        assert!(web_dims(480).is_err());
        assert!(web_dims(0).is_err());
    }

    #[test]
    fn web_arg_parsing() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let w = parse_web_args(&s(&["clip.mkv"])).unwrap();
        assert_eq!(w.file, "clip.mkv");
        assert_eq!(w.res, 1080);
        assert_eq!(w.max_mb, None);
        assert!(!w.copy);
        let w = parse_web_args(&s(&["clip.mkv", "--res", "720"])).unwrap();
        assert_eq!((w.file.as_str(), w.res), ("clip.mkv", 720));
        let w = parse_web_args(&s(&["--res=1440", "clip.mkv"])).unwrap();
        assert_eq!((w.file.as_str(), w.res), ("clip.mkv", 1440));
        let w = parse_web_args(&s(&["clip.mkv", "--max-mb", "8", "--copy"])).unwrap();
        assert_eq!(w.max_mb, Some(8.0));
        assert!(w.copy);
        let w = parse_web_args(&s(&["--max-mb=2.5", "clip.mkv"])).unwrap();
        assert_eq!(w.max_mb, Some(2.5));
        assert!(parse_web_args(&s(&[])).is_err());
        assert!(parse_web_args(&s(&["clip.mkv", "--res"])).is_err());
        assert!(parse_web_args(&s(&["clip.mkv", "--res", "abc"])).is_err());
        assert!(parse_web_args(&s(&["a.mkv", "b.mkv"])).is_err());
        assert!(parse_web_args(&s(&["clip.mkv", "--max-mb"])).is_err());
        assert!(parse_web_args(&s(&["clip.mkv", "--max-mb", "0"])).is_err());
        assert!(parse_web_args(&s(&["clip.mkv", "--max-mb", "-2"])).is_err());
        assert!(parse_web_args(&s(&["clip.mkv", "--bogus"])).is_err());
    }

    #[test]
    fn max_mb_bitrate_math() {
        // ((8 * 8192 * 0.92) / 20) - 192 = 2822.656 -> 2822 kbps.
        assert_eq!(max_mb_video_kbps(8.0, 20.0, 192).unwrap(), 2822);
        // ((2 * 8192 * 0.92) / 10) - 192 = 1315.328 -> 1315 kbps.
        assert_eq!(max_mb_video_kbps(2.0, 10.0, 192).unwrap(), 1315);
        // Larger cap / shorter clip scales up.
        assert_eq!(max_mb_video_kbps(16.0, 10.0, 192).unwrap(), 11866);
        // 1 MB over 60 s leaves a negative video budget after 192 kbps audio.
        assert!(max_mb_video_kbps(1.0, 60.0, 192).is_err());
        // Bad inputs are rejected, never NaN/inf.
        assert!(max_mb_video_kbps(0.0, 10.0, 192).is_err());
        assert!(max_mb_video_kbps(-1.0, 10.0, 192).is_err());
        assert!(max_mb_video_kbps(8.0, 0.0, 192).is_err());
        assert!(max_mb_video_kbps(f64::NAN, 10.0, 192).is_err());
        assert!(max_mb_video_kbps(8.0, f64::INFINITY, 192).is_err());
    }

    #[test]
    fn gif_arg_parsing_and_filters() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let g = parse_gif_args(&s(&["clip.mkv"])).unwrap();
        assert_eq!(
            g,
            GifArgs {
                file: "clip.mkv".into(),
                fps: 15,
                width: 960,
                start_ms: None,
                end_ms: None,
                copy: false,
            }
        );
        let g = parse_gif_args(&s(&[
            "clip.mkv",
            "--fps",
            "24",
            "--width",
            "640",
            "--start",
            "00:01.500",
            "--end",
            "4",
            "--copy",
        ]))
        .unwrap();
        assert_eq!(g.fps, 24);
        assert_eq!(g.width, 640);
        assert_eq!(g.start_ms, Some(1_500));
        assert_eq!(g.end_ms, Some(4_000));
        assert_eq!(g.duration_ms(), Some(2_500));
        assert_eq!(g.start_ms_or_zero(), 1_500);
        assert!(g.copy);
        let g = parse_gif_args(&s(&["--fps=10", "--width=480", "clip.mkv"])).unwrap();
        assert_eq!((g.fps, g.width), (10, 480));
        // End only means start at 0.
        let g = parse_gif_args(&s(&["clip.mkv", "--end=3"])).unwrap();
        assert_eq!(
            (g.start_ms, g.end_ms, g.duration_ms()),
            (None, Some(3_000), Some(3_000))
        );
        // Validation.
        assert!(parse_gif_args(&s(&[])).is_err());
        assert!(parse_gif_args(&s(&["clip.mkv", "--fps"])).is_err());
        assert!(parse_gif_args(&s(&["clip.mkv", "--fps", "0"])).is_err());
        assert!(parse_gif_args(&s(&["clip.mkv", "--fps", "61"])).is_err());
        assert!(parse_gif_args(&s(&["clip.mkv", "--width", "8"])).is_err());
        assert!(parse_gif_args(&s(&["clip.mkv", "--start", "5", "--end", "5"])).is_err());
        assert!(parse_gif_args(&s(&["clip.mkv", "--end", "2", "--start", "5"])).is_err());
        assert!(parse_gif_args(&s(&["clip.mkv", "--bogus"])).is_err());
        assert!(parse_gif_args(&s(&["a.mkv", "b.mkv"])).is_err());
        // Two-pass filters share the same fps/scale chain.
        assert!(gif_palette_filter(15, 960).contains("fps=15,scale=960:-1:flags=lanczos"));
        assert!(gif_palette_filter(15, 960).contains("palettegen"));
        let use_f = gif_paletteuse_filter(15, 960);
        assert!(use_f.contains("[0:v]fps=15,scale=960:-1:flags=lanczos[x]"));
        assert!(use_f.contains("[x][1:v]paletteuse"));
    }

    #[test]
    fn replay_quick_arg_parsing() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        assert_eq!(
            parse_replay_quick_args(&s(&[])).unwrap(),
            ReplayQuickArgs {
                last_s: 20.0,
                max_mb: 8.0,
                copy: false,
            }
        );
        assert_eq!(
            parse_replay_quick_args(&s(&["--last", "12.5", "--max-mb", "4", "--copy"])).unwrap(),
            ReplayQuickArgs {
                last_s: 12.5,
                max_mb: 4.0,
                copy: true,
            }
        );
        assert_eq!(
            parse_replay_quick_args(&s(&["--last=30", "--max-mb=2.5"])).unwrap(),
            ReplayQuickArgs {
                last_s: 30.0,
                max_mb: 2.5,
                copy: false,
            }
        );
        assert!(parse_replay_quick_args(&s(&["--last"])).is_err());
        assert!(parse_replay_quick_args(&s(&["--last", "0"])).is_err());
        assert!(parse_replay_quick_args(&s(&["--last", "-5"])).is_err());
        assert!(parse_replay_quick_args(&s(&["--max-mb", "0"])).is_err());
        assert!(parse_replay_quick_args(&s(&["--max-mb", "abc"])).is_err());
        assert!(parse_replay_quick_args(&s(&["--bogus"])).is_err());
        assert!(parse_replay_quick_args(&s(&["clip.mkv"])).is_err());
    }

    #[test]
    fn thermal_guard_refuses_within_two_degrees() {
        assert!(thermal_refusal(Some(85.0), 87.0));
        assert!(thermal_refusal(Some(90.0), 87.0));
        assert!(!thermal_refusal(Some(84.9), 87.0));
        assert!(!thermal_refusal(Some(40.0), 87.0));
        assert!(!thermal_refusal(None, 87.0));
        // Custom guard from config.
        assert!(thermal_refusal(Some(78.5), 80.0));
        assert!(!thermal_refusal(Some(77.5), 80.0));
    }

    #[test]
    fn captions_thermal_gate_is_always_applied_before_whisper() {
        assert!(captions_heavy_gate(false));
        assert!(captions_heavy_gate(true));
    }

    #[test]
    fn output_names_keep_stem_and_directory() {
        let p = Path::new("/tmp/clips/demo.mkv");
        assert_eq!(
            output_path(p, "-web", "mp4"),
            PathBuf::from("/tmp/clips/demo-web.mp4")
        );
        assert_eq!(
            output_path(p, "-redacted", "mp4"),
            PathBuf::from("/tmp/clips/demo-redacted.mp4")
        );
        assert_eq!(
            output_path(p, "-sheet", "png"),
            PathBuf::from("/tmp/clips/demo-sheet.png")
        );
        assert_eq!(
            output_path(Path::new("clip.mkv"), "", "mp4"),
            PathBuf::from("clip.mp4")
        );
    }

    #[test]
    fn tail_truncates_from_the_end_safely() {
        assert_eq!(tail("  hello  ", 10), "hello");
        assert_eq!(tail("abcdef", 3), "def");
        let uni = "é".repeat(30);
        let t = tail(&uni, 5);
        assert_eq!(t.chars().count(), 5);
        assert!(t.chars().all(|c| c == 'é'));
    }

    #[test]
    fn trim_timestamps_parse_all_formats() {
        assert_eq!(parse_timestamp_ms("0").unwrap(), 0);
        assert_eq!(parse_timestamp_ms("90").unwrap(), 90_000);
        assert_eq!(parse_timestamp_ms(" 5 ").unwrap(), 5_000);
        assert_eq!(parse_timestamp_ms("10.5").unwrap(), 10_500);
        assert_eq!(parse_timestamp_ms("0.05").unwrap(), 50);
        assert_eq!(parse_timestamp_ms("1:05").unwrap(), 65_000);
        assert_eq!(parse_timestamp_ms("01:02:03").unwrap(), 3_723_000);
        assert_eq!(parse_timestamp_ms("1:02:03.5").unwrap(), 3_723_500);
        assert_eq!(parse_timestamp_ms("00:00:01.250").unwrap(), 1_250);
        assert_eq!(parse_timestamp_ms("1:02:03.05").unwrap(), 3_723_050);
        assert_eq!(parse_timestamp_ms("90:00").unwrap(), 5_400_000);
        assert_eq!(parse_timestamp_ms("100:00:00").unwrap(), 360_000_000);
    }

    #[test]
    fn trim_timestamps_reject_malformed_values() {
        for bad in [
            "",
            "   ",
            "-1",
            "+5",
            "abc",
            "1:",
            ":1",
            "1::2",
            "1:2:3:4",
            "1:60",
            "1:2:60",
            "1:60:00",
            "1.2345",
            "1.2.3",
            "1:2:3.",
            "1:2:.5",
            "1:2:3.a",
            "99999999999999999999999",
            "1:99999999999999999999",
        ] {
            assert!(
                parse_timestamp_ms(bad).is_err(),
                "{bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn trim_range_requires_start_before_end() {
        assert_eq!(parse_trim_range("10", "20").unwrap(), (10_000, 20_000));
        assert_eq!(
            parse_trim_range("00:05.5", "01:00:00").unwrap(),
            (5_500, 3_600_000)
        );
        assert!(parse_trim_range("10", "10").is_err());
        assert!(parse_trim_range("20", "10").is_err());
        assert!(parse_trim_range("0:20", "0:10").is_err());
        assert!(parse_trim_range("bad", "10").is_err());
        assert!(parse_trim_range("10", "bad").is_err());
    }

    fn ch(ts_ms: u64, label: &str) -> Chapter {
        Chapter {
            ts_ms,
            label: label.to_string(),
        }
    }

    #[test]
    fn autocut_drops_from_previous_chapter_to_retake() {
        // intro at 5s, RETAKE at 15s -> drop [5s, 15s], keep [0,5s) and [15s,end].
        let chapters = [ch(5_000, "intro"), ch(15_000, "RETAKE")];
        let (dropped, kept, saved) = autocut_ranges(&chapters, 30_000);
        assert_eq!(dropped, vec![(5_000, 15_000)]);
        assert_eq!(kept, vec![(0, 5_000), (15_000, 30_000)]);
        assert_eq!(saved, 10_000);
    }

    #[test]
    fn autocut_retake_at_start_drops_from_zero() {
        let (dropped, kept, saved) = autocut_ranges(&[ch(3_000, "Retake")], 10_000);
        assert_eq!(dropped, vec![(0, 3_000)]);
        assert_eq!(kept, vec![(3_000, 10_000)]);
        assert_eq!(saved, 3_000);
    }

    #[test]
    fn autocut_multiple_retakes() {
        let chapters = [
            ch(2_000, "intro"),
            ch(8_000, "RETAKE"),
            ch(12_000, "take2"),
            ch(20_000, "retake take 3"),
        ];
        let (dropped, kept, saved) = autocut_ranges(&chapters, 30_000);
        assert_eq!(dropped, vec![(2_000, 8_000), (12_000, 20_000)]);
        assert_eq!(kept, vec![(0, 2_000), (8_000, 12_000), (20_000, 30_000)]);
        assert_eq!(saved, 14_000);
    }

    #[test]
    fn autocut_adjacent_retakes_merge() {
        // First RETAKE at 1s (prev 0), second at 5s (prev 1s) -> merged [0,5s].
        let chapters = [ch(1_000, "RETAKE"), ch(5_000, "RETAKE")];
        let (dropped, kept, saved) = autocut_ranges(&chapters, 10_000);
        assert_eq!(dropped, vec![(0, 5_000)]);
        assert_eq!(kept, vec![(5_000, 10_000)]);
        assert_eq!(saved, 5_000);
        // Same timestamps collapse to one range, not a zero-width drop.
        let (dropped, kept, _) =
            autocut_ranges(&[ch(4_000, "retake"), ch(4_000, "RETAKE")], 10_000);
        assert_eq!(dropped, vec![(0, 4_000)]);
        assert_eq!(kept, vec![(4_000, 10_000)]);
    }

    #[test]
    fn autocut_retake_at_end_and_beyond_duration() {
        let chapters = [ch(2_000, "intro"), ch(9_000, "RETAKE")];
        let (dropped, kept, saved) = autocut_ranges(&chapters, 10_000);
        assert_eq!(dropped, vec![(2_000, 9_000)]);
        assert_eq!(kept, vec![(0, 2_000), (9_000, 10_000)]);
        assert_eq!(saved, 7_000);
        // Retake past the media end clamps to total duration.
        let chapters = [ch(5_000, "intro"), ch(40_000, "RETAKE")];
        let (dropped, kept, saved) = autocut_ranges(&chapters, 30_000);
        assert_eq!(dropped, vec![(5_000, 30_000)]);
        assert_eq!(kept, vec![(0, 5_000)]);
        assert_eq!(saved, 25_000);
    }

    #[test]
    fn autocut_no_retakes_is_clean_noop() {
        let chapters = [ch(1_000, "intro"), ch(5_000, "outro")];
        let (dropped, kept, saved) = autocut_ranges(&chapters, 10_000);
        assert!(dropped.is_empty());
        assert_eq!(kept, vec![(0, 10_000)]);
        assert_eq!(saved, 0);
        // No chapters at all.
        let (dropped, kept, saved) = autocut_ranges(&[], 10_000);
        assert!(dropped.is_empty());
        assert_eq!(kept, vec![(0, 10_000)]);
        assert_eq!(saved, 0);
        // A RETAKE at 0 has nothing before it to drop.
        let (dropped, kept, saved) = autocut_ranges(&[ch(0, "RETAKE")], 10_000);
        assert!(dropped.is_empty());
        assert_eq!(kept, vec![(0, 10_000)]);
        assert_eq!(saved, 0);
    }

    #[test]
    fn autocut_labels_are_case_insensitive_and_sorted() {
        assert!(is_retake("RETAKE"));
        assert!(is_retake("retake"));
        assert!(is_retake("  Retake take 2 "));
        assert!(is_retake("RETAKE2"));
        assert!(!is_retake("intro"));
        assert!(!is_retake("not a retake"));
        assert!(!is_retake(""));
        // Chapters supplied out of order are sorted by ts before applying rules.
        let chapters = [ch(20_000, "RETAKE"), ch(5_000, "intro")];
        let (dropped, kept, saved) = autocut_ranges(&chapters, 30_000);
        assert_eq!(dropped, vec![(5_000, 20_000)]);
        assert_eq!(kept, vec![(0, 5_000), (20_000, 30_000)]);
        assert_eq!(saved, 15_000);
    }

    #[test]
    fn autocut_ranges_json_shape() {
        assert_eq!(
            ranges_json(&[(0, 1_000), (5_000, 6_000)]),
            json!([[0, 1000], [5000, 6000]])
        );
        assert_eq!(ranges_json(&[]), json!([]));
    }

    #[test]
    fn ffprobe_chapters_and_duration_parse() {
        let probe = json!({
            "format": {"duration": "12.345"},
            "streams": [
                {"codec_type": "video"},
                {"codec_type": "audio"}
            ],
            "chapters": [
                {"start_time": "1.500000", "tags": {"title": "intro"}},
                {"start_time": "6.000000", "tags": {"Title": "RETAKE take 2"}}
            ]
        });
        assert_eq!(media_duration_ms(&probe), Some(12_345));
        assert!(has_audio_stream(&probe));
        let chapters = parse_ffprobe_chapters(&probe);
        assert_eq!(
            chapters,
            vec![ch(1_500, "intro"), ch(6_000, "RETAKE take 2")]
        );
        assert!(parse_ffprobe_chapters(&json!({})).is_empty());
        assert!(!has_audio_stream(
            &json!({"streams": [{"codec_type": "video"}]})
        ));
        assert_eq!(media_duration_ms(&json!({})), None);
    }

    #[test]
    fn autocut_web_filter_has_expected_labels() {
        let f = build_autocut_web_filter(&[(0, 2_000), (5_000, 9_000)], true);
        assert!(f.contains("[0:v]trim=start=0.000:end=2.000"));
        assert!(f.contains("concat=n=2:v=1:a=1[vc][aout]"));
        assert!(f.contains("scale_vaapi=w=1920:h=1080[vout]"));
        assert!(f.contains("[0:a]atrim=start=5.000:end=9.000"));
        let single = build_autocut_web_filter(&[(1_000, 4_000)], false);
        assert!(single.contains("[0:v]trim=start=1.000:end=4.000"));
        assert!(single.contains("[vout]"));
        assert!(!single.contains("atrim"));
    }

    #[test]
    fn concat_paths_escape_single_quotes() {
        assert_eq!(
            escape_concat_path(Path::new("/tmp/a b/seg-0000.mkv")),
            "/tmp/a b/seg-0000.mkv"
        );
        assert_eq!(
            escape_concat_path(Path::new("/tmp/it's/seg.mkv")),
            "/tmp/it'\\''s/seg.mkv"
        );
    }

    /* ---------------- bundle tests ---------------- */

    #[test]
    fn chapter_timestamps_format_mmss_and_hms() {
        assert_eq!(format_chapter_ts(0), "00:00");
        assert_eq!(format_chapter_ts(999), "00:00");
        assert_eq!(format_chapter_ts(1_000), "00:01");
        assert_eq!(format_chapter_ts(74_000), "01:14");
        assert_eq!(format_chapter_ts(59 * 60_000 + 59_000), "59:59");
        assert_eq!(format_chapter_ts(3_600_000), "01:00:00");
        assert_eq!(format_chapter_ts(3_723_000), "01:02:03");
        assert_eq!(format_chapter_ts(36_000_000 + 125_000), "10:02:05");
    }

    #[test]
    fn rebase_timestamp_subtracts_dropped_time_before_it() {
        let dropped = [(1_000, 3_000), (5_000, 6_500)];
        // Inside dropped ranges -> None (content was cut).
        assert_eq!(rebase_timestamp(0, &dropped), Some(0));
        assert_eq!(rebase_timestamp(999, &dropped), Some(999));
        assert_eq!(rebase_timestamp(1_000, &dropped), None);
        assert_eq!(rebase_timestamp(2_999, &dropped), None);
        // End of a dropped range is kept and shifted by the full drop.
        assert_eq!(rebase_timestamp(3_000, &dropped), Some(1_000));
        assert_eq!(rebase_timestamp(4_999, &dropped), Some(2_999));
        assert_eq!(rebase_timestamp(5_000, &dropped), None);
        assert_eq!(rebase_timestamp(6_500, &dropped), Some(3_000));
        assert_eq!(rebase_timestamp(10_000, &dropped), Some(6_500));
        // No drops -> identity.
        assert_eq!(rebase_timestamp(12_345, &[]), Some(12_345));
        // Timestamp before any drop is untouched.
        assert_eq!(rebase_timestamp(500, &[(1_000, 2_000)]), Some(500));
    }

    #[test]
    fn chapters_md_rebases_and_drops_retakes() {
        // Timeline: Intro 0, Demo 2s, RETAKE at 4s drops [2s,4s), Pipeline 5s.
        let chapters = [
            ch(0, "Intro"),
            ch(2_000, "Demo"),
            ch(4_000, "RETAKE take 2"),
            ch(5_000, "Pipeline demo"),
        ];
        let (dropped, kept, saved) = autocut_ranges(&chapters, 8_000);
        assert_eq!(dropped, vec![(2_000, 4_000)]);
        assert_eq!(kept, vec![(0, 2_000), (4_000, 8_000)]);
        assert_eq!(saved, 2_000);
        let md = render_chapters_md(&chapters, &dropped);
        assert_eq!(md, "# Chapters\n\n00:00 Intro\n00:03 Pipeline demo\n");
        // Demo sat at the start of the dropped range and the RETAKE itself is gone.
        assert!(!md.contains("Demo"));
        assert!(!md.to_ascii_lowercase().contains("retake"));
    }

    #[test]
    fn chapters_md_multiple_retakes_rebase_cumulatively() {
        // Original: 0 A, 1s RETAKE, 3s B, 6s RETAKE, 8s C, 65s D.
        // Drops: [0,1s) and [3s,6s) = 4s total.
        let chapters = [
            ch(0, "A"),
            ch(1_000, "RETAKE"),
            ch(3_000, "B"),
            ch(6_000, "retake"),
            ch(8_000, "C"),
            ch(65_000, "D"),
        ];
        let (dropped, _, saved) = autocut_ranges(&chapters, 70_000);
        assert_eq!(dropped, vec![(0, 1_000), (3_000, 6_000)]);
        assert_eq!(saved, 4_000);
        let rebased = rebase_chapters(&chapters, &dropped);
        assert_eq!(
            rebased,
            vec![ch(4_000, "C"), ch(61_000, "D")],
            "A and B fell inside dropped ranges; C/D shift by 4s"
        );
        let md = render_chapters_md(&chapters, &dropped);
        assert_eq!(md, "# Chapters\n\n00:04 C\n01:01 D\n");
    }

    #[test]
    fn chapters_md_without_retakes_keeps_original_times() {
        let chapters = [ch(0, "Intro"), ch(74_000, " Pipeline demo ")];
        let md = render_chapters_md(&chapters, &[]);
        assert_eq!(md, "# Chapters\n\n00:00 Intro\n01:14 Pipeline demo\n");
        // Unsorted input is ordered by timestamp.
        let md = render_chapters_md(&[ch(74_000, "B"), ch(0, "A")], &[]);
        assert_eq!(md, "# Chapters\n\n00:00 A\n01:14 B\n");
    }

    #[test]
    fn chapters_md_handles_empty_labels_and_no_chapters() {
        assert_eq!(render_chapters_md(&[], &[]), "# Chapters\n");
        assert_eq!(
            render_chapters_md(&[ch(1_000, "  ")], &[]),
            "# Chapters\n\n00:01 Chapter\n"
        );
        // Retake-only chapters produce an empty list.
        assert_eq!(
            render_chapters_md(&[ch(1_000, "RETAKE")], &[(0, 1_000)]),
            "# Chapters\n"
        );
    }

    #[test]
    fn chapters_md_hour_boundary() {
        let chapters = [ch(0, "Start"), ch(3_723_000, "Later")];
        assert_eq!(
            render_chapters_md(&chapters, &[]),
            "# Chapters\n\n00:00 Start\n01:02:03 Later\n"
        );
    }

    #[test]
    fn bundle_paths_derive_all_outputs_from_input_stem() {
        let input = Path::new("/tmp/clips/crm-demo.mkv");
        let p = bundle_paths(input, false, false);
        assert_eq!(p.input, PathBuf::from("/tmp/clips/crm-demo.mkv"));
        assert_eq!(p.cleaned, None);
        assert_eq!(p.web_mp4, PathBuf::from("/tmp/clips/crm-demo-web.mp4"));
        assert_eq!(p.sheet_png, PathBuf::from("/tmp/clips/crm-demo-sheet.png"));
        assert_eq!(
            p.chapters_md,
            PathBuf::from("/tmp/clips/crm-demo-chapters.md")
        );
        assert_eq!(p.vertical_mp4, None);

        let p = bundle_paths(input, true, true);
        assert_eq!(
            p.cleaned,
            Some(PathBuf::from("/tmp/clips/crm-demo-clean.mkv"))
        );
        assert_eq!(
            p.vertical_mp4,
            Some(PathBuf::from("/tmp/clips/crm-demo-vertical.mp4"))
        );
        // Works for mp4 inputs and bare relative names too.
        let p = bundle_paths(Path::new("demo.mp4"), false, true);
        assert_eq!(p.web_mp4, PathBuf::from("demo-web.mp4"));
        assert_eq!(p.sheet_png, PathBuf::from("demo-sheet.png"));
        assert_eq!(p.chapters_md, PathBuf::from("demo-chapters.md"));
        assert_eq!(p.vertical_mp4, Some(PathBuf::from("demo-vertical.mp4")));
    }

    #[test]
    fn bundle_manifest_shape_matches_contract() {
        let input = Path::new("/tmp/clips/demo.mkv");
        let p = bundle_paths(input, true, false);
        let m = bundle_manifest(&p, Some(4_000), 123_456, "h264");
        assert_eq!(m["input"], "/tmp/clips/demo.mkv");
        assert_eq!(m["cleaned"], "/tmp/clips/demo-clean.mkv");
        assert_eq!(m["web_mp4"], "/tmp/clips/demo-web.mp4");
        assert_eq!(m["sheet_png"], "/tmp/clips/demo-sheet.png");
        assert_eq!(m["chapters_md"], "/tmp/clips/demo-chapters.md");
        assert!(m.get("vertical_mp4").is_none());
        assert_eq!(
            m["probe"],
            json!({"duration_s": 4.0, "size_bytes": 123_456, "codec": "h264"})
        );
        let keys: Vec<&str> = m.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec![
                "chapters_md",
                "cleaned",
                "input",
                "probe",
                "sheet_png",
                "web_mp4"
            ],
            "compact manifest carries exactly the contract keys"
        );
        // Vertical adds only vertical_mp4; no retake -> cleaned is null.
        let p = bundle_paths(input, false, true);
        let m = bundle_manifest(&p, Some(12_345), 0, "");
        assert_eq!(m["cleaned"], Value::Null);
        assert_eq!(m["vertical_mp4"], "/tmp/clips/demo-vertical.mp4");
        assert_eq!(m["probe"]["duration_s"], 12.345);
        assert_eq!(m["probe"]["codec"], "");
        // Missing probe duration falls back to 0.0.
        let p = bundle_paths(input, false, false);
        let m = bundle_manifest(&p, None, 7, "h264");
        assert_eq!(m["probe"]["duration_s"], 0.0);
        // The manifest serialises to a single line.
        assert!(!m.to_string().contains('\n'));
    }

    #[test]
    fn bundle_arg_parsing() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        assert_eq!(
            parse_bundle_args(&s(&["clip.mkv"])).unwrap(),
            ("clip.mkv".to_string(), false)
        );
        assert_eq!(
            parse_bundle_args(&s(&["clip.mkv", "--vertical"])).unwrap(),
            ("clip.mkv".to_string(), true)
        );
        assert_eq!(
            parse_bundle_args(&s(&["--vertical", "clip.mkv"])).unwrap(),
            ("clip.mkv".to_string(), true)
        );
        assert!(parse_bundle_args(&s(&[])).is_err());
        assert!(parse_bundle_args(&s(&["--bogus", "clip.mkv"])).is_err());
        assert!(parse_bundle_args(&s(&["a.mkv", "b.mkv"])).is_err());
    }

    #[test]
    fn video_codec_picks_first_video_stream() {
        let probe = json!({
            "streams": [
                {"codec_type": "audio", "codec_name": "aac"},
                {"codec_type": "video", "codec_name": "h264"},
                {"codec_type": "video", "codec_name": "hevc"}
            ]
        });
        assert_eq!(video_codec_name(&probe), "h264");
        assert_eq!(video_codec_name(&json!({"streams": []})), "");
        assert_eq!(video_codec_name(&json!({})), "");
    }

    /* ---------------- captions tests ---------------- */

    #[test]
    fn captions_arg_validation() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        assert_eq!(
            parse_captions_args(&s(&["clip.mkv"])).unwrap(),
            CaptionsArgs {
                file: "clip.mkv".to_string(),
                burn: false,
                model: None,
            }
        );
        assert_eq!(
            parse_captions_args(&s(&["clip.mkv", "--burn"])).unwrap(),
            CaptionsArgs {
                file: "clip.mkv".to_string(),
                burn: true,
                model: None,
            }
        );
        assert_eq!(
            parse_captions_args(&s(&["--burn", "--model", "/models/ggml.bin", "clip.mkv"]))
                .unwrap(),
            CaptionsArgs {
                file: "clip.mkv".to_string(),
                burn: true,
                model: Some("/models/ggml.bin".to_string()),
            }
        );
        assert_eq!(
            parse_captions_args(&s(&["clip.mkv", "--model=/models/ggml.bin"])).unwrap(),
            CaptionsArgs {
                file: "clip.mkv".to_string(),
                burn: false,
                model: Some("/models/ggml.bin".to_string()),
            }
        );
        assert!(parse_captions_args(&s(&[])).is_err());
        assert!(parse_captions_args(&s(&["--burn"])).is_err());
        assert!(parse_captions_args(&s(&["clip.mkv", "--bogus"])).is_err());
        assert!(parse_captions_args(&s(&["clip.mkv", "--model"])).is_err());
        assert!(parse_captions_args(&s(&["clip.mkv", "--model", ""])).is_err());
        assert!(parse_captions_args(&s(&["clip.mkv", "--model="])).is_err());
        assert!(parse_captions_args(&s(&["a.mkv", "b.mkv"])).is_err());
    }

    #[test]
    fn srt_path_derives_next_to_input() {
        assert_eq!(
            srt_path_for(Path::new("/tmp/clips/demo.mkv")),
            PathBuf::from("/tmp/clips/demo.srt")
        );
        assert_eq!(
            srt_path_for(Path::new("/tmp/clips/demo.mp4")),
            PathBuf::from("/tmp/clips/demo.srt")
        );
        assert_eq!(
            srt_path_for(Path::new("clip.mkv")),
            PathBuf::from("clip.srt")
        );
        let args = whisper_args(
            Path::new("/models/ggml-base.en.bin"),
            Path::new("/tmp/obs/audio.wav"),
            Path::new("/tmp/clips/demo.srt"),
        );
        assert_eq!(
            args,
            vec![
                "-m",
                "/models/ggml-base.en.bin",
                "-f",
                "/tmp/obs/audio.wav",
                "-osrt",
                "-of",
                "/tmp/clips/demo"
            ]
        );
    }

    #[test]
    fn subtitles_filter_path_escaping() {
        assert_eq!(
            escape_subtitles_path("/tmp/clips/demo.srt"),
            "'/tmp/clips/demo.srt'"
        );
        assert_eq!(
            escape_subtitles_path("/tmp/a b/c:d,demo.srt"),
            "'/tmp/a b/c:d,demo.srt'"
        );
        assert_eq!(
            escape_subtitles_path("/tmp/it's/demo.srt"),
            "'/tmp/it'\\''s/demo.srt'"
        );
    }

    #[test]
    fn declared_model_precedence() {
        assert_eq!(
            declared_model(Some("--cli"), Some("env"), Some("cfg")),
            Some("--cli".to_string())
        );
        assert_eq!(
            declared_model(None, Some(" env "), Some("cfg")),
            Some("env".to_string())
        );
        assert_eq!(
            declared_model(None, None, Some("cfg")),
            Some("cfg".to_string())
        );
        assert_eq!(
            declared_model(Some("  "), None, Some("cfg")),
            Some("cfg".to_string())
        );
        assert_eq!(declared_model(None, None, None), None);
        assert_eq!(declared_model(Some(""), Some("  "), Some("")), None);
    }

    #[cfg(unix)]
    fn fake_bin(dir: &Path, name: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    #[cfg(unix)]
    fn temp_fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "obs-clip-test-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn whisper_discovery_follows_env_config_then_path_order() {
        let root = temp_fixture("whisper-discovery");
        let env_dir = root.join("env");
        let cfg_dir = root.join("cfg");
        let path_dir1 = root.join("p1");
        let path_dir2 = root.join("p2");
        let empty_dir = root.join("empty");
        std::fs::create_dir_all(&empty_dir).unwrap();

        // Nothing installed -> None.
        assert_eq!(
            discover_whisper_bin(None, None, std::slice::from_ref(&empty_dir)),
            None
        );

        // PATH fallback prefers whisper-cli, then whisper-cpp, then main.
        let main_bin = fake_bin(&path_dir1, "main", 0o755);
        assert_eq!(
            discover_whisper_bin(None, None, &[path_dir1.clone(), empty_dir.clone()]),
            Some(main_bin.clone())
        );
        let cpp_bin = fake_bin(&path_dir1, "whisper-cpp", 0o755);
        assert_eq!(
            discover_whisper_bin(None, None, std::slice::from_ref(&path_dir1)),
            Some(cpp_bin.clone())
        );
        let cli_bin = fake_bin(&path_dir1, "whisper-cli", 0o755);
        assert_eq!(
            discover_whisper_bin(None, None, std::slice::from_ref(&path_dir1)),
            Some(cli_bin.clone())
        );

        // Config whisper_bin (absolute path) beats PATH.
        let cfg_bin = fake_bin(&cfg_dir, "my-whisper", 0o755);
        assert_eq!(
            discover_whisper_bin(
                None,
                Some(&cfg_bin.display().to_string()),
                std::slice::from_ref(&path_dir1)
            ),
            Some(cfg_bin.clone())
        );

        // OBS_WHISPER_BIN env beats config and PATH.
        let env_bin = fake_bin(&env_dir, "env-whisper", 0o755);
        assert_eq!(
            discover_whisper_bin(
                Some(&env_bin.display().to_string()),
                Some(&cfg_bin.display().to_string()),
                std::slice::from_ref(&path_dir1)
            ),
            Some(env_bin.clone())
        );

        // Bare env/config names resolve on PATH.
        assert_eq!(
            discover_whisper_bin(Some("whisper-cpp"), None, std::slice::from_ref(&path_dir1)),
            Some(cpp_bin.clone())
        );
        assert_eq!(
            discover_whisper_bin(None, Some("main"), std::slice::from_ref(&path_dir1)),
            Some(main_bin.clone())
        );

        // Invalid env/config entries fall through to the next source.
        assert_eq!(
            discover_whisper_bin(
                Some("/nonexistent/whisper"),
                Some("/also/missing"),
                &[path_dir2.clone(), path_dir1.clone()]
            ),
            Some(cli_bin.clone())
        );
        assert_eq!(
            discover_whisper_bin(Some("   "), Some(""), std::slice::from_ref(&empty_dir)),
            None
        );

        // Non-executable files are ignored.
        let noexec_dir = root.join("noexec");
        fake_bin(&noexec_dir, "whisper-cli", 0o644);
        assert_eq!(discover_whisper_bin(None, None, &[noexec_dir]), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn path_dirs_split_from_env_path() {
        assert_eq!(path_dirs_from(None), Vec::<PathBuf>::new());
        assert_eq!(path_dirs_from(Some("")), Vec::<PathBuf>::new());
        let dirs = path_dirs_from(Some("/usr/local/bin:/usr/bin"));
        assert_eq!(
            dirs,
            vec![PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")]
        );
    }

    #[test]
    fn executable_check_rejects_directories() {
        let dir = std::env::temp_dir();
        assert!(!is_executable_file(&dir));
        assert!(!is_executable_file(Path::new(
            "/nonexistent/obs-clip-no-such-file"
        )));
    }
}
