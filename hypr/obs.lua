-- OBS-Studio-Rust: float on the left monitor so it never tiles into a column next to
-- Hermes. On Omarchy a floating-mode workspace (ws 32) auto-arranges floating windows
-- into its own slot (that overrides any size/move rule — it is not a bug), so geometry
-- is managed there; drag the Omarchy titlebar or SUPER + left-drag to move,
-- SUPER + right-drag to resize. SUPER+ALT+M flips OBS left <-> right (obs-move).
--
-- Do NOT set hyprbars:no_bar on OBS: it removes the Omarchy titlebar (with the ×
-- close / min / max buttons), leaving the Wayland window with no visible frame.
o.window({ class = "^io\\.github\\.obs_rust\\.OBSStudioRust$" }, { float = true })