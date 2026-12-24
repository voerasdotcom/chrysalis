//! User settings, stored as JSON beside the database. API keys live in `sys::secret`, not here.
use crate::gfx::draw::Glass;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ThemeMode { Light, Dark, Oled, System }
/// What to hold during a game to open the in-game menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameButton { View, Menu, Both, Off }
impl GameButton {
    pub const ALL: [(Self, &str); 4] = [(Self::View, "Hold View (Select)"), (Self::Menu, "Hold Menu (Start)"), (Self::Both, "Hold View + Menu"), (Self::Off, "Off")];
    /// XInput button bits.
    pub fn mask(self) -> u16 { match self { Self::View => 0x20, Self::Menu => 0x10, Self::Both => 0x30, Self::Off => 0 } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Material { Solid, Glass }
/// Used when `rows` is 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RowStyle { Standard, Carousel, CoverFlow }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sort { Manual, AZ, RecentlyPlayed, MostPlayed, DateAdded, Platform }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Density { pub rows: i32, pub cols: i32 }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub setup_done: bool,
    pub theme: String,
    pub theme_mode: ThemeMode,
    /// Overrides the theme accent. #RRGGBB pair, top and bottom.
    pub accent: Option<(String, String)>,
    pub wallpaper: Option<PathBuf>,
    /// Backdrop follows the focused game's hero art instead of the wallpaper.
    pub backdrop_follows_focus: bool,
    pub material: Material,
    pub glass_blur: f32, pub glass_refraction: f32, pub glass_tint: f32, pub glass_rim_strength: f32,
    pub glass_highlight: bool, pub glass_on_tiles: bool,
    /// Fraction of the screen height given to the hero preview.
    pub hero_split: f32,
    pub page_mode: bool,
    pub zoom: usize,
    pub densities: Vec<Density>,
    pub row_style: RowStyle,
    pub sort: Sort,
    pub show_labels: bool,
    pub always_show_hints: bool,
    pub clock_24h: bool,
    pub show_hidden: bool,
    pub sfx_volume: f32, pub music_volume: f32,
    pub playtime_tracking: bool,
    pub scan_steam: bool, pub scan_xbox: bool, pub scan_epic: bool, pub scan_gog: bool,
    /// File-name globs that are never games. User-editable.
    pub noise: Vec<String>,
    /// Emulator name -> exe path.
    pub emulators: std::collections::BTreeMap<String, PathBuf>,
    /// Platform id -> preferred player id.
    pub players: std::collections::BTreeMap<String, String>,
    pub scraper_order: Vec<String>,
    pub scraper_art: Vec<crate::model::ArtKind>,
    pub picnic_dirs: Vec<PathBuf>,
    pub led_theme_sync: bool,
    pub start_with_windows: bool,
    pub auto_update: bool,
    /// A folder on Home for every new system, and for the first PC port.
    pub auto_folders: bool,
    /// Play Virtual Console games from their original ROM instead of in Cemu.
    pub original_roms: bool,
    pub game_button: GameButton,
}

impl Default for Config {
    fn default() -> Self {
        use crate::model::ArtKind::*;
        Self {
            setup_done: false, theme: "default".into(), theme_mode: ThemeMode::Dark, accent: None, wallpaper: None,
            backdrop_follows_focus: true, material: Material::Glass,
            glass_blur: 6., glass_refraction: 0.25, glass_tint: 0.55, glass_rim_strength: 0.5, glass_highlight: true, glass_on_tiles: false,
            hero_split: 0.42, page_mode: true, zoom: 1,
            densities: vec![Density { rows: 1, cols: 5 }, Density { rows: 2, cols: 8 }, Density { rows: 3, cols: 11 }, Density { rows: 4, cols: 14 }],
            row_style: RowStyle::Standard, sort: Sort::RecentlyPlayed, show_labels: true, always_show_hints: true, clock_24h: false, show_hidden: false,
            sfx_volume: 0.6, music_volume: 0.35, playtime_tracking: true,
            scan_steam: true, scan_xbox: true, scan_epic: true, scan_gog: true,
            noise: ["unins*.exe", "UnityCrashHandler*.exe", "CrashReportClient.exe", "CrashReporter*.exe", "vc_redist*.exe", "vcredist*.exe",
                "dxsetup.exe", "dxwebsetup.exe", "UEPrereqSetup*.exe", "config.exe", "updater.exe", "dotnet*.exe", "oalinst.exe", "crashpad_handler.exe"]
                .map(String::from).to_vec(),
            emulators: Default::default(), players: Default::default(),
            scraper_order: ["steamgriddb", "screenscraper", "igdb", "howlongtobeat"].map(String::from).to_vec(),
            scraper_art: vec![Grid, Hero, Logo, Icon], picnic_dirs: vec![], led_theme_sync: false, start_with_windows: false, auto_update: true, auto_folders: true, original_roms: false, game_button: GameButton::View,
        }
    }
}

impl Config {
    /// Out-of-range values from a hand-edited file are clamped rather than rejected.
    pub fn sanitize(mut self) -> Self {
        for (v, hi) in [(&mut self.glass_blur, 10.), (&mut self.glass_refraction, 1.), (&mut self.glass_tint, 1.), (&mut self.glass_rim_strength, 1.),
            (&mut self.sfx_volume, 1.), (&mut self.music_volume, 1.)] { *v = if v.is_finite() { v.clamp(0., hi) } else { 0. } }
        self.hero_split = if self.hero_split.is_finite() { self.hero_split.clamp(0., 0.65) } else { 0.42 };
        if self.densities.is_empty() { self.densities = Self::default().densities }
        for d in &mut self.densities { d.rows = d.rows.clamp(1, 5); d.cols = d.cols.clamp(3, 16) }
        self.zoom = self.zoom.min(self.densities.len() - 1);
        self
    }
    /// A missing file means first run. A corrupt one is kept as .bad and defaults are used.
    pub fn load(path: &Path) -> Self {
        let Ok(s) = std::fs::read_to_string(path) else { return Self::default() };
        serde_json::from_str::<Self>(&s).map(Self::sanitize).unwrap_or_else(|e| {
            log::error!("settings.json: {e}; keeping a copy as settings.bad");
            let _ = std::fs::copy(path, path.with_extension("bad"));
            Self::default()
        })
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        Ok(std::fs::rename(tmp, path)?)
    }
    pub fn density(&self) -> Density { self.densities[self.zoom] }
    pub fn glass(&self) -> Glass {
        Glass { blur: self.glass_blur, refraction: self.glass_refraction, tint: self.glass_tint, rim: self.glass_rim_strength, highlight: self.glass_highlight }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clamps_and_survives_partial_files() {
        let c: Config = serde_json::from_str(r#"{"zoom": 99, "glass_blur": 400.0, "densities": [{"rows": 0, "cols": 90}]}"#).unwrap();
        let c = c.sanitize();
        assert_eq!((c.zoom, c.glass_blur, c.density()), (0, 10., Density { rows: 1, cols: 16 }));
        assert!(!c.noise.is_empty());
    }
}
