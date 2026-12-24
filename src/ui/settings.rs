//! Settings, with Cocoon's category names. Rows are rebuilt from `Ctx` every time, so nothing here goes stale.
use super::{chrome::{cycle, step_refresh}, keyboard::{KeyEvent, Keyboard}, kit::*, *};
use crate::{config::{GameButton, Material, RowStyle, ThemeMode}, gfx::{draw::*, icons::Icon}, sys::{hardware::*, rice}};

const CATS: [(&str, Icon); 6] = [("Personalization", Icon::Palette), ("Library & Data", Icon::Folder), ("Integrations", Icon::Lock),
    ("Handheld Hardware", Icon::Handheld), ("Desktop", Icon::Desktop), ("System & Advanced", Icon::Settings)];
const HARDWARE: usize = 3;
/// Categories that this system has. Hardware controls and desktop changes are for Windows.
fn cats(ctx: &Ctx) -> Vec<usize> { (0..CATS.len()).filter(|i| ctx.windows || ![HARDWARE, 4].contains(i)).collect() }

const ACCENTS: [(&str, &str, &str); 5] = [("Mint", "#72DA8A", "#00CFB9"), ("Blue", "#7CC0FF", "#3D7BF0"), ("Violet", "#B49CFB", "#6A5BE8"),
    ("Coral", "#FF9FA8", "#F4607A"), ("Orange", "#FFC06A", "#F98B45")];

const SECRETS: [(&str, &str); 10] = [("steamgriddb", "SteamGridDB key"), ("screenscraper_user", "ScreenScraper user"),
    ("screenscraper_pass", "ScreenScraper password"), ("igdb_id", "IGDB client ID"), ("igdb_secret", "IGDB client secret"),
    ("screenscraper_devid", "ScreenScraper developer ID"), ("screenscraper_devpassword", "ScreenScraper developer password"), ("screenscraper_softname", "ScreenScraper software name"),
    ("retroachievements_user", "RetroAchievements user"), ("retroachievements_key", "RetroAchievements web API key")];

const LED_COLORS: [(&str, u32); 6] = [("White", 0xFFFFFF), ("Red", 0xFF3040), ("Orange", 0xFF8A20), ("Green", 0x30E080), ("Blue", 0x3080FF), ("Violet", 0x9060FF)];

const PARTS: [(&str, &str); 7] = [("Auto-hide taskbar", "The taskbar slides away until you reach for it"), ("Minimal taskbar", "Fewer buttons on the taskbar"),
    ("Dark glass theme", "Dark mode with transparency"), ("Larger touch targets", "Easier to hit on a small screen"),
    ("Hide desktop icons", "Files stay where they are"), ("Accent colour", "Use the current theme's accent"), ("Wallpaper", "Use the current wallpaper")];

pub(super) const MODES: [ScanMode; 3] = [ScanMode::OneGamePerSubfolder, ScanMode::Flat, ScanMode::RomPlatform];
pub(super) const THEME_MODES: [(ThemeMode, &str); 4] = [(ThemeMode::Light, "Light"), (ThemeMode::Dark, "Dark"), (ThemeMode::Oled, "OLED"), (ThemeMode::System, "System")];

pub(super) fn mode_name(m: ScanMode) -> &'static str {
    match m { ScanMode::OneGamePerSubfolder => "One game per subfolder", ScanMode::Flat => "Every file is a game", ScanMode::RomPlatform => "ROM folder" }
}

pub(super) fn new_rule(mode: ScanMode) -> WatchRule { WatchRule { mode, platform: None, ignore: vec![], exe_override: Default::default() } }

/// Save a watched folder and show it straight away; the app's next snapshot replaces the local copy.
pub(super) fn set_root(ctx: &mut Ctx, path: PathBuf, rule: WatchRule) {
    match ctx.roots.iter_mut().find(|r| r.path == path) {
        Some(r) => r.rule = rule.clone(),
        None => ctx.roots.push(WatchedRoot { id: -1, path: path.clone(), rule: rule.clone() }),
    }
    ctx.send(AppCmd::SetWatchedRoot(path, rule));
}

pub(super) fn accent_name(ctx: &Ctx) -> &'static str {
    match &ctx.cfg.accent {
        None => "Theme default",
        Some(a) => ACCENTS.iter().find(|x| x.1 == a.0 && x.2 == a.1).map_or("Custom", |x| x.0),
    }
}

pub(super) fn step_accent(ctx: &mut Ctx, step: i32) {
    let all: Vec<usize> = (0..=ACCENTS.len()).collect();
    let cur = match accent_name(ctx) { "Theme default" => Some(0), n => ACCENTS.iter().position(|a| a.0 == n).map(|i| i + 1) };
    let next = cycle(&all, cur, step).unwrap_or(0);
    ctx.config(|c| c.accent = next.checked_sub(1).and_then(|i| ACCENTS.get(i)).map(|a| (a.1.into(), a.2.into())));
}

/// Keep both halves of the fan curve non-decreasing while one point moves.
fn move_point(curve: &mut FanCurve, i: usize, duty: bool, by: i32) {
    let get = |p: &(u8, u8)| if duty { p.1 } else { p.0 };
    let Some(cur) = curve.get(i).map(get) else { return };
    let (lo, hi) = if duty { (0, 100) } else { (20, 100) };
    let new = (cur as i32 + by).clamp(lo, hi) as u8;
    for (j, p) in curve.iter_mut().enumerate() {
        let v = if j < i { get(p).min(new) } else if j > i { get(p).max(new) } else { new };
        if duty { p.1 = v } else { p.0 = v }
    }
}

const DEFAULT_CURVE: FanCurve = [(30, 10), (40, 20), (50, 30), (60, 40), (70, 55), (80, 70), (85, 85), (90, 100)];

#[derive(Default, Clone, PartialEq)]
enum Page { #[default] Top, Root(PathBuf), /// None = the noise list, else that folder's ignore patterns.
    Patterns(Option<PathBuf>), Emulators, Players, Fan }

#[derive(Clone)]
enum Key {
    Info, Theme, Mode, Accent, ImportTheme, Wallpaper, ClearWallpaper, Rows, Cols, PageMode, Style, Labels, Split,
    Material, Blur, Refraction, Tint, Highlight, Rim, GlassTiles, SfxVol, MusicVol, CornerHints, Backdrop,
    Store(usize), Root(PathBuf), Missing, Downloads, AddRoot, Noise, Emulators, Players, Rescan, ScrapeMissing, ScrapeAll, AutoFolders, Originals, ShowHidden,
    RootMode, RootPlatform, RootIgnore, RootRemove, Pattern(usize), AddPattern, Emulator(String), Player(String),
    Secret(&'static str, &'static str),
    Profile, Watt(usize), ApplyWatts, CpuBoost, FanPage, FanPoint(usize, bool), ApplyFan, LedMode, LedColor, LedBright, LedSync,
    Vram, ApplyVram, Pad(PadMode), Refresh, Armoury, Part(usize), Rice, Restore, Tracking, Startup, Clock24, AutoUpdate, GameButton, CheckUpdate, InstallUpdate,
}

