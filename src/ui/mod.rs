//! Screens are state plus two functions: `handle` an action, `draw` a frame. No I/O, no OS calls:
//! side effects go out as `AppCmd` and come back through `Ctx` on a later frame.
use crate::{config::Config, gfx::draw::{DrawList, Rect}, library::ports::Project, model::*, sys, theme::Theme};
use std::path::PathBuf;

pub mod kit;
pub mod browser;
pub mod chrome;
pub mod downloads;
pub mod grid;
pub mod home;
pub mod import;
pub mod info;
pub mod keyboard;
pub mod menus;
pub mod optimize;
pub mod pods;
pub mod settings;
pub mod widgets;
pub mod wizard;

pub const W: f32 = 1920.;
pub const H: f32 = 1080.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir { Up, Down, Left, Right }

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// `repeat` is true while a direction is held.
    Move(Dir, bool),
    A, B, X, Y, Lb, Rb, Lt, Rt, Start, View,
    /// Typed text; Backspace is '\u{8}'.
    Char(char),
    Click(f32, f32), Scroll(f32),
}

/// What a screen wants after handling an action.
pub enum Nav { Stay, Push(Box<dyn Screen>), Pop, Replace(Box<dyn Screen>), Home }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sfx { Navigate, Select, Back, FolderOpen, FolderClose, Launch, Error, Notification, GridZoomIn, GridZoomOut, Pop, SliderIncrease, SliderDecrease }

#[derive(Clone, Debug)]
pub enum AppCmd {
    Launch(GameId),
    Sfx(Sfx),
    SaveConfig(Box<Config>),
    SetStatus(sys::status::Set),
    Hardware(sys::hardware::Change),
    OpenArmouryCrate,
    RiceApply(sys::rice::Options), RiceRestore,
    /// Look for apps and taskbar buttons to clean up; the answer arrives as `Ctx::optimize`.
    CheckUpdate, InstallUpdate,
    /// Look for emulators the library needs; the answer opens a menu.
    MissingEmulators, InstallEmulators(Vec<crate::library::emulators::Offer>),
    /// Look for native ports of a game by title; opens the project, or a menu when there are several.
    /// The answer arrives in `Ctx::achievements`.
    Achievements(GameId),
    /// Look whether the emulator can draw Mii faces, and explain the fix if not.
    MiiFaces(GameId), CopyMiiFaces(GameId, PathBuf), /// With the address that the 3DS shows.
    ConnectMiiFaces(GameId, String),
    FindRecomp(GameId), InstallRecomp(Box<Project>, GameId),
    GameMenu, ResumeGame, CloseGame { force: bool },
    OptimizeScan, Optimize(sys::optimize::Choice),
    Rescan,
    Scrape { games: Vec<GameId>, force: bool },
    SetSecret { name: &'static str, value: String },
    SetFavorite(Vec<GameId>, bool), SetHidden(Vec<GameId>, bool),
    EditGame { id: GameId, title: String, launch: LaunchSpec },
    AddFolder { name: String, color: String, rule: Option<SmartRule> }, DeleteFolder(i64),
    AddToFolder(i64, Vec<GameId>), RemoveFromFolder(i64, Vec<GameId>),
    SaveLayout(usize, Vec<Placed>),
    SetWatchedRoot(PathBuf, WatchRule), RemoveWatchedRoot(i64),
    /// Opens the folder picker; the result arrives as `Ctx::picked`.
    PickFolder(&'static str), PickFile(&'static str),
    OpenUri(String),
    /// Minimise (keep running) or close, leaving a usable desktop.
    ExitToDesktop { close: bool },
    SelectTheme(String),
    ImportTheme(PathBuf),
    /// Work out what a file or folder holds; the answer arrives as `Ctx::import_plan`.
    PlanImport(PathBuf),
    /// Look for emulators, ports and ROMs; the answer arrives as `Ctx::downloads`.
    PlanDownloads(crate::library::downloads::Picks),
    SortDownloads { plan: crate::library::downloads::Plan, clean: bool },
    Import { items: Vec<crate::library::import::Item>, root: PathBuf, keep: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Toast { pub text: String, pub error: bool, pub until: f64 }

/// Read-only snapshot for one frame, plus the command queue.
pub struct Ctx {
    pub cfg: Config,
    pub theme: Theme,
    pub themes: Vec<String>,
    pub games: Vec<Game>,
    /// Folder with its resolved contents (smart rules already evaluated).
    pub folders: Vec<(Folder, Vec<GameId>)>,
    /// Newest first.
    pub sessions: Vec<Session>,
    pub layouts: Vec<Vec<Placed>>,
    pub roots: Vec<WatchedRoot>,
    /// Built-in and user platform definitions.
    pub platforms: Vec<crate::library::platforms::Platform>,
    /// Screenshots per game, newest first. None = not matched to a game.
    pub shots: Vec<(Option<GameId>, Vec<PathBuf>)>,
    pub status: sys::status::Status,
    pub hw: sys::hardware::State,
    pub riced: bool,
    /// Names of API keys that are set.
    pub secrets: Vec<&'static str>,
    /// Per game, with the time they were asked for.
    pub achievements: std::collections::HashMap<GameId, (f64, crate::achievements::State)>,
    /// Background work in progress: label, and 0..1 when known.
    pub busy: Option<(String, Option<f32>)>,
    /// Last picker result, tagged with the id passed to PickFolder / PickFile. Take it when consumed.
    pub picked: Option<(&'static str, PathBuf)>,
    /// Windows-only pages and controls are shown.
    pub windows: bool,
    /// This copy can update itself.
    pub updater: bool,
    /// Version that is downloaded and ready.
    pub update: Option<String>,
    pub optimize: Option<sys::optimize::Found>,
    pub downloads: Option<crate::library::downloads::Plan>,
    pub import_plan: Option<crate::library::import::Plan>,
    /// Seconds since start, and since the last frame (clamped to 50 ms).
    pub t: f64,
    pub dt: f32,
    pub cmds: Vec<AppCmd>,
    /// Changes whenever games, folders, layouts or config change. Screens key caches on it.
    pub rev: u64,
    /// Request from a menu to the grid below it.
    pub grid_req: Option<GridReq>,
    /// The running game, if any.
    pub playing: Option<GameId>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum GridReq { Add(ItemRef), Edit, Select, Focus(GameId) }

impl Ctx {
    pub fn new(cfg: Config, theme: Theme) -> Self {
        Self { cfg, theme, themes: vec!["default".into()], games: vec![], folders: vec![], sessions: vec![], layouts: vec![], roots: vec![], platforms: vec![], shots: vec![],
            status: Default::default(), hw: Default::default(), riced: false, secrets: vec![], achievements: Default::default(), busy: None, picked: None, import_plan: None, downloads: None, windows: cfg!(windows), updater: false, update: None, optimize: None, t: 0., dt: 0., cmds: vec![],
            rev: 1, grid_req: None, playing: None }
    }
    pub fn send(&mut self, c: AppCmd) { self.cmds.push(c) }
    pub fn sfx(&mut self, s: Sfx) { self.cmds.push(AppCmd::Sfx(s)) }
    pub fn game(&self, id: GameId) -> Option<&Game> { self.games.iter().find(|g| g.id == id) }
    /// Edit a copy, store it, persist it.
    pub fn config(&mut self, f: impl FnOnce(&mut Config)) {
        let mut c = self.cfg.clone();
        f(&mut c);
        self.cfg = c.sanitize();
        self.rev += 1;
        self.cmds.push(AppCmd::SaveConfig(Box::new(self.cfg.clone())));
    }
}

pub trait Screen {
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav;
    /// Returns true while something is still animating, so the app knows when it may stop drawing.
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool;
    /// Runs once per frame before `draw`, for the top screen and anything visible under it.
    fn update(&mut self, _ctx: &mut Ctx) {}
    /// Art the full-screen backdrop should fade to. None = the wallpaper.
    fn backdrop(&self, _ctx: &Ctx) -> Option<PathBuf> { None }
    /// True while live hardware readings are on screen.
    fn wants_hardware(&self) -> bool { false }
    /// Bottom controller prompts, left to right.
    fn hints(&self, ctx: &Ctx) -> Vec<(Button, String)>;
    /// Overlays keep the screen below visible.
    fn overlay(&self) -> bool { false }
    /// True while typed characters should arrive as `Action::Char`.
    fn wants_text(&self) -> bool { false }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button { A, B, X, Y, Lb, Rb, Lt, Rt, Start, View, Dpad }

/// Frame-rate independent exponential approach. Returns true while still moving.
pub fn approach(v: &mut f32, target: f32, speed: f32, dt: f32) -> bool {
    let d = target - *v;
    if d.abs() < 0.0005 * target.abs().max(1.) { *v = target; return false; }
    *v += d * (1. - (-speed * dt).exp());
    true
}

pub fn fmt_play(s: i64) -> String {
    match s { 0..60 => "0m".into(), 60..3600 => format!("{}m", s / 60), _ => format!("{}h {}m", s / 3600, s % 3600 / 60) }
}

pub const SCREEN: Rect = Rect::new(0., 0., W, H);
