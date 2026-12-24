//! "Rice Windows for Handheld". Runs only when the user presses the button in Settings: nothing at
//! startup, in the setup wizard, or in a theme change may call `apply`.
//! `apply` writes the snapshot to disk before the first registry write; `restore` undoes exactly what the
//! snapshot lists, including deleting values that did not exist before.
use anyhow::Result;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub autohide_taskbar: bool,
    pub minimal_taskbar: bool,
    pub dark_glass_theme: bool,
    pub large_targets: bool,
    pub hide_desktop_icons: bool,
    /// Accent RGB from the active theme.
    pub accent: Option<u32>,
    pub wallpaper: Option<PathBuf>,
}

/// One line per change, for the confirmation page.
pub fn preview(_o: &Options) -> Vec<String> { vec![] }
pub fn is_applied(_dir: &Path) -> bool { false }
pub fn apply(_dir: &Path, _o: &Options) -> Result<()> { super::unsupported() }
pub fn restore(_dir: &Path) -> Result<()> { super::unsupported() }