enum Edit { Pattern(Option<PathBuf>, Option<usize>), Platform(PathBuf), Secret(&'static str) }

#[derive(Default)]
pub struct Settings {
    cat: usize, page: Page, list: List,
    /// Where to return focus after leaving a sub-page.
    top_sel: usize,
    /// Ricing parts, all off until chosen. Choosing changes nothing in Windows.
    parts: [bool; 7],
    watts: Option<Watts>, curve: Option<FanCurve>, led: Option<Led>, vram: Option<Vram>,
    kb: Option<(Keyboard, Edit)>,
    emulator: String,
}

fn toggle(title: &str, on: bool) -> Row { Row::new(title, Value::Toggle(on)) }
fn choice(title: &str, v: impl Into<String>) -> Row { Row::new(title, Value::Choice(v.into())) }
fn slider(title: &str, v: f32, label: impl Into<String>) -> Row { Row::new(title, Value::Slider(v, label.into())) }
fn open(title: impl Into<String>) -> Row { Row::new(title, Value::Chevron) }

fn vram_name(v: Vram) -> String { match v { Vram::Auto => "Auto".into(), Vram::Gb(g) => format!("{g} GB") } }

fn patterns<'a>(ctx: &'a Ctx, root: &Option<PathBuf>) -> &'a [String] {
    match root {
        None => &ctx.cfg.noise,
        Some(p) => ctx.roots.iter().find(|r| &r.path == p).map_or(&[], |r| &r.rule.ignore),
    }
}

fn edit_patterns(ctx: &mut Ctx, root: &Option<PathBuf>, f: impl FnOnce(&mut Vec<String>)) {
    match root {
        None => ctx.config(|c| f(&mut c.noise)),
        Some(p) => if let Some(mut rule) = ctx.roots.iter().find(|r| &r.path == p).map(|r| r.rule.clone()) {
            f(&mut rule.ignore);
            set_root(ctx, p.clone(), rule);
        },
    }
}

impl Settings {
    /// True while the hardware category shows, so the app knows to keep its readings fresh.
    pub fn on_hardware_page(&self) -> bool { self.cat == HARDWARE }

    fn led(&self, ctx: &Ctx) -> Led { self.led.unwrap_or(Led { mode: LedMode::Static, rgb: ctx.theme.accent_rgb(), brightness: 2 }) }

    fn watts(&self, ctx: &Ctx) -> Watts {
        let (lo, hi) = ctx.hw.caps.watts.unwrap_or((0, 0));
        let w = self.watts.or(ctx.hw.watts).unwrap_or(Watts { sustained: lo, slow: lo, fast: lo });
        let c = |v: u8| v.max(lo).min(hi);
        Watts { sustained: c(w.sustained), slow: c(w.slow), fast: c(w.fast) }
    }

    fn rice_options(&self, ctx: &Ctx) -> rice::Options {
        let [autohide_taskbar, minimal_taskbar, dark_glass_theme, large_targets, hide_desktop_icons, accent, wallpaper] = self.parts;
        rice::Options { autohide_taskbar, minimal_taskbar, dark_glass_theme, large_targets, hide_desktop_icons,
            accent: accent.then(|| ctx.theme.accent_rgb()),
            wallpaper: if wallpaper { ctx.cfg.wallpaper.clone().or_else(|| ctx.theme.wallpaper.clone()) } else { None } }
    }

