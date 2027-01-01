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
from typing import Any, Mapping

PLUGIN_NAME = "obs-rust"
TOOLSET = "obs"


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


def tool_status(args: Mapping[str, Any] | None = None) -> str:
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


def tool_record(args: Mapping[str, Any] | None = None) -> str:
    action = str((args or {}).get("action", "toggle")).lower()
    mapping = {"start": "start-record", "stop": "stop-record", "toggle": "toggle-record", "pause": "pause"}
    if action not in mapping:
        return json.dumps({"ok": False, "error": "action must be start|stop|toggle|pause"})
    return json.dumps({"ok": True, "action": action, "result": _run(mapping[action])[:400]})


def tool_sources(args: Mapping[str, Any] | None = None) -> str:
    source = str((args or {}).get("source", "")).strip()
    scenes = _run("list")
    try:
        settings = _run("settings", source) if source else _run("settings")
    except Exception as exc:
        settings = f"error: {exc}"
    return json.dumps({"scenes": scenes[:2000], "capture_source": _json(settings)})


def tool_studio(args: Mapping[str, Any] | None = None) -> str:
    data = args or {}
    action = str(data.get("action", "doctor")).lower()
    if action == "doctor":
        return _run("doctor")
    if action == "repair":
        return _run("repair", timeout=20.0)
    if action == "chapter":
        label = str(data.get("label", "")).strip() or "Chapter"
        return json.dumps({"ok": True, "action": "chapter", "result": _run("chapter", label)[:400]})
    if action == "scene":
        name = str(data.get("scene", "")).strip()
        out = _run("scene", name) if name else _run("scene")
        return json.dumps({"ok": True, "action": "scene", "result": out[:1000]})
    return json.dumps({"ok": False, "error": "action must be doctor|repair|chapter|scene"})


def tool_window(args: Mapping[str, Any] | None = None) -> str:
    data = args or {}
    action = str(data.get("action", "open")).lower()
    value = str(data.get("value", "")).strip()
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


def tool_clip(args: Mapping[str, Any] | None = None) -> str:
    data = args or {}
    op = str(data.get("op", "list")).lower()
    path = str(data.get("path", "")).strip()
    if op == "list":
        return _run_bin("obs-clip", "OBS_CLIP_BIN", "list")
    if op in ("probe", "remux", "web", "vertical", "sheet", "autocut", "bundle", "captions"):
        if not path:
            return json.dumps({"ok": False, "error": f"path required for {op}"})
        cmd = [op, path]
        if op == "web" and data.get("res"):
            cmd.extend(["--res", str(data["res"])])
        if op == "autocut" and data.get("web"):
            cmd.append("--web")
        if op == "bundle" and data.get("vertical"):
            cmd.append("--vertical")
        if op == "captions":
            if data.get("burn"):
                cmd.append("--burn")
            if data.get("model"):
                cmd.extend(["--model", str(data["model"])])
        return _run_bin("obs-clip", "OBS_CLIP_BIN", *cmd, timeout=240.0)
    if op == "trim":
        start = str(data.get("start", "")).strip()
        end = str(data.get("end", "")).strip()
        if not path or not start or not end:
            return json.dumps({"ok": False, "error": "path, start, and end required for trim"})
        cmd = ["trim", path, start, end]
        if data.get("web"):
            cmd.append("--web")
        return _run_bin("obs-clip", "OBS_CLIP_BIN", *cmd, timeout=180.0)
    if op == "blur":
        region = str(data.get("region", "")).strip()
        if not path or not region:
            return json.dumps({"ok": False, "error": "path and region (x:y:w:h) required for blur"})
        return _run_bin("obs-clip", "OBS_CLIP_BIN", "blur", path, region, timeout=180.0)
    return json.dumps({"ok": False, "error": "op must be list|probe|remux|web|vertical|blur|sheet|autocut|trim|bundle|captions"})


def _schema(name: str, description: str, properties: Mapping[str, Any], required: list[str] | None = None) -> dict:
    return {
        "name": name,
        "description": description,
        "parameters": {"type": "object", "properties": dict(properties), "required": list(required or [])},
    }


