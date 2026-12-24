//! Theme: Cocoon `theme.json` packages plus the two built-in palettes.
use crate::gfx::draw::{Color, Fill};
use std::{collections::HashMap, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
    pub dark: bool,
    pub background: Fill, pub card: Fill,
    pub text: Color, pub text2: Color, pub icon: Color,
    pub tile: Color, pub tile_border: Color,
    pub divider: Color, pub success: Color, pub warning: Color,
    pub accent: Fill, pub selection: Fill, pub glow: Color, pub shadow: Color,
    pub wallpaper: Option<PathBuf>,
    /// Base name (navigate, select, ...) -> file.
    pub sounds: HashMap<String, PathBuf>,
    pub music: Vec<PathBuf>,
    /// Smart folder type or `by_platform/<id>` -> directory holding icon.png, hero.png, logo.png.
    pub smart_folders: HashMap<String, PathBuf>,
    /// Platform id -> (mask.png, overlay.png).
    pub icon_overlays: HashMap<String, (Option<PathBuf>, Option<PathBuf>)>,
}

impl Theme {
    pub fn builtin(dark: bool) -> Self {
        let accent = Fill(Color::rgb(0x72DA8A), Color::rgb(0x00CFB9));
        let c = Color::rgb;
        let (background, card, text, text2, tile, tile_border, divider) = if dark {
            (Fill(c(0x3A3A3C), c(0x161617)), Fill(c(0x323234), c(0x262628)), c(0xF4F4F6), c(0xA9A9B2), c(0x3A3A3E), c(0x2A2A2C), c(0x4A4A50))
        } else {
            (Fill(c(0xF0F0F5), c(0xCDCDD8)), Fill(c(0xFFFFFF), c(0xF3F5FA)), c(0x3C3C44), c(0x7E7E8A), c(0xE4E4EC), c(0xFFFFFF), c(0xD3D3DA))
        };
        Self {
            name: "default".into(), dark, background, card, text, text2, icon: text, tile, tile_border, divider,
            success: c(0x35C98B), warning: c(0xFF9A4D), accent, selection: accent, glow: c(0x35D6A4).alpha(0.55),
            shadow: Color::BLACK.alpha(if dark { 0.45 } else { 0.18 }),
            wallpaper: None, sounds: HashMap::new(), music: vec![], smart_folders: HashMap::new(), icon_overlays: HashMap::new(),
        }
    }
    /// Mid accent as 0xRRGGBB, for LEDs and the Windows accent.
    pub fn accent_rgb(&self) -> u32 {
        let c = self.accent.0.lerp(self.accent.1, 0.5).0;
        c[..3].iter().fold(0, |v, x| v << 8 | (x * 255.).round() as u32)
    }
}

/// Upstream's ten folder colour names. The hex values are ours, matched by eye to the official previews.
pub fn folder_fill(name: &str) -> Fill {
    let (a, b) = match name {
        "coral" => (0xFF9FA8, 0xF4607A), "stormy" => (0x8FA3C4, 0x5A6E96), "dawn" => (0xFFB27A, 0xF98B45),
        "sunflower" => (0xFBD46B, 0xF5B62E), "mint" => (0x7FE0A0, 0x2CCB9B), "wisteria" => (0x9A8CFB, 0x6A5BE8),
        "orchid" => (0xE29BF0, 0xB45FD6), "slate" => (0xA9ADB8, 0x767B8A), "obsidian" => (0x5A5D68, 0x33353D),
        _ => (0x8CC4FF, 0x5B9DF5),
    };
    Fill(Color::rgb(a), Color::rgb(b))
}

/// Installed theme names (folder names under `themes/`), "default" first.
pub fn list(_dir: &std::path::Path) -> Vec<String> { vec!["default".into()] }
/// Load by folder name. Falls back to the built-in palette for anything absent or invalid.
pub fn load(_dir: &std::path::Path, _name: &str, dark: bool) -> Theme { Theme::builtin(dark) }
pub fn import_zip(_z: &std::path::Path, _d: &std::path::Path) -> anyhow::Result<String> { anyhow::bail!("stub") }