    fn rows(&self, ctx: &Ctx) -> Vec<(Row, Key)> {
        let c = &ctx.cfg;
        let mut v: Vec<(Row, Key)> = vec![];
        let mut add = |r: Row, k: Key| v.push((r, k));
        let pct = |x: f32| format!("{:.0}%", x * 100.);
        match &self.page {
            Page::Root(path) => if let Some(r) = ctx.roots.iter().find(|r| &r.path == path) {
                add(choice("Scan mode", mode_name(r.rule.mode)), Key::RootMode);
                if r.rule.mode == ScanMode::RomPlatform {
                    add(open("Platform").detail(r.rule.platform.clone().unwrap_or_else(|| "Taken from subfolder names".into())), Key::RootPlatform);
                }
                add(open("Ignore patterns").detail(format!("{} on top of the noise list", r.rule.ignore.len())), Key::RootIgnore);
                add(Row::new("Remove folder", Value::Danger).icon(Icon::Trash), Key::RootRemove);
            },
            Page::Patterns(root) => {
                add(Row::new("Add pattern", Value::None).icon(Icon::Plus), Key::AddPattern);
                for (i, p) in patterns(ctx, root).iter().enumerate() { add(Row::new(p.as_str(), Value::None), Key::Pattern(i)) }
            }
            Page::Emulators => {
                let names: std::collections::BTreeSet<&String> = ctx.platforms.iter().flat_map(|p| p.players.iter().map(|p| &p.emulator)).chain(c.emulators.keys()).collect();
                for name in names {
                    let path = c.emulators.get(name).map_or("Not set".into(), |p| p.display().to_string());
                    add(open(name.as_str()).detail(path).icon(Icon::Cartridge), Key::Emulator(name.clone()))
                }
            }
            Page::Players => {
                let used: std::collections::BTreeSet<&String> = ctx.games.iter().map(|g| &g.platform).collect();
                let mut any = false;
                for p in ctx.platforms.iter().filter(|p| p.players.len() > 1 && used.contains(&p.id)) {
                    any = true;
                    let now = c.players.get(&p.id).and_then(|id| p.players.iter().find(|x| x.id == *id)).map_or("Automatic".into(), |x| x.name.clone());
                    add(Row::new(p.name.as_str(), Value::Choice(now)), Key::Player(p.id.clone()));
                }
                if !any { add(Row::new("No emulated games yet", Value::None), Key::Info) }
            }
            Page::Fan => {
                for (i, (t, d)) in self.curve.unwrap_or(DEFAULT_CURVE).iter().enumerate() {
                    add(slider(&format!("Point {} temperature", i + 1), *t as f32 / 100., format!("{t} °C")), Key::FanPoint(i, false));
                    add(slider(&format!("Point {} fan speed", i + 1), *d as f32 / 100., format!("{d}%")), Key::FanPoint(i, true));
                }
                add(Row::new("Apply fan curve", Value::None).icon(Icon::Check), Key::ApplyFan);
            }
            Page::Top => match self.cat {
                0 => {
                    add(choice("Theme", ctx.theme.name.as_str()).icon(Icon::Palette), Key::Theme);
                    add(choice("Theme mode", THEME_MODES.iter().find(|m| m.0 == c.theme_mode).map_or("", |m| m.1)), Key::Mode);
                    add(choice("Accent", accent_name(ctx)), Key::Accent);
                    add(open("Import theme ZIP").icon(Icon::Download), Key::ImportTheme);
                    add(open("Wallpapers").detail(c.wallpaper.as_ref().map_or("From the theme".into(), |p| p.display().to_string())), Key::Wallpaper);
                    if c.wallpaper.is_some() { add(Row::new("Use theme wallpaper", Value::None), Key::ClearWallpaper) }
                    let d = c.density();
                    add(slider("Rows", (d.rows - 1) as f32 / 4., d.rows.to_string()).detail("Grid"), Key::Rows);
                    add(slider("Columns", (d.cols - 3) as f32 / 13., d.cols.to_string()).detail("Grid"), Key::Cols);
                    add(toggle("Page mode", c.page_mode).detail("Grid"), Key::PageMode);
                    add(choice("One-row style", match c.row_style { RowStyle::Standard => "Standard", RowStyle::Carousel => "Carousel", RowStyle::CoverFlow => "Cover Flow" })
                        .detail("Grid"), Key::Style);
                    add(toggle("Labels", c.show_labels).detail("Grid"), Key::Labels);
                    add(slider("Split", c.hero_split / 0.65, pct(c.hero_split)).detail("Hero Settings"), Key::Split);
                    add(choice("Surface Material", if c.material == Material::Glass { "Glass" } else { "Solid" }).icon(Icon::Layers), Key::Material);
                    if c.material == Material::Glass {
                        add(slider("Blur", c.glass_blur / 10., format!("{:.0}", c.glass_blur)), Key::Blur);
                        add(slider("Refraction", c.glass_refraction, pct(c.glass_refraction)), Key::Refraction);
                        add(slider("Tint", c.glass_tint, pct(c.glass_tint)), Key::Tint);
                        add(toggle("Rim highlight", c.glass_highlight), Key::Highlight);
                        add(slider("Rim strength", c.glass_rim_strength, pct(c.glass_rim_strength)).enabled(c.glass_highlight), Key::Rim);
                        add(toggle("Glass on tiles", c.glass_on_tiles), Key::GlassTiles);
                    }
                    add(slider("Sound effects", c.sfx_volume, pct(c.sfx_volume)).detail("Sound Settings").icon(Icon::Volume), Key::SfxVol);
                    add(slider("Music", c.music_volume, pct(c.music_volume)).detail("Sound Settings").icon(Icon::Volume), Key::MusicVol);
                    add(toggle("Always Show Corner Hints", c.always_show_hints), Key::CornerHints);
                    add(toggle("Backdrop follows focus", c.backdrop_follows_focus), Key::Backdrop);
                }
                1 => {
                    for (i, (name, on)) in [("Steam", c.scan_steam), ("Xbox", c.scan_xbox), ("Epic Games", c.scan_epic), ("GOG", c.scan_gog)].into_iter().take(if ctx.windows { 4 } else { 1 }).enumerate() {
                        add(toggle(name, on).detail("Stores").icon(Icon::Gamepad), Key::Store(i));
                    }
                    for r in &ctx.roots {
                        add(open(r.path.display().to_string()).detail(format!("Watched Folders  ·  {}", mode_name(r.rule.mode))).icon(Icon::Folder), Key::Root(r.path.clone()));
                    }
                    add(Row::new("Add watched folder", Value::None).detail("Watched Folders").icon(Icon::Plus), Key::AddRoot);
                    add(open("Get missing emulators").detail("Finds and installs what your games need").icon(Icon::Cartridge), Key::Missing);
                    add(open("Sort Downloads").detail("Moves emulators, PC ports and ROMs to where Chrysalis finds them").icon(Icon::Download), Key::Downloads);
                    add(open("Noise list").detail("Files that are never games"), Key::Noise);
                    add(open("Emulators and paths").icon(Icon::Cartridge), Key::Emulators);
                    add(open("Platforms' preferred player"), Key::Players);
                    add(Row::new("Rescan", Value::None).icon(Icon::Refresh), Key::Rescan);
                    add(Row::new("Scrape missing", Value::None).detail("Fetch artwork and details that are missing").icon(Icon::Download), Key::ScrapeMissing);
                    add(Row::new("Force all", Value::Danger).detail("Fetch everything again"), Key::ScrapeAll);
                    add(toggle("Automatic folders", c.auto_folders).detail("Adds a folder to Home for each system you have games for").icon(Icon::Folder), Key::AutoFolders);
                    add(toggle("Original games instead of Virtual Console", c.original_roms).detail("Runs the ROM in a normal emulator. Cemu saves don't carry over").icon(Icon::Cartridge), Key::Originals);
                    add(toggle("Show Hidden Games", c.show_hidden), Key::ShowHidden);
                }
                2 => for (name, label) in SECRETS {
                    let state = if ctx.secrets.contains(&name) { "Set" } else { "Not set" };
                    add(Row::new(label, Value::Text(state.into())).detail(if name == "retroachievements_key" { "From your settings on retroachievements.org, not your password" } else { "Saved keys are never shown again" }).icon(Icon::Lock), Key::Secret(name, label));
                },
                HARDWARE => {
                    let (hw, caps) = (&ctx.hw, &ctx.hw.caps);
                    if hw.model == Model::Unknown {
                        add(Row::new("Unknown handheld", Value::None).detail("Not recognised, so hardware controls are off").icon(Icon::Warning), Key::Info);
                    } else {
                        add(Row::new("Device", Value::Text(hw.model_name.clone())).icon(Icon::Handheld), Key::Info);
                        if caps.profiles {
                            add(choice("Profile", hw.profile.map_or("Unknown".into(), |p| format!("{p:?}"))).icon(Icon::Bolt), Key::Profile);
                        }
                        if let Some((lo, hi)) = caps.watts {
                            let w = self.watts(ctx);
                            for (i, (name, val)) in [("Sustained power", w.sustained), ("Slow boost power", w.slow), ("Fast boost power", w.fast)].into_iter().enumerate() {
                                add(slider(name, val.saturating_sub(lo) as f32 / hi.saturating_sub(lo).max(1) as f32, format!("{val} W")), Key::Watt(i));
                            }
                            add(Row::new("Apply power limits", Value::None).icon(Icon::Check), Key::ApplyWatts);
                        }
                        if caps.cpu_boost { add(toggle("CPU boost", hw.cpu_boost.unwrap_or(false)).icon(Icon::Chip), Key::CpuBoost) }
                        if caps.fan_curve {
                            let now = [hw.fan_rpm.map(|r| format!("{r} rpm")), hw.cpu_temp_c.map(|t| format!("{t} °C"))];
                            add(open("Fan curve").detail(now.into_iter().flatten().collect::<Vec<_>>().join("  ·  ")).icon(Icon::Fan), Key::FanPage);
                        }
                        if caps.led {
                            let led = self.led(ctx);
                            add(choice("LED mode", match led.mode { LedMode::Off => "Off", LedMode::Static => "Static", LedMode::Breathing => "Breathing",
                                LedMode::ColorCycle => "Colour cycle", LedMode::Rainbow => "Rainbow" }).icon(Icon::Sun), Key::LedMode);
                            add(choice("LED colour", LED_COLORS.iter().find(|x| x.1 == led.rgb).map_or("Accent", |x| x.0)).enabled(!c.led_theme_sync), Key::LedColor);
                            add(slider("LED brightness", led.brightness as f32 / 3., led.brightness.to_string()), Key::LedBright);
                            add(toggle("Theme Sync", c.led_theme_sync).detail("LEDs follow the theme accent"), Key::LedSync);
                        }
                        if let Some(first) = caps.vram_options.first() {
                            add(choice("VRAM", vram_name(self.vram.or(hw.vram).unwrap_or(*first)))
                                .detail(hw.vram_now_mb.map_or(String::new(), |m| format!("Windows reports {m} MB now"))).icon(Icon::Memory), Key::Vram);
                            add(Row::new("Apply VRAM size", Value::None).detail("Needs a restart"), Key::ApplyVram);
                        }
                        if caps.pad_mode {
                            add(Row::new("Switch controls to gamepad mode", Value::Chevron).icon(Icon::Gamepad), Key::Pad(PadMode::Gamepad));
                            add(Row::new("Switch controls to desktop mode", Value::Chevron).detail("Sticks and buttons act as mouse and keyboard").icon(Icon::Desktop), Key::Pad(PadMode::Desktop));
                        }
                    }
                    if !ctx.status.refresh_options.is_empty() {
                        add(choice("Refresh rate", ctx.status.refresh_hz.map_or("Unknown".into(), |h| format!("{h} Hz"))).icon(Icon::Monitor), Key::Refresh);
                    }
                    if let Some(on) = hw.vrr { add(Row::new("VRR", Value::Text(if on { "On" } else { "Off" }.into())).detail("Variable refresh rate status"), Key::Info) }
                    if caps.armoury_crate { add(Row::new("Open Armoury Crate", Value::None), Key::Armoury) }
                }
                4 => {
                    for (i, (name, detail)) in PARTS.into_iter().enumerate() {
                        let available = i != 6 || c.wallpaper.is_some() || ctx.theme.wallpaper.is_some();
                        add(toggle(name, self.parts.get(i) == Some(&true)).detail(detail).enabled(available), Key::Part(i));
                    }
                    add(Row::new("Rice Windows for Handheld", Value::None).detail("Choose parts above, then review the changes").icon(Icon::Desktop)
                        .enabled(self.parts.contains(&true)), Key::Rice);
                    add(Row::new("Restore Stock Windows", Value::None).detail(if ctx.riced { "Undo the changes made here" } else { "Nothing to restore" })
                        .icon(Icon::Refresh).enabled(ctx.riced), Key::Restore);
                }
                _ => {
                    add(toggle("Game Session Tracking", c.playtime_tracking).icon(Icon::Clock), Key::Tracking);
                    add(toggle(if ctx.windows { "Start with Windows" } else { "Start when I sign in" }, c.start_with_windows).icon(Icon::Power), Key::Startup);
                    if ctx.windows {
                    let hold = GameButton::ALL.iter().find(|b| b.0 == c.game_button).map_or("Off", |b| b.1);
                    add(choice("In-game menu", hold).detail("Media, controller settings and exit, while a game runs").icon(Icon::Gamepad), Key::GameButton);
                    }
                    add(toggle("24-hour clock", c.clock_24h), Key::Clock24);
                    let version = format!("This is version {}", env!("CARGO_PKG_VERSION"));
                    add(toggle("Automatic updates", c.auto_update).icon(Icon::Refresh).enabled(ctx.updater)
                        .detail(if ctx.updater { "Downloads in the background and installs when Chrysalis closes" } else { "Only for copies installed with ChrysalisSetup" }), Key::AutoUpdate);
                    match &ctx.update {
                        Some(v) => add(Row::new(format!("Install Chrysalis {v} now"), Value::Chevron).detail(version + ". Chrysalis closes and starts again").icon(Icon::Download), Key::InstallUpdate),
                        None => add(Row::new("Check for updates", Value::None).detail(version).icon(Icon::Download).enabled(ctx.updater), Key::CheckUpdate),
                    }
                    add(Row::new("About", Value::Text(concat!("Chrysalis ", env!("CARGO_PKG_VERSION")).into())).detail("An independent game frontend").icon(Icon::Info), Key::Info);
                }
            },
        }
        v
    }