def register(ctx: Any) -> None:
    """Register thin obs-rust tools backed by the Rust CLI."""
    ctx.register_tool(
        name="obs_rust_status",
        toolset=TOOLSET,
        schema=_schema(
            "obs_rust_status",
            "Report OBS-Studio-Rust recording state (recording, paused, duration, bytes) and live stats (fps, render ms, skipped frames).",
            {},
        ),
        handler=tool_status,
    )
    ctx.register_tool(
        name="obs_rust_record",
        toolset=TOOLSET,
        schema=_schema(
            "obs_rust_record",
            "Start, stop, toggle, or pause/resume an OBS-Studio-Rust recording via local obs-websocket.",
            {"action": {"type": "string", "enum": ["start", "stop", "toggle", "pause"], "description": "start | stop | toggle | pause (default toggle)"}},
        ),
        handler=tool_record,
    )
    ctx.register_tool(
        name="obs_rust_sources",
        toolset=TOOLSET,
        schema=_schema(
            "obs_rust_sources",
            "List OBS scenes/sources and inspect the PipeWire screen capture source settings (auto-detected if source is omitted).",
            {"source": {"type": "string", "description": "Optional OBS input name; auto-detects PipeWire screen capture when omitted."}},
        ),
        handler=tool_sources,
    )
    ctx.register_tool(
        name="obs_rust_studio",
        toolset=TOOLSET,
        schema=_schema(
            "obs_rust_studio",
            "Run hardware/OBS diagnostics (doctor), repair stale portal + fit canvas (repair), add a live recording chapter marker (chapter), or list/switch scenes (scene).",
            {
                "action": {"type": "string", "enum": ["doctor", "repair", "chapter", "scene"], "description": "doctor | repair | chapter | scene"},
                "label": {"type": "string", "description": "Chapter label when action=chapter"},
                "scene": {"type": "string", "description": "Scene name to switch to when action=scene (omit to list)"},
            },
            required=["action"],
        ),
        handler=tool_studio,
    )
    ctx.register_tool(
        name="obs_rust_window",
        toolset=TOOLSET,
        schema=_schema(
            "obs_rust_window",
            "Control the OBS-Studio-Rust desktop window: open/focus, close, move across monitors, resize instantly (small|medium|large|full|+|-), change OBS UI text scale (+|-|0|--get), or launch the native Studio HUD (hud).",
            {
                "action": {"type": "string", "enum": ["open", "close", "move", "size", "zoom", "hud"], "description": "open | close | move | size | zoom | hud"},
                "value": {"type": "string", "description": "Preset for size (small|medium|large|full|+|-), or arg for zoom (+|-|0|--get)"},
            },
            required=["action"],
        ),
        handler=tool_window,
    )
    ctx.register_tool(
        name="obs_rust_clip",
        toolset=TOOLSET,
        schema=_schema(
            "obs_rust_clip",
            "List, probe, or GPU-export OBS recordings via obs-clip (VAAPI remux, 1080p web MP4, 9:16 vertical, privacy blur box x:y:w:h, contact-sheet PNG, RETAKE autocut, trim, bundle, or captions).",
            {
                "op": {"type": "string", "enum": ["list", "probe", "remux", "web", "vertical", "blur", "sheet", "autocut", "trim", "bundle", "captions"], "description": "list | probe | remux | web | vertical | blur | sheet | autocut | trim | bundle | captions"},
                "path": {"type": "string", "description": "Path to recording file (required for all ops except list)"},
                "region": {"type": "string", "description": "Blur box x:y:w:h when op=blur"},
                "start": {"type": "string", "description": "Start timestamp (SS, MM:SS, HH:MM:SS) when op=trim"},
                "end": {"type": "string", "description": "End timestamp (SS, MM:SS, HH:MM:SS) when op=trim"},
                "res": {"type": "string", "description": "Target height for op=web (default 1080)"},
                "web": {"type": "boolean", "description": "Transcode to VAAPI 1080p web MP4 (autocut/trim)"},
                "vertical": {"type": "boolean", "description": "Also export 9:16 vertical MP4 (bundle)"},
                "burn": {"type": "boolean", "description": "Burn SRT captions into VAAPI MP4 (captions)"},
                "model": {"type": "string", "description": "Optional ggml whisper.cpp model path (captions)"},
            },
            required=["op"],
        ),
        handler=tool_clip,
    )