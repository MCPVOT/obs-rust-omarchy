-- OBS-Studio-Rust: float on the left monitor so it never tiles into a column next to
-- Hermes. On Omarchy a floating-mode workspace (ws 32) auto-arranges floating windows
-- into its own slot (that overrides any size/move rule — it is not a bug), so geometry
-- is managed there; drag the Omarchy titlebar or SUPER + left-drag to move,
-- SUPER + right-drag to resize. SUPER+ALT+M flips OBS left <-> right (obs-move).
--
-- Do NOT set hyprbars:no_bar on OBS: it removes the Omarchy titlebar (with the ×
-- close / min / max buttons), leaving the Wayland window with no visible frame.
o.window({ class = "^io\\.github\\.obs_rust\\.OBSStudioRust$" }, { float = true })

-- OBS Studio HUD (native Tauri v2 app): always a compact centered floating cockpit,
-- never tiled into a tall column (designed for ~1100×860 – 1280×860).
o.window({ class = "^obs-studio-hud$" }, { float = true, center = true, size = { 1180, 840 } })

-- Global record keys: F1 = start, F2 = stop, F3 = save replay, F4 = privacy cover toggle.
-- Hyprland consumes F1–F4 compositor-wide, so they fire with ANY window focused (fullscreen
-- games included) and the game never sees them. OBS's own F1/F2 hotkeys only work while the
-- OBS window has focus on Wayland.
o.bind("F1", "OBS Rust: start recording (global)", "obs-ws start-record")
o.bind("F2", "OBS Rust: stop recording (global)", "obs-ws stop-record")
o.bind("F3", "OBS Rust: save replay buffer (global)", "obs-ws replay save")
o.bind("F4", "OBS Rust: privacy cover toggle (global)", "obs-ws cover toggle")