    fn enter(&mut self, page: Page) {
        if self.page == Page::Top { self.top_sel = self.list.sel }
        self.page = page;
        self.list = List::default();
    }

    fn back(&mut self) {
        let to = match &self.page { Page::Patterns(Some(p)) => Page::Root(p.clone()), _ => Page::Top };
        let sel = if to == Page::Top { self.top_sel } else { 0 };
        self.page = to;
        self.list = List::default();
        self.list.sel = sel;
    }

    fn category(&mut self, cat: usize) {
        (self.cat, self.page, self.list, self.top_sel) = (cat, Page::Top, List::default(), 0);
    }

    /// `step` is 0 for A, otherwise -1 or +1.
    fn act(&mut self, key: Key, step: i32, ctx: &mut Ctx) -> Nav {
        let s = if step == 0 { 1 } else { step };
        let f = step as f32;
        match key {
            Key::Info => {}
            Key::Theme => if let Some(i) = cycle(&(0..ctx.themes.len()).collect::<Vec<_>>(), ctx.themes.iter().position(|t| *t == ctx.theme.name), s)
                && let Some(name) = ctx.themes.get(i).cloned() {
                ctx.config(|c| c.theme = name.clone());
                ctx.send(AppCmd::SelectTheme(name));
            },
            Key::Mode => {
                let all = THEME_MODES.map(|m| m.0);
                if let Some(m) = cycle(&all, Some(ctx.cfg.theme_mode), s) { ctx.config(|c| c.theme_mode = m) }
            }
            Key::Accent => step_accent(ctx, s),
            Key::ImportTheme => ctx.send(AppCmd::PickFile("theme_zip")),
            Key::Wallpaper => ctx.send(AppCmd::PickFile("wallpaper")),
            Key::ClearWallpaper => ctx.config(|c| c.wallpaper = None),
            Key::Rows => ctx.config(|c| { let z = c.zoom; if let Some(d) = c.densities.get_mut(z) { d.rows += step } }),
            Key::Cols => ctx.config(|c| { let z = c.zoom; if let Some(d) = c.densities.get_mut(z) { d.cols += step } }),
            Key::PageMode => ctx.config(|c| c.page_mode = !c.page_mode),
            Key::Style => if let Some(v) = cycle(&[RowStyle::Standard, RowStyle::Carousel, RowStyle::CoverFlow], Some(ctx.cfg.row_style), s) { ctx.config(|c| c.row_style = v) },
            Key::Labels => ctx.config(|c| c.show_labels = !c.show_labels),
            Key::Split => ctx.config(|c| c.hero_split += f * 0.05),
            Key::Material => ctx.config(|c| c.material = if c.material == Material::Glass { Material::Solid } else { Material::Glass }),
            Key::Blur => ctx.config(|c| c.glass_blur = (c.glass_blur + f).round()),
            Key::Refraction => ctx.config(|c| c.glass_refraction += f * 0.05),
            Key::Tint => ctx.config(|c| c.glass_tint += f * 0.05),
            Key::Highlight => ctx.config(|c| c.glass_highlight = !c.glass_highlight),
            Key::Rim => ctx.config(|c| c.glass_rim_strength += f * 0.05),
            Key::GlassTiles => ctx.config(|c| c.glass_on_tiles = !c.glass_on_tiles),
            Key::SfxVol => ctx.config(|c| c.sfx_volume += f * 0.05),
            Key::MusicVol => ctx.config(|c| c.music_volume += f * 0.05),
            Key::CornerHints => ctx.config(|c| c.always_show_hints = !c.always_show_hints),
            Key::Backdrop => ctx.config(|c| c.backdrop_follows_focus = !c.backdrop_follows_focus),
            Key::Store(i) => ctx.config(|c| if let Some(v) = [&mut c.scan_steam, &mut c.scan_xbox, &mut c.scan_epic, &mut c.scan_gog].into_iter().nth(i) { *v = !*v }),
            Key::Root(p) => self.enter(Page::Root(p)),
            Key::Missing => ctx.send(AppCmd::MissingEmulators),
            Key::Downloads => return Nav::Push(Box::new(downloads::Downloads::default())),
            Key::AddRoot => ctx.send(AppCmd::PickFolder("watched")),
            Key::Noise => self.enter(Page::Patterns(None)),
            Key::Emulators => self.enter(Page::Emulators),
            Key::Players => self.enter(Page::Players),
            Key::Rescan => ctx.send(AppCmd::Rescan),
            Key::ScrapeMissing | Key::ScrapeAll => {
                let games = ctx.games.iter().filter(|g| !g.missing).map(|g| g.id).collect();
                if matches!(key, Key::ScrapeMissing) { ctx.send(AppCmd::Scrape { games, force: false }) }
                else {
                    return Nav::Push(Box::new(Confirm::new("Fetch everything again?", vec!["Artwork and details are downloaded again for every game.".into(),
                        "Your own edits are kept.".into()], "Fetch", AppCmd::Scrape { games, force: true })));
                }
            }
            Key::AutoFolders => ctx.config(|c| c.auto_folders = !c.auto_folders),
            Key::Originals => ctx.config(|c| c.original_roms = !c.original_roms),
            Key::ShowHidden => ctx.config(|c| c.show_hidden = !c.show_hidden),
            Key::RootMode | Key::RootPlatform | Key::RootIgnore | Key::RootRemove => {
                let Page::Root(path) = self.page.clone() else { return Nav::Stay };
                let Some((id, mut rule)) = ctx.roots.iter().find(|r| r.path == path).map(|r| (r.id, r.rule.clone())) else { return Nav::Stay };
                match key {
                    Key::RootMode => if let Some(m) = cycle(&MODES, Some(rule.mode), s) { rule.mode = m; set_root(ctx, path, rule) },
                    Key::RootPlatform => self.kb = Some((Keyboard::new("Platform id (empty: use subfolder names)", rule.platform.unwrap_or_default(), false), Edit::Platform(path))),
                    Key::RootIgnore => self.enter(Page::Patterns(Some(path))),
                    _ => return Nav::Push(Box::new(Confirm::new("Remove this watched folder?", vec![path.display().to_string(),
                        "No files are deleted from your device.".into()], "Remove", AppCmd::RemoveWatchedRoot(id)))),
                }
            }
            Key::Pattern(i) => if let Page::Patterns(root) = &self.page && let Some(p) = patterns(ctx, root).get(i) {
                self.kb = Some((Keyboard::new("Edit pattern (empty removes it)", p.clone(), false), Edit::Pattern(root.clone(), Some(i))));
            },
            Key::AddPattern => if let Page::Patterns(root) = &self.page {
                self.kb = Some((Keyboard::new("New pattern, for example setup*.exe", "", false), Edit::Pattern(root.clone(), None)));
            },
            Key::Emulator(name) => { self.emulator = name; ctx.send(AppCmd::PickFile("emulator")) }
            Key::Player(id) => if let Some(p) = ctx.platforms.iter().find(|p| p.id == id) {
                // Automatic, then each player in turn.
                let n = p.players.len() + 1;
                let cur = ctx.cfg.players.get(&id).and_then(|c| p.players.iter().position(|x| x.id == *c)).map_or(0, |i| i + 1);
                let to = if s < 0 { (cur + n - 1) % n } else { (cur + 1) % n };
                let pick = to.checked_sub(1).map(|i| p.players[i].id.clone());
                ctx.config(|c| match pick { Some(v) => { c.players.insert(id, v); } None => { c.players.remove(&id); } });
            },
            Key::Secret(name, label) => self.kb = Some((Keyboard::new(label, "", true), Edit::Secret(name))),
            Key::Profile => if let Some(p) = cycle(&[Profile::Silent, Profile::Performance, Profile::Turbo, Profile::Custom], ctx.hw.profile, s) {
                ctx.hw.profile = Some(p);
                ctx.send(AppCmd::Hardware(Change::Profile(p)));
            },
            Key::Watt(i) => if step != 0 && let Some((lo, hi)) = ctx.hw.caps.watts {
                // Keep sustained <= slow <= fast.
                let w = self.watts(ctx);
                let mut v = [w.sustained, w.slow, w.fast];
                let Some(new) = v.get(i).map(|x| (*x as i32 + step).max(lo as i32).min(hi as i32) as u8) else { return Nav::Stay };
                for (j, x) in v.iter_mut().enumerate() { *x = if j < i { (*x).min(new) } else if j > i { (*x).max(new) } else { new } }
                self.watts = Some(Watts { sustained: v[0], slow: v[1], fast: v[2] });
            },
            Key::ApplyWatts => ctx.send(AppCmd::Hardware(Change::Watts(self.watts(ctx)))),
            Key::CpuBoost => {
                let on = !ctx.hw.cpu_boost.unwrap_or(false);
                ctx.hw.cpu_boost = Some(on);
                ctx.send(AppCmd::Hardware(Change::CpuBoost(on)));
            }
            Key::FanPage => self.enter(Page::Fan),
            Key::FanPoint(i, duty) => {
                let mut c = self.curve.unwrap_or(DEFAULT_CURVE);
                move_point(&mut c, i, duty, step * if duty { 5 } else { 1 });
                self.curve = Some(c);
            }
            Key::ApplyFan => ctx.send(AppCmd::Hardware(Change::FanCurve(self.curve.unwrap_or(DEFAULT_CURVE)))),
            Key::LedMode | Key::LedColor | Key::LedBright | Key::LedSync => {
                let mut led = self.led(ctx);
                match key {
                    Key::LedMode => if let Some(m) = cycle(&[LedMode::Off, LedMode::Static, LedMode::Breathing, LedMode::ColorCycle, LedMode::Rainbow], Some(led.mode), s) { led.mode = m },
                    Key::LedColor => if let Some(c) = cycle(&LED_COLORS.map(|c| c.1), Some(led.rgb), s) { led.rgb = c },
                    Key::LedBright => led.brightness = (led.brightness as i32 + step).clamp(0, 3) as u8,
                    _ => ctx.config(|c| c.led_theme_sync = !c.led_theme_sync),
                }
                if ctx.cfg.led_theme_sync { led.rgb = ctx.theme.accent_rgb() }
                self.led = Some(led);
                ctx.send(AppCmd::Hardware(Change::Led(led)));
            }
            Key::Vram => self.vram = cycle(&ctx.hw.caps.vram_options, self.vram.or(ctx.hw.vram), s),
            Key::ApplyVram => if let Some(v) = self.vram.or(ctx.hw.vram).or_else(|| ctx.hw.caps.vram_options.first().copied()) {
                return Nav::Push(Box::new(Confirm::new("Change video memory?", vec![format!("Memory reserved for graphics: {}", vram_name(v)),
                    "A larger size leaves less memory for Windows and games.".into(), "Takes effect after you restart the device.".into()],
                    "Change", AppCmd::Hardware(Change::Vram(v)))));
            },
            Key::Pad(m) => return Nav::Push(Box::new(Confirm::new("Switch controller mode?",
                vec!["This replaces button remaps made in Armoury Crate.".into(), "The back buttons are left alone.".into()], "Switch", AppCmd::Hardware(Change::PadMode(m))))),
            Key::Refresh => step_refresh(ctx, s),
            Key::Armoury => ctx.send(AppCmd::OpenArmouryCrate),
            Key::Part(i) => if let Some(p) = self.parts.get_mut(i) { *p = !*p },
            Key::Rice => {
                let options = self.rice_options(ctx);
                let mut lines = rice::preview(&options);
                // Confirm shows 12 lines; never cut the list silently.
                if lines.len() > 12 { let more = lines.len() - 11; lines.truncate(11); lines.push(format!("And {more} more changes to the parts you chose.")) }
                return Nav::Push(Box::new(Confirm::new("Rice Windows for Handheld?", lines, "Apply", AppCmd::RiceApply(options))));
            }
            Key::Restore => return Nav::Push(Box::new(Confirm::new("Restore Stock Windows?", vec!["Undoes the changes Chrysalis made to Windows.".into()],
                "Restore", AppCmd::RiceRestore))),
            Key::Tracking => ctx.config(|c| c.playtime_tracking = !c.playtime_tracking),
            Key::Startup => ctx.config(|c| c.start_with_windows = !c.start_with_windows),
            Key::GameButton => {
                let (n, at) = (GameButton::ALL.len(), GameButton::ALL.iter().position(|b| b.0 == ctx.cfg.game_button).unwrap_or(0));
                ctx.config(|c| c.game_button = GameButton::ALL[(at + if s < 0 { n - 1 } else { 1 }) % n].0);
            }
            Key::AutoUpdate => ctx.config(|c| c.auto_update = !c.auto_update),
            Key::CheckUpdate => ctx.send(AppCmd::CheckUpdate),
            Key::InstallUpdate => ctx.send(AppCmd::InstallUpdate),
            Key::Clock24 => ctx.config(|c| c.clock_24h = !c.clock_24h),
        }
        Nav::Stay
    }

