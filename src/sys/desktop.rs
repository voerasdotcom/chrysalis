//! Shell-level actions: exit to desktop, focus restoration, startup entry.
use anyhow::Result;

/// Make sure explorer.exe and the taskbar are running and in front. The caller minimises or closes its window afterwards.
pub fn ensure_shell() -> Result<()> { super::unsupported() }
/// Bring our own window back after a game, without fighting overlays.
pub fn restore_focus(_hwnd: isize) -> Result<()> { super::unsupported() }
/// HKCU Run entry. Never replaces the Winlogon shell.
pub fn set_start_with_windows(_on: bool) -> Result<()> { super::unsupported() }
pub fn open_uri(_uri: &str) -> Result<()> { super::unsupported() }
/// Windows accent and light/dark preference: (accent RGB, is_dark).
pub fn system_theme() -> Option<(u32, bool)> { None }
pub fn activate_existing() -> Result<()> { Ok(()) }
