"""obs-rust — thin Hermes plugin delegating to the local Rust `obs-ws` CLI.

All WebSocket v5 auth, config discovery and JSON formatting live in the Rust CLI
(`cli/` in https://github.com/MCPVOT/obs-rust-omarchy). This shim never reads,
stores or prints the obs-websocket password and talks only to localhost.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path
from typing import Any, Literal

from hermes_sdk import Plugin, ToolParams

PLUGIN_NAME = "obs-rust"
TOOLSET = "obs"

plugin = Plugin()


def _bin(name: str, env_key: str) -> str:
    for candidate in (
        os.environ.get(env_key, ""),
        str(Path.home() / f".local/bin/{name}"),
        shutil.which(name) or "",
    ):
        if candidate and Path(candidate).exists():
            return candidate
    raise FileNotFoundError(
        f"{name} CLI not found. Build and install it from "
        f"https://github.com/MCPVOT/obs-rust-omarchy (cli/) to ~/.local/bin/{name}, "
        f"or set {env_key}."
    )


def _run_bin(name: str, env_key: str, *args: str, timeout: float = 15.0) -> str:
    env = dict(os.environ)
    env.setdefault("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
    proc = subprocess.run([_bin(name, env_key), *args], capture_output=True, text=True, timeout=timeout, env=env)
    out = (proc.stdout or "").strip()
    err = (proc.stderr or "").strip()
    if proc.returncode != 0:
        raise RuntimeError(err[-400:] or out[-400:] or f"{name} exited {proc.returncode}")
    return out


def _run(*args: str, timeout: float = 10.0) -> str:
    return _run_bin("obs-ws", "OBS_WS_BIN", *args, timeout=timeout)


def _spawn_detached(name: str, env_key: str) -> str:
    """Launch a GUI helper (e.g. obs-studio-hud) detached from this agent process."""
    env = dict(os.environ)
    env.setdefault("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
    path = _bin(name, env_key)
    subprocess.Popen(
        [path],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        env=env,
        start_new_session=True,
    )
    return path


def _json(text: str) -> Any:
    try:
        return json.loads(text)
    except Exception:
        return text


_PRESETS = [
    {
        "name": "x264-1080",
        "default": True,
        "use": "gameplay-safe default; CPU x264 CRF 18 veryfast high, 1080p output from 1440p base, NV12, replay buffer enabled (60s / 1024MB)",
    },
    {
        "name": "x264-1440",
        "use": "desktop/demo 1440p capture on a quiet machine; CPU x264 CRF 18 veryfast high, 2560x1440 output (no rescale), NV12, no replay buffer",
    },
    {"name": "vaapi-hevc", "use": "no-game iGPU path; VAAPI HEVC Main10 CQP 20, P010, 1440p60"},
    {"name": "vaapi-h264", "use": "VAAPI H.264 CBR 30000"},
    {"name": "nvenc", "use": "NVIDIA NVENC CQP 18"},
]


class RecordParams(ToolParams, extra="ignore"):
    action: Literal["start", "stop", "toggle", "pause"] = "toggle"
    stream: Literal["start", "stop", "toggle", "state"] | None = None
    replay: Literal["save", "state", "start", "stop", "toggle", "last"] | None = None


class SourcesParams(ToolParams, extra="ignore"):
    source: str = ""


class StudioParams(ToolParams, extra="ignore"):
    action: Literal["doctor", "repair", "chapter", "scene", "presets", "apply_profile"]
    label: str = ""
    scene: str = ""
    preset: Literal["vaapi-hevc", "vaapi-h264", "nvenc", "x264-1080", "x264-1440"] | None = None
    dry_run: bool = False


class WindowParams(ToolParams, extra="ignore"):
    action: Literal["open", "close", "move", "size", "zoom", "hud"]
    value: str = ""


class ClipParams(ToolParams, extra="ignore"):
    op: Literal["list", "probe", "remux", "web", "vertical", "blur", "sheet", "autocut", "trim", "bundle", "captions"]
    path: str = ""
    region: str = ""
    start: str = ""
    end: str = ""
    res: str = ""
    web: bool = False
    vertical: bool = False
    burn: bool = False
    model: str = ""


@plugin.tool(toolset=TOOLSET)
def obs_rust_status() -> str:
    """Report OBS-Studio-Rust recording state (recording, paused, duration, bytes) and live stats (fps, render ms, skipped frames)."""
    rec = _json(_run("req", "GetRecordStatus"))
    stats = _json(_run("req", "GetStats"))
    r = rec.get("responseData", {}) if isinstance(rec, dict) else {}
    s = stats.get("responseData", {}) if isinstance(stats, dict) else {}
    return json.dumps({
        "ok": r.get("outputActive") is not None,
        "recording": bool(r.get("outputActive", False)),
        "paused": bool(r.get("outputPaused", False)),
        "duration_ms": r.get("outputDuration"),
        "bytes": r.get("outputBytes"),
        "fps": s.get("activeFps"),
        "render_ms": s.get("averageFrameRenderTime"),
        "skipped": s.get("skippedFrames"),
    })


@plugin.tool(toolset=TOOLSET)
def obs_rust_record(params: RecordParams) -> str:
    """Control OBS-Studio-Rust via local obs-websocket: record start/stop/toggle/pause (action), stream start/stop/toggle/state (stream), or replay buffer save/state/start/stop/toggle/last (replay, e.g. replay="save" saves the replay). Set stream or replay instead of action to control those outputs."""
    if params.stream is not None and params.replay is not None:
        return json.dumps({"ok": False, "error": "set only one of stream or replay"})
    if params.stream is not None:
        mode = str(params.stream).strip().lower()
        if mode not in ("start", "stop", "toggle", "state"):
            return json.dumps({"ok": False, "error": "stream must be start|stop|toggle|state"})
        out = _run("stream", mode)
        return json.dumps({"ok": True, "action": f"stream:{mode}", "result": _json(out)})
    if params.replay is not None:
        mode = str(params.replay).strip().lower()
        if mode not in ("save", "state", "start", "stop", "toggle", "last"):
            return json.dumps({"ok": False, "error": "replay must be save|state|start|stop|toggle|last"})
        out = _run("replay", mode)
        return json.dumps({"ok": True, "action": f"replay:{mode}", "result": _json(out)})
    action = str(params.action).lower()
    mapping = {"start": "start-record", "stop": "stop-record", "toggle": "toggle-record", "pause": "pause"}
    if action not in mapping:
        return json.dumps({"ok": False, "error": "action must be start|stop|toggle|pause"})
    return json.dumps({"ok": True, "action": action, "result": _run(mapping[action])[:400]})


@plugin.tool(toolset=TOOLSET)
def obs_rust_sources(params: SourcesParams) -> str:
    """List OBS scenes/sources and inspect the PipeWire screen capture source settings (auto-detected if source is omitted)."""
    source = str(params.source).strip()
    scenes = _run("list")
    try:
        settings = _run("settings", source) if source else _run("settings")
    except Exception as exc:
        settings = f"error: {exc}"
    return json.dumps({"scenes": scenes[:2000], "capture_source": _json(settings)})


@plugin.tool(toolset=TOOLSET)
def obs_rust_studio(params: StudioParams) -> str:
    """Run hardware/OBS diagnostics (doctor), repair stale portal + fit canvas (repair), add a live recording chapter marker (chapter with label), list/switch scenes (scene with optional scene name), list encoder presets (presets), or apply an encoder preset to the active OBS profile via obs-rust apply-profile (apply_profile with preset vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440 and optional dry_run; refuses while OBS runs)."""
    action = str(params.action).lower()
    if action == "doctor":
        return _run("doctor")
    if action == "repair":
        return _run("repair", timeout=20.0)
    if action == "chapter":
        label = str(params.label).strip() or "Chapter"
        return json.dumps({"ok": True, "action": "chapter", "result": _run("chapter", label)[:400]})
    if action == "scene":
        name = str(params.scene).strip()
        out = _run("scene", name) if name else _run("scene")
        return json.dumps({"ok": True, "action": "scene", "result": out[:1000]})
    if action == "presets":
        return json.dumps({"ok": True, "default": "x264-1080", "presets": _PRESETS})
    if action in ("apply_profile", "apply-profile"):
        cmd = ["apply-profile"]
        if params.preset:
            cmd.extend(["--preset", str(params.preset)])
        if params.dry_run:
            cmd.append("--dry-run")
        try:
            return _run_bin("obs-rust", "OBS_RUST_BIN", *cmd, timeout=20.0)
        except Exception as exc:
            return json.dumps({"ok": False, "action": "apply_profile", "error": str(exc)})
    return json.dumps({"ok": False, "error": "action must be doctor|repair|chapter|scene|presets|apply_profile"})


@plugin.tool(toolset=TOOLSET)
def obs_rust_window(params: WindowParams) -> str:
    """Control the OBS-Studio-Rust desktop window: open/focus, close, move across monitors, resize instantly (small|medium|large|full|+|-), change OBS UI text scale (+|-|0|--get), or launch the native Studio HUD (hud)."""
    action = str(params.action).lower()
    value = str(params.value).strip()
    if action == "open":
        return json.dumps({"ok": True, "result": _run_bin("obs-open", "OBS_OPEN_BIN")[:300]})
    if action == "close":
        return json.dumps({"ok": True, "result": _run_bin("obs-close", "OBS_CLOSE_BIN")[:300]})
    if action == "move":
        return json.dumps({"ok": True, "result": _run_bin("obs-move", "OBS_MOVE_BIN")[:300]})
    if action == "size":
        preset = value or "medium"
        return _run_bin("obs-size", "OBS_SIZE_BIN", preset)
    if action == "zoom":
        arg = value or "--get"
        return json.dumps({"ok": True, "result": _run_bin("obs-zoom", "OBS_ZOOM_BIN", arg, timeout=30.0)[:300]})
    if action == "hud":
        try:
            path = _spawn_detached("obs-studio-hud", "OBS_HUD_BIN")
        except Exception as exc:
            return json.dumps({"ok": False, "action": "hud", "error": str(exc)})
        return json.dumps({"ok": True, "action": "hud", "result": f"launched {path}"})
    return json.dumps({"ok": False, "error": "action must be open|close|move|size|zoom|hud"})


@plugin.tool(toolset=TOOLSET)
def obs_rust_clip(params: ClipParams) -> str:
    """List, probe, or GPU-export OBS recordings via obs-clip (VAAPI remux, 1080p web MP4, 9:16 vertical, privacy blur box x:y:w:h, contact-sheet PNG, RETAKE autocut, trim, bundle, or captions)."""
    op = str(params.op).lower()
    path = str(params.path).strip()
    if op == "list":
        return _run_bin("obs-clip", "OBS_CLIP_BIN", "list")
    if op in ("probe", "remux", "web", "vertical", "sheet", "autocut", "bundle", "captions"):
        if not path:
            return json.dumps({"ok": False, "error": f"path required for {op}"})
        cmd = [op, path]
        if op == "web" and params.res:
            cmd.extend(["--res", str(params.res)])
        if op == "autocut" and params.web:
            cmd.append("--web")
        if op == "bundle" and params.vertical:
            cmd.append("--vertical")
        if op == "captions":
            if params.burn:
                cmd.append("--burn")
            if params.model:
                cmd.extend(["--model", str(params.model)])
        return _run_bin("obs-clip", "OBS_CLIP_BIN", *cmd, timeout=240.0)
    if op == "trim":
        start = str(params.start).strip()
        end = str(params.end).strip()
        if not path or not start or not end:
            return json.dumps({"ok": False, "error": "path, start, and end required for trim"})
        cmd = ["trim", path, start, end]
        if params.web:
            cmd.append("--web")
        return _run_bin("obs-clip", "OBS_CLIP_BIN", *cmd, timeout=180.0)
    if op == "blur":
        region = str(params.region).strip()
        if not path or not region:
            return json.dumps({"ok": False, "error": "path and region (x:y:w:h) required for blur"})
        return _run_bin("obs-clip", "OBS_CLIP_BIN", "blur", path, region, timeout=180.0)
    return json.dumps({"ok": False, "error": "op must be list|probe|remux|web|vertical|blur|sheet|autocut|trim|bundle|captions"})