    fn typed(&mut self, edit: Edit, text: String, ctx: &mut Ctx) {
        let text = text.trim().to_owned();
        match edit {
            Edit::Pattern(root, at) => edit_patterns(ctx, &root, |v| match at {
                Some(i) if i < v.len() => if text.is_empty() { v.remove(i); } else if let Some(p) = v.get_mut(i) { *p = text },
                _ => if !text.is_empty() { v.push(text) },
            }),
            Edit::Platform(path) => if let Some(mut rule) = ctx.roots.iter().find(|r| r.path == path).map(|r| r.rule.clone()) {
                rule.platform = (!text.is_empty()).then_some(text);
                set_root(ctx, path, rule);
            },
            Edit::Secret(name) => if !text.is_empty() { ctx.send(AppCmd::SetSecret { name, value: text }) },
        }
    }

    /// Consume a picker result this screen asked for.
    pub fn update(&mut self, ctx: &mut Ctx) {
        match ctx.picked.take_if(|p| matches!(p.0, "theme_zip" | "wallpaper" | "watched" | "emulator")) {
            Some(("theme_zip", p)) => ctx.send(AppCmd::ImportTheme(p)),
            Some(("wallpaper", p)) => ctx.config(|c| c.wallpaper = Some(p)),
            Some(("watched", p)) => {
                if !ctx.roots.iter().any(|r| r.path == p) { set_root(ctx, p.clone(), new_rule(ScanMode::OneGamePerSubfolder)) }
                self.category(1);
                self.enter(Page::Root(p));
            }
            Some(("emulator", p)) => {
                let name = if self.emulator.is_empty() { p.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned()) } else { std::mem::take(&mut self.emulator) };
                if !name.is_empty() { ctx.config(|c| { c.emulators.insert(name, p); }) }
            }
            _ => {}
        }
    }

    fn removable(&self) -> bool { matches!(self.page, Page::Patterns(_) | Page::Emulators) }
}

const LIST: Rect = Rect::new(480., 136., 1390., 848.);

impl Screen for Settings {
    fn update(&mut self, ctx: &mut Ctx) { Settings::update(self, ctx) }
    fn wants_hardware(&self) -> bool { self.on_hardware_page() }
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        if let Some((kb, _)) = &mut self.kb {
            match kb.handle(&a, ctx) {
                KeyEvent::None => {}
                KeyEvent::Cancel => self.kb = None,
                KeyEvent::Done(text) => if let Some((_, edit)) = self.kb.take() { self.typed(edit, text, ctx) },
            }
            return Nav::Stay;
        }
        self.update(ctx);
        if let Page::Root(p) = &self.page && !ctx.roots.iter().any(|r| &r.path == p) { self.back() }
        match a {
            Action::B => {
                ctx.sfx(Sfx::Back);
                if self.page == Page::Top { return Nav::Pop }
                self.back();
            }
            Action::Lb | Action::Rb => {
                let cats = cats(ctx);
                let at = cats.iter().position(|c| *c == self.cat).unwrap_or(0);
                self.category(cats[(at + if a == Action::Lb { cats.len() - 1 } else { 1 }) % cats.len()]);
                ctx.sfx(Sfx::Navigate);
            }
            Action::Click(x, y) if x < 440. && y >= 141. => {
                let i = ((y - 141.) / 92.) as usize;
                if let Some(cat) = cats(ctx).get(i) { self.category(*cat) }
            }
            Action::X if self.removable() => {
                let key = self.rows(ctx).into_iter().nth(self.list.sel).map(|r| r.1);
                match (key, &self.page) {
                    (Some(Key::Pattern(i)), Page::Patterns(root)) => edit_patterns(ctx, &root.clone(), |v| if i < v.len() { v.remove(i); }),
                    (Some(Key::Emulator(n)), _) => ctx.config(|c| { c.emulators.remove(&n); }),
                    _ => {}
                }
            }
            _ => {
                let (rows, keys): (Vec<_>, Vec<_>) = self.rows(ctx).into_iter().unzip();
                let (i, step) = match self.list.handle(&a, &rows, ctx) {
                    ListEvent::None => return Nav::Stay,
                    ListEvent::Activate(i) => (i, 0),
                    ListEvent::Adjust(i, s) => (i, s),
                };
                // A on a slider has nothing to do; Left and Right move it.
                if step == 0 && matches!(rows.get(i).map(|r| &r.value), Some(Value::Slider(..))) { return Nav::Stay }
                if let Some(k) = keys.into_iter().nth(i) { return self.act(k, step, ctx) }
            }
        }
        Nav::Stay
    }

    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        let t = &ctx.theme;
        dl.text(Rect::new(60., 34., 380., 60.), "Settings", TITLE, Weight::SemiBold, t.accent.1, Align::Left);
        panel(dl, ctx, Rect::new(40., 120., 400., 860.), RADIUS);
        for (i, cat) in cats(ctx).into_iter().enumerate() {
            let (name, icon) = CATS[cat];
            let c = Rect::new(50., 141. + i as f32 * 92., 380., 82.);
            if cat == self.cat { dl.push(Cmd::Rect { r: c, radius: 20., fill: t.text.alpha(0.08).into(), border: 4., border_fill: t.selection, shadow: None }) }
            dl.icon(Rect::new(c.x + 24., c.y + 21., 40., 40.), icon, t.accent.1);
            dl.text(Rect::new(c.x + 80., c.y, 290., c.h), name, 24., Weight::SemiBold, t.text, Align::Left);
        }
        panel(dl, ctx, Rect::new(470., 120., 1410., 870.), RADIUS);
        let rows: Vec<Row> = self.rows(ctx).into_iter().map(|r| r.0).collect();
        let mut list = LIST;
        if self.page == Page::Fan {
            let g = Rect::new(560., 160., 1230., 260.);
            dl.rect(g, 18., t.text.alpha(0.06));
            for (i, (temp, duty)) in self.curve.unwrap_or(DEFAULT_CURVE).iter().enumerate() {
                let w = g.w / 8.;
                let h = (g.h - 80.) * *duty as f32 / 100.;
                let x = g.x + i as f32 * w;
                dl.rect(Rect::new(x + w * 0.3, g.y + g.h - 40. - h.max(4.), w * 0.4, h.max(4.)), 6., t.accent);
                dl.text(Rect::new(x, g.y + g.h - 36., w, 30.), format!("{temp} °C"), 20., Weight::SemiBold, t.text2, Align::Center);
                dl.text(Rect::new(x, g.y + g.h - 72. - h, w, 30.), format!("{duty}%"), 20., Weight::SemiBold, t.text, Align::Center);
            }
            list = Rect::new(LIST.x, 440., LIST.w, LIST.y + LIST.h - 440.);
        }
        let mut moving = self.list.draw(dl, ctx, list, &rows);
        if let Some((kb, _)) = &mut self.kb { kb.draw(dl, ctx); moving = false }
        moving
    }

    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> {
        if let Some((kb, _)) = &self.kb { return kb.hints() }
        let mut h = vec![(Button::Lb, "Category".into()), (Button::Rb, "Category".into()), (Button::A, "Select".into())];
        if self.removable() { h.push((Button::X, "Remove".into())) }
        h.push((Button::B, "Back".into()));
        h
    }
    fn wants_text(&self) -> bool { self.kb.is_some() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{chrome::QuickSettings, pods::{LogPod, PicnicPod}, wizard::Wizard};

    fn rice_sent(c: &Ctx) -> usize { c.cmds.iter().filter(|c| matches!(c, AppCmd::RiceApply(_) | AppCmd::Optimize(_))).count() }

    /// Every text rect, cut to its clip, is on screen and readable.
    fn check(dl: &DrawList) {
        let mut clips = vec![SCREEN];
        for c in &dl.cmds {
            match c {
                Cmd::PushClip(r) => clips.push(*r),
                Cmd::PopClip => { clips.pop().expect("unbalanced clip"); }
                Cmd::Text { r, size, text, .. } => {
                    let clip = clips.last().copied().unwrap();
                    assert!(r.w > 0. && r.x >= 0. && r.x + r.w <= W + 0.5, "{text}: {r:?}");
                    if clips.len() == 1 || r.intersects(clip) {
                        let (top, bottom) = if clips.len() == 1 { (r.y, r.y + r.h) } else { (r.y.max(clip.y), (r.y + r.h).min(clip.y + clip.h)) };
                        assert!(top >= 0. && bottom <= H + 0.5, "{text}: {r:?}");
                    }
                    // 18 is kit::keycap's own lettering.
                    assert!(*size >= 20. || *size == 18., "{text}: {size}");
                }
                _ => {}
            }
        }
        assert_eq!(clips.len(), 1);
    }

    fn pages() -> [Page; 6] {
        [Page::Top, Page::Root("/games".into()), Page::Patterns(None), Page::Emulators, Page::Players, Page::Fan]
    }

    #[test]
    fn text_stays_on_screen() {
        let mut ctx = kit::sample::ctx();
        ctx.cfg.emulators.insert("RetroArch".into(), "/a/very/long/path".repeat(12).into());
        ctx.dt = 1.;
        for cat in 0..CATS.len() {
            for page in pages() {
                let mut s = Settings { cat, page, ..Default::default() };
                for sel in 0..s.rows(&ctx).len() {
                    s.list = List::default();
                    s.list.sel = sel;
                    let mut dl = DrawList::default();
                    s.draw(&mut dl, &ctx);
                    crate::ui::chrome::hints(&mut dl, &ctx, &s.hints(&ctx), 1.);
                    crate::ui::chrome::status_bar(&mut dl, &ctx, 1.);
                    check(&dl);
                }
            }
        }
    }

    #[test]
    fn linux_skips_windows_pages() {
        let mut ctx = kit::sample::ctx();
        ctx.windows = false;
        let mut s = Settings { cat: 2, ..Default::default() };
        s.handle(Action::Rb, &mut ctx);
        assert_eq!(s.cat, 5);
        assert!(s.rows(&ctx).iter().all(|r| !r.0.title.contains("Windows") && r.0.title != "In-game menu"));
        s.handle(Action::Click(200., 141. + 92. * 3.5), &mut ctx);
        assert_eq!(s.cat, 5, "the last one on the list");
        s.handle(Action::Rb, &mut ctx);
        assert_eq!(s.cat, 0);
    }

    fn row_of(s: &Settings, ctx: &Ctx, title: &str) -> usize { s.rows(ctx).iter().position(|r| r.0.title == title).unwrap() }

    #[test]
    fn ricing_needs_the_confirm_yes() {
        let mut ctx = kit::sample::ctx();
        let mut s = Settings { cat: 4, ..Default::default() };
        assert_eq!(s.parts, [false; 7]);
        s.list.sel = row_of(&s, &ctx, "Auto-hide taskbar");
        s.handle(Action::A, &mut ctx);
        assert!(s.parts[0]);
        assert!(ctx.cmds.iter().all(|c| matches!(c, AppCmd::Sfx(_))), "choosing parts must change nothing");
        s.list.sel = row_of(&s, &ctx, "Rice Windows for Handheld");
        for yes in [false, true] {
            let Nav::Push(mut confirm) = s.handle(Action::A, &mut ctx) else { panic!("no confirm") };
            assert_eq!(rice_sent(&ctx), 0);
            if yes { confirm.handle(Action::Move(Dir::Right, false), &mut ctx); }
            confirm.handle(Action::A, &mut ctx);
            assert_eq!(rice_sent(&ctx), yes as usize);
        }
    }

    #[test]
    fn fan_curve_stays_monotonic() {
        let mut c = DEFAULT_CURVE;
        move_point(&mut c, 2, true, 100);
        move_point(&mut c, 5, false, -100);
        assert!(c.windows(2).all(|w| w[0].0 <= w[1].0 && w[0].1 <= w[1].1), "{c:?}");
        assert_eq!((c[2].1, c[5].0), (100, 20));
    }

    #[test]
    fn keys_are_sent_and_picker_results_applied() {
        let mut ctx = kit::sample::ctx();
        let mut s = Settings { cat: 2, ..Default::default() };
        for a in [Action::A, Action::Char('k'), Action::Char('1'), Action::Start] { s.handle(a, &mut ctx); }
        assert!(ctx.cmds.iter().any(|c| matches!(c, AppCmd::SetSecret { name: "steamgriddb", value } if value == "k1")));
        ctx.picked = Some(("theme_zip", "/t.zip".into()));
        s.update(&mut ctx);
        assert!(ctx.cmds.iter().any(|c| matches!(c, AppCmd::ImportTheme(_))));
        ctx.picked = Some(("watched", "/new".into()));
        s.update(&mut ctx);
        assert!(ctx.picked.is_none() && ctx.roots.iter().any(|r| r.path == PathBuf::from("/new")));
    }

    #[test]
    fn random_input_never_panics_or_rices() {
        let actions = [Action::Move(Dir::Up, false), Action::Move(Dir::Down, false), Action::Move(Dir::Down, true), Action::Move(Dir::Left, false),
            Action::Move(Dir::Right, true), Action::A, Action::A, Action::A, Action::B, Action::X, Action::Y, Action::Lb, Action::Rb, Action::Lt, Action::Rt,
            Action::Start, Action::View, Action::Char('a'), Action::Char('\u{8}'), Action::Char('\r'), Action::Click(100., 300.), Action::Click(400., 700.), Action::Scroll(1.)];
        let roots: [fn() -> Box<dyn Screen>; 8] = [|| Box::new(Settings::default()), || Box::new(Wizard::default()), || Box::new(QuickSettings::default()),
            || Box::new(LogPod::default()), || Box::new(PicnicPod::default()),
            || Box::new(import::Import::default()), || Box::new(optimize::Optimize::default()), || Box::new(downloads::Downloads::default())];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut rng = move |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 33) as usize % n };
        for make in roots {
            let mut ctx = kit::sample::ctx();
            let mut stack = vec![make()];
            for step in 0..6000 {
                // Lists shrink, readings vanish and pickers answer under the user's feet.
                match rng(80) {
                    0 => { ctx.games.pop(); ctx.sessions.truncate(3); }
                    1 => ctx.roots.clear(),
                    2 => { ctx.shots.pop(); }
                    3 => { ctx.status = Default::default(); ctx.hw = Default::default(); }
                    4 => ctx = kit::sample::ctx(),
                    5 => ctx.picked = Some((["theme_zip", "wallpaper", "watched", "emulator", "wizard_folder", "wizard_roms", "import", "import_root", "dl_from", "dl_ports"][rng(10)], "/p/q".into())),
                    6 => ctx.cfg.noise.clear(),
                    7 => stack = vec![make()],
                    8 => ctx.optimize = Some(crate::sys::optimize::Found {
                        pins: (0..rng(4)).map(|i| crate::sys::optimize::Item { id: i.to_string(), label: "Pin".into(), keep: i > 0 }).collect(),
                        apps: (0..rng(4)).map(|i| crate::sys::optimize::Item { id: i.to_string(), label: "App".into(), keep: i > 1 }).collect(),
                        removed: (0..rng(2)).map(|_| crate::sys::optimize::Removed { label: "Gone".into(), family: "x".into() }).collect(),
                    }),
                    10 => ctx.downloads = Some(crate::library::downloads::Plan { unknown: rng(2), leftovers: vec!["/a.zip".into(); rng(2)],
                        programs: (0..rng(4)).map(|i| crate::library::downloads::Program { from: "/e".into(), name: "E".into(), kind: crate::library::downloads::Kind::Port, take: i > 0, note: None }).collect(), ..Default::default() }),
                    9 => ctx.import_plan = Some(crate::library::import::Plan { known: rng(2), items: (0..rng(4)).map(|i| crate::library::import::Item {
                        main: "/a.bin".into(), title: "A".into(), system: (i > 1).then(|| "psx".into()), choices: vec!["psx".into(); i], unpack: false, problem: (i == 3).then(|| "Broken".into()) }).collect() }),
                    _ => {}
                }
                let a = actions[rng(actions.len())].clone();
                let (before, depth) = (rice_sent(&ctx), stack.len());
                stack.last_mut().unwrap().update(&mut ctx);
                let nav = stack.last_mut().unwrap().handle(a.clone(), &mut ctx);
                // Only a dialog pushed on top may send it, and only for A.
                if rice_sent(&ctx) != before { assert!(depth > 1 && a == Action::A && matches!(nav, Nav::Pop), "step {step}") }
                match nav {
                    Nav::Stay => {}
                    Nav::Push(s) => stack.push(s),
                    Nav::Pop => { stack.pop(); }
                    Nav::Replace(s) => { stack.pop(); stack.push(s) }
                    Nav::Home => stack.clear(),
                }
                if stack.is_empty() { stack.push(make()) }
                ctx.t += 0.1;
                let mut dl = DrawList::default();
                let top = stack.last_mut().unwrap();
                top.draw(&mut dl, &ctx);
                let h = top.hints(&ctx);
                crate::ui::chrome::hints(&mut dl, &ctx, &h, 1.);
                crate::ui::chrome::status_bar(&mut dl, &ctx, 1.);
                crate::ui::chrome::toasts(&mut dl, &ctx, &[Toast { text: "Saved".into(), error: step % 2 == 0, until: ctx.t + 1. }]);
                ctx.cmds.clear();
            }
        }
    }
}
