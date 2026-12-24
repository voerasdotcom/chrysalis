//! Window, event loop, worker lanes and `AppCmd` dispatch.
use crate::{audio::Audio, config::*, db::Db, gfx::{draw::*, renderer::Renderer}, library, model::*, scrape, sys, theme::{self, Theme}, ui::{self, *}};
use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::{AtomicBool, AtomicU16, Ordering::Relaxed}, mpsc::{Sender, channel}};
use std::time::{Duration, Instant};
use winit::{application::ApplicationHandler, event::*, event_loop::*, keyboard::{Key, NamedKey}, window::{Fullscreen, Window, WindowId}};

pub const SECRETS: [&str; 10] = ["retroachievements_user", "retroachievements_key", "steamgriddb", "screenscraper_user", "screenscraper_pass", "igdb_id", "igdb_secret", "screenscraper_devid", "screenscraper_devpassword", "screenscraper_softname"];

#[derive(Clone)]
pub struct Paths { pub dir: PathBuf }
impl Paths {
    /// CHRYSALIS_DIR overrides the location for development.
    pub fn new() -> Result<Self> {
        let dir = std::env::var_os("CHRYSALIS_DIR").map(PathBuf::from)
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Chrysalis")))
            .or_else(|| std::env::var_os("HOME").map(|d| PathBuf::from(d).join(".local/share/chrysalis"))).context("no user data folder")?;
        for d in ["themes", "platforms", "cache"] { std::fs::create_dir_all(dir.join(d))? }
        Ok(Self { dir })
    }
    pub fn db(&self) -> PathBuf { self.dir.join("library.db") }
    pub fn settings(&self) -> PathBuf { self.dir.join("settings.json") }
    pub fn themes(&self) -> PathBuf { self.dir.join("themes") }
}

pub struct Library { games: Vec<Game>, folders: Vec<(Folder, Vec<GameId>)>, sessions: Vec<Session>, layouts: Vec<Vec<Placed>>, roots: Vec<WatchedRoot> }

pub enum Ev {
    Library(Box<Library>),
    Status(sys::status::Status),
    Hardware(Box<sys::hardware::State>),
    Shots(Vec<(Option<GameId>, Vec<PathBuf>)>),
    Theme(Box<Theme>), Themes(Vec<String>), Platforms(Vec<library::platforms::Platform>),
    Emulators(std::collections::BTreeMap<String, PathBuf>),
    ImportPlan(library::import::Plan),
    Downloads(library::downloads::Plan),
    MissingEmulators(Vec<library::emulators::Offer>),
    Achievements(GameId, crate::achievements::State),
    Recomps(GameId, Vec<library::ports::Project>),
    /// A port was installed. With what is left to do, if anything.
    Ported(String, Option<String>),
    /// Moved by the sorter, so they replace older paths.
    EmulatorPaths(std::collections::BTreeMap<String, PathBuf>),
    Secrets(Vec<&'static str>),
    Riced(bool),
    Optimize(sys::optimize::Found),
    Busy(Option<(String, Option<f32>)>),
    Toast(String, bool),
    Session(GameId, sys::launch::Event),
    Minimize, Quit,
    /// The in-game menu button was held; carries the window that was in front.
    GameMenu(isize),
    /// Time to look for an update, if the user wants that.
    UpdateDue,
    UpdateReady(crate::update::Update),
}

#[derive(Clone)]
pub struct Out(EventLoopProxy<Ev>);
impl Out {
    // The loop is gone only while the process is exiting.
    fn send(&self, e: Ev) { let _ = self.0.send_event(e); }
    fn report(&self, what: &str, r: Result<()>) -> bool {
        if let Err(e) = &r { log::error!("{what}: {e:#}"); self.send(Ev::Toast(format!("{what}: {e}"), true)) }
        r.is_ok()
    }
    fn toast_errors(&self, errors: Vec<String>) {
        let more = errors.len().saturating_sub(3);
        for e in errors.into_iter().take(3) { log::error!("{e}"); self.send(Ev::Toast(e, true)) }
        if more > 0 { self.send(Ev::Toast(format!("{more} more problems. Details are in chrysalis.log"), true)) }
    }
}

fn look_for_bloat(out: &Out, dir: &Path) {
    let r = sys::optimize::scan(dir);
    out.send(Ev::Optimize(r.as_ref().cloned().unwrap_or_default()));
    out.report("Can't look at your apps", r.map(drop));
}

type Job = Box<dyn FnOnce(&mut Db, &Out) + Send>;
/// A thread that runs jobs in order with its own database connection.
struct Lane(Sender<Job>);
impl Lane {
    fn new(name: &str, db: Db, out: Out) -> Result<Self> {
        let (tx, rx) = channel::<Job>();
        let mut db = db;
        std::thread::Builder::new().name(name.into()).spawn(move || for j in rx { j(&mut db, &out) })?;
        Ok(Self(tx))
    }
    fn run(&self, j: impl FnOnce(&mut Db, &Out) + Send + 'static) { if self.0.send(Box::new(j)).is_err() { log::error!("worker thread stopped") } }
}

fn snapshot(db: &Db, zooms: usize) -> Result<Library> {
    let games = db.games()?;
    let now = crate::db::now();
    let folders = db.folders()?.into_iter().map(|f| {
        let ids = match &f.rule { Some(r) => library::smart::eval(r, &games, now), None => db.folder_games(f.id)? };
        Ok((f, ids))
    }).collect::<Result<_>>()?;
    Ok(Library { folders, sessions: db.sessions(None, 0)?, layouts: (0..zooms as i32).map(|z| db.layout(z)).collect::<Result<_>>()?, roots: db.watched_roots()?, games })
}

fn publish(db: &Db, out: &Out, zooms: usize) {
    match snapshot(db, zooms) { Ok(l) => out.send(Ev::Library(Box::new(l))), Err(e) => { out.report("Can't read the library", Err(e)); } }
}

/// Theme with the user's mode and accent applied.
pub fn resolve_theme(themes: &Path, cfg: &Config) -> Theme {
    let dark = match cfg.theme_mode { ThemeMode::Light => false, ThemeMode::Dark | ThemeMode::Oled => true, ThemeMode::System => sys::desktop::system_theme().is_none_or(|t| t.1) };
    let mut t = theme::load(themes, &cfg.theme, dark);
    if cfg.theme_mode == ThemeMode::Oled { t.background = Color::BLACK.into(); t.card = Fill(Color::rgb(0x0C0C0E), Color::BLACK); t.tile_border = Color::rgb(0x18181B) }
    if let Some((a, b)) = &cfg.accent && let (Some(a), Some(b)) = (Color::parse(a), Color::parse(b)) {
        t.accent = Fill(a, b);
        t.selection = t.accent;
        t.glow = a.lerp(b, 0.5).alpha(0.55);
    }
    t
}

enum StatusMsg { Set(sys::status::Set), Wake }

/// Polls while the interface is awake; blocks completely while it is not.
fn status_thread(rx: std::sync::mpsc::Receiver<StatusMsg>, awake: Arc<AtomicBool>, hardware: Arc<AtomicBool>, out: Out) {
    let (mut last, mut last_hw) = (None, None);
    loop {
        if awake.load(Relaxed) {
            let s = sys::status::read();
            if last.as_ref() != Some(&s) { out.send(Ev::Status(s.clone())); last = Some(s) }
            if hardware.load(Relaxed) || last_hw.is_none() {
                let h = sys::hardware::read();
                if last_hw.as_ref() != Some(&h) { out.send(Ev::Hardware(Box::new(h.clone()))); last_hw = Some(h) }
            }
        }
        let msg = if awake.load(Relaxed) {
            match rx.recv_timeout(Duration::from_secs(2)) { Ok(m) => Some(m), Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None, Err(_) => return }
        } else { match rx.recv() { Ok(m) => Some(m), Err(_) => return } };
        if let Some(StatusMsg::Set(s)) = msg { out.report("Can't change that setting", sys::status::set(s)); last = None }
    }
}

struct Backdrop { from: Option<Arc<PathBuf>>, to: Option<Arc<PathBuf>>, t: f32, want: Option<PathBuf>, since: f64 }
impl Backdrop {
    /// Wait for focus to settle, so racing through the grid does not decode every hero on the way.
    fn step(&mut self, want: Option<PathBuf>, now: f64, dt: f32) -> bool {
        if want != self.want { self.want = want; self.since = now }
        let shown = self.to.as_deref() == self.want.as_ref();
        if self.t >= 1. && !shown && now - self.since > 0.14 { self.from = self.to.take(); self.to = self.want.clone().map(Arc::new); self.t = 0. }
        if self.t < 1. { self.t = (self.t + dt / 0.45).min(1.); return true }
        !shown
    }
}

struct App {
    paths: Paths, out: Out, ctx: Ctx, applied: Config, stack: Vec<Box<dyn Screen>>,
    window: Option<Arc<Window>>, gfx: Option<Renderer>, audio: Audio,
    db: Lane, heavy: Lane, os: Lane, status: Sender<StatusMsg>,
    awake: Arc<AtomicBool>, want_hw: Arc<AtomicBool>, cancel: Arc<AtomicBool>,
    pads: sys::pad::Repeater, start: Instant, last: Instant, last_input: f64, minute: i64,
    toasts: Vec<Toast>, back: Backdrop, focused: bool, dirty: bool, busy: bool, touch: Option<(f64, f64)>, mouse: (f64, f64), autostart: bool, failures: u32, fatal: Option<anyhow::Error>,
    /// Installed on exit.
    update: Option<crate::update::Update>, relaunch: bool,
    /// Buttons that open the in-game menu.
    menu_button: Arc<AtomicU16>,
    /// While that menu is open: how many screens are below it, and the window to go back to (0 = unknown).
    game_menu: Option<(usize, isize)>,
}

impl App {
    fn now(&self) -> f64 { self.start.elapsed().as_secs_f64() }
    fn zooms(&self) -> usize { self.ctx.cfg.densities.len() }
    fn open_game_menu(&mut self, front: isize) {
        let Some(id) = self.ctx.playing else { return };
        self.close_game_menu();
        self.game_menu = Some((self.stack.len(), front));
        self.stack.push(Box::new(menus::in_game(&self.ctx, id)));
    }

    /// Leaves the screens below it alone. Returns the window that was in front before.
    fn close_game_menu(&mut self) -> isize {
        let Some((below, front)) = self.game_menu.take() else { return 0 };
        self.stack.truncate(below);
        front
    }

    fn resume_game(&mut self) {
        let front = self.close_game_menu();
        if self.ctx.playing.is_none() { return }
        if front != 0 { sys::desktop::take_focus(front) } else if let Some(w) = &self.window { w.set_minimized(true) }
    }

    /// Keeps showing what is there until the answer arrives.
    fn load_achievements(&mut self, id: GameId) {
        use crate::achievements::{State, load};
        let Some(g) = self.ctx.game(id).cloned() else { return };
        let t = self.ctx.t;
        self.ctx.achievements.entry(id).or_insert((t, State::Loading)).0 = t;
        let (out, dir) = (self.out.clone(), self.paths.dir.clone());
        std::thread::spawn(move || {
            let key = |n: &str| sys::secret::get(&dir, n).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
            let Some((user, key)) = key("retroachievements_user").zip(key("retroachievements_key")) else { return out.send(Ev::Achievements(id, State::NoKey)) };
            load(&g, &user, &key, &dir.join("cache").join("achievements"), &|s| out.send(Ev::Achievements(id, s)));
        });
    }

    /// On its own thread, since a port's setup can take very long.
    fn install_port(&mut self, p: library::ports::Project, id: GameId) {
        use library::downloads::{Picks, places};
        let home = std::env::home_dir().unwrap_or_default();
        let ports = match places(&Picks { from: Some(home.clone()), ..Default::default() }, None, &home, &self.ctx.roots) { Ok(x) => x.ports, Err(e) => return self.toast(format!("Can't install {}: {e}", p.title), true) };
        let rom = self.ctx.game(id).filter(|g| g.source == Source::Rom && p.platform.as_ref().is_some_and(|x| x.0 == g.platform)).map(|g| (library::ports::rom_of(g), g.platform.clone()));
        self.toast(format!("Installing {}", p.title), false);
        let (out, dir) = (self.out.clone(), ports.clone());
        self.heavy.run(move |db, out| { out.report("Can't add the ports folder", watch(db, &dir, ScanMode::OneGamePerSubfolder)); });
        std::thread::spawn(move || {
            let r = library::ports::install(&p, rom.as_ref().map(|(r, s)| (r.as_path(), s.as_str())), &ports, &|text| out.send(Ev::Busy(Some((text, None)))));
            out.send(Ev::Busy(None));
            match r { Ok(left) => out.send(Ev::Ported(p.title, left)), Err(e) => { out.report("Can't install the recomp", Err(e)); } }
        });
    }

    /// On its own thread: a slow download must not hold up scans.
    fn check_update(&self, asked: bool) {
        let (out, dir) = (self.out.clone(), self.paths.dir.clone());
        std::thread::spawn(move || match crate::update::check(&dir) {
            Ok(Some(u)) => out.send(Ev::UpdateReady(u)),
            Ok(None) => if asked { out.send(Ev::Toast("Chrysalis is up to date".into(), false)) },
            Err(e) => { log::warn!("update: {e:#}"); if asked { out.send(Ev::Toast(format!("No update: {e}"), true)) } }
        });
    }

    fn toast(&mut self, text: String, error: bool) {
        if error { self.audio.play(Sfx::Error) }
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(Toast { text, error, until: self.now() + if error { 7. } else { 3.5 } });
        self.dirty = true;
    }

    /// Database write, then a fresh snapshot.
    fn write(&self, what: &'static str, f: impl FnOnce(&mut Db) -> Result<()> + Send + 'static) {
        let z = self.zooms();
        self.db.run(move |db, out| { out.report(what, f(db)); publish(db, out, z) });
    }

    fn rescan(&mut self) { self.scan(false) }

    /// `tell`: name the games that cannot be converted.
    fn scan(&mut self, tell: bool) {
        let (mut cfg, dir, z, cancel) = (self.ctx.cfg.clone(), self.paths.dir.clone(), self.zooms(), self.cancel.clone());
        cancel.store(false, Relaxed);
        self.heavy.run(move |db, out| {
            out.send(Ev::Busy(Some(("Scanning".into(), None))));
            let mut found = library::platforms::find_emulators();
            found.retain(|k, _| !cfg.emulators.contains_key(k));
            cfg.emulators.extend(found.clone());
            if !found.is_empty() { out.send(Ev::Emulators(found)) }
            let (platforms, mut errors) = library::platforms::load(&dir.join("platforms"));
            out.send(Ev::Platforms(platforms.clone()));
            let r = (|| {
                let roots = db.watched_roots()?;
                let mut scan = library::scan_all(&cfg, &roots, &platforms, &mut |s| out.send(Ev::Busy(Some((s.into(), None)))));
                errors.append(&mut scan.errors);
                if cfg.original_roms {
                    let failed = library::originals::apply(&mut scan.found, &platforms, &cfg, &dir.join("originals"), &|s| out.send(Ev::Busy(Some((s, None)))));
                    // Said once. Later scans would only repeat it.
                    if tell && !failed.is_empty() { errors.push(format!("Still played in Cemu: {}", failed.join("  ·  "))) }
                }
                db.upsert_scan(&scan.found, &scan.scanned, &scan.under)?;
                if cfg.auto_folders { auto_folders(db, &platforms)? }
                Ok(())
            })();
            out.report("Scan failed", r);
            for e in errors { out.send(Ev::Toast(e, true)) }
            publish(db, out, z);
            shots(db, &cfg, out);
            // Artwork for new games straight away, when a source is set up.
            let todo = db.games().unwrap_or_default().into_iter().filter(|g| !g.missing && (g.art.grid.is_none() || g.art.hero.is_none())).collect();
            do_scrape(db, out, &cfg, &dir, todo, false, &cancel, z);
            out.send(Ev::Busy(None));
        });
    }

    fn launch(&mut self, id: GameId) {
        if self.ctx.playing == Some(id) { return self.resume_game() }
        if let Some(p) = self.ctx.playing.and_then(|p| self.ctx.game(p)) { let t = format!("Close {} first", p.title); return self.toast(t, true) }
        let Some(g) = self.ctx.game(id).cloned() else { return };
        let l = &g.launch;
        let no_core = matches!(&l.args[..], [flag, core, ..] if flag == "-L" && !Path::new(core).exists());
        if g.source == Source::Rom && (no_core || matches!(l.target, LaunchTarget::Shell(_))) {
            let used = [library::wiiu::runs_on(&g.platform, &g.launch).to_owned()].into();
            let file = match &l.target { LaunchTarget::Shell(s) => Some(s), _ => l.args.last() };
            let platforms: Vec<_> = self.ctx.platforms.iter().map(|p| library::originals::players(p, Path::new(file.map_or("", |f| f)))).collect();
            let offers = library::emulators::missing(&platforms, &used, &self.ctx.cfg, Path::is_file);
            if offers.iter().any(|o| o.get != library::emulators::Get::Nothing) { self.stack.push(Box::new(menus::emulators(offers))); return }
        }
        self.cancel.store(true, Relaxed);
        self.ctx.playing = Some(id);
        let hint = GameButton::ALL.iter().find(|b| b.0 == self.ctx.cfg.game_button).filter(|b| cfg!(windows) && b.0.mask() != 0).map(|b| format!(". {} to pause or close it", b.1));
        let no_faces = g.title.to_lowercase().contains("tomodachi") && library::mii::look(&g).is_some_and(|f| f != library::mii::Faces::Ready);
        let hint = if no_faces { Some(". For missing Mii faces, see its Options".into()) } else { hint };
        self.toast(format!("Starting {}{}", g.title, hint.unwrap_or_default()), false);
        let (out, path, track) = (self.out.clone(), self.paths.db(), self.ctx.cfg.playtime_tracking);
        let (button, awake) = (self.menu_button.clone(), self.awake.clone());
        let spawned = std::thread::Builder::new().name("session".into()).spawn(move || {
            use sys::launch::Event::*;
            let db = Db::open(&path).map_err(|e| log::error!("session db: {e:#}")).ok().filter(|_| track);
            let (mut session, mut ended) = (None, false);
            let done = Arc::new(AtomicBool::new(false));
            {
                let (done, out) = (done.clone(), out.clone());
                // Chrysalis sleeps behind a game, so this is the only thing that reads the controller then. Linux lets no program come to the front by itself.
                if cfg!(windows) { std::thread::spawn(move || sys::launch::watch_button(&button, || !awake.load(Relaxed), &done, || out.send(Ev::GameMenu(sys::desktop::foreground())))); }
            }
            let r = sys::launch::run(&g.launch, |e| {
                let w = match (&e, &db, session) {
                    (Started, Some(db), None) => db.start_session(id).map(|s| session = Some(s)),
                    (Tick { active_s }, Some(db), Some(s)) => db.checkpoint_session(s, *active_s),
                    (Ended { active_s }, Some(db), Some(s)) => db.end_session(s, *active_s),
                    _ => Ok(()),
                };
                if let Err(e) = w { log::error!("session: {e:#}") }
                ended |= matches!(e, Ended { .. } | Failed(_));
                if !matches!(e, Tick { .. }) { out.send(Ev::Session(id, e)) }
            });
            done.store(true, Relaxed);
            if !ended { out.send(Ev::Session(id, Failed(r.err().map_or("The game could not be started".into(), |e| e.to_string())))) }
        });
        if let Err(e) = spawned { self.ctx.playing = None; self.toast(format!("Can't start the game: {e}"), true) }
    }

    /// Sleep = no drawing, no polling, no audio device, minimal GPU memory.
    fn set_awake(&mut self, on: bool) {
        if self.awake.swap(on, Relaxed) == on { return }
        if on {
            if let Some(g) = &mut self.gfx { g.resume() }
            self.audio.resume();
            self.pads.reset();
            self.last = Instant::now();
            self.dirty = true;
            let _ = self.status.send(StatusMsg::Wake);
        } else {
            self.audio.suspend();
            if let Some(g) = &mut self.gfx { g.suspend() }
        }
    }

    fn save_config(&mut self, new: Config) {
        let old = std::mem::replace(&mut self.applied, new.clone());
        self.menu_button.store(new.game_button.mask(), Relaxed);
        let path = self.paths.settings();
        let c = new.clone();
        self.db.run(move |_, out| { out.report("Can't save settings", c.save(&path)); });
        if (&old.theme, old.theme_mode, &old.accent) != (&new.theme, new.theme_mode, &new.accent) { self.load_theme() }
        else if new.led_theme_sync && !old.led_theme_sync { self.sync_led() }
        if (old.sfx_volume, old.music_volume) != (new.sfx_volume, new.music_volume) { self.audio.configure(&self.ctx.theme, &new) }
        if old.start_with_windows != new.start_with_windows {
            let on = new.start_with_windows;
            self.os.run(move |_, out| { out.report("Can't change startup", sys::desktop::set_start_with_windows(on)); });
        }
        // ROM launch commands are resolved during a scan.
        if new.setup_done && ((&old.emulators, &old.players) != (&new.emulators, &new.players) || (old.auto_folders, old.original_roms) != (new.auto_folders, new.original_roms)) { self.scan(new.original_roms && !old.original_roms) }
        if old.picnic_dirs != new.picnic_dirs { self.heavy.run(move |db, out| shots(db, &new, out)) }
    }

    fn load_theme(&self) {
        let (dir, cfg) = (self.paths.themes(), self.ctx.cfg.clone());
        self.db.run(move |_, out| { out.send(Ev::Themes(theme::list(&dir))); out.send(Ev::Theme(Box::new(resolve_theme(&dir, &cfg)))) });
    }

    fn sync_led(&self) {
        if !self.ctx.cfg.led_theme_sync || !self.ctx.hw.caps.led { return }
        let led = sys::hardware::Led { mode: sys::hardware::LedMode::Static, rgb: self.ctx.theme.accent_rgb(), brightness: 3 };
        self.os.run(move |_, out| { out.report("Can't set the lighting", sys::hardware::apply(sys::hardware::Change::Led(led)).map(drop)); });
    }

    fn dispatch(&mut self) {
        for c in std::mem::take(&mut self.ctx.cmds) {
            self.dirty = true;
            match c {
                AppCmd::Launch(id) => self.launch(id),
                AppCmd::Sfx(s) => self.audio.play(s),
                AppCmd::SaveConfig(c) => self.save_config(*c),
                AppCmd::SetStatus(s) => { let _ = self.status.send(StatusMsg::Set(s)); }
                AppCmd::Hardware(c) => self.os.run(move |_, out| {
                    match sys::hardware::apply(c) {
                        Ok(sys::hardware::Applied::Now) => out.send(Ev::Toast("Applied".into(), false)),
                        Ok(sys::hardware::Applied::NeedsReboot) => out.send(Ev::Toast("Saved. Restart Windows to finish.".into(), false)),
                        Err(e) => { out.report("Not applied", Err(e)); }
                    }
                    out.send(Ev::Hardware(Box::new(sys::hardware::read())));
                }),
                AppCmd::OpenArmouryCrate => self.os.run(|_, out| { out.report("Can't open Armoury Crate", sys::hardware::open_armoury_crate()); }),
                AppCmd::RiceApply(o) => { let dir = self.paths.dir.clone(); self.os.run(move |_, out| {
                    if out.report("Desktop not changed", sys::rice::apply(&dir, &o)) { out.send(Ev::Toast("Desktop changes applied".into(), false)) }
                    out.send(Ev::Riced(sys::rice::is_applied(&dir)));
                }) }
                AppCmd::RiceRestore => { let dir = self.paths.dir.clone(); self.os.run(move |_, out| {
                    if out.report("Some settings were not restored", sys::rice::restore(&dir)) { out.send(Ev::Toast("Stock Windows settings restored".into(), false)) }
                    out.send(Ev::Riced(sys::rice::is_applied(&dir)));
                }) }
                AppCmd::OptimizeScan => { let dir = self.paths.dir.clone(); self.os.run(move |_, out| look_for_bloat(out, &dir)) }
                AppCmd::Optimize(c) => { let dir = self.paths.dir.clone(); self.os.run(move |_, out| {
                    let errors = sys::optimize::apply(&dir, &c, &|t, f| out.send(Ev::Busy(Some((t.into(), Some(f))))));
                    out.send(Ev::Busy(None));
                    if errors.is_empty() { out.send(Ev::Toast("Handheld optimized".into(), false)) } else { out.toast_errors(errors) }
                    out.send(Ev::Riced(sys::rice::is_applied(&dir)));
                    look_for_bloat(out, &dir);
                }) }
                AppCmd::MissingEmulators => {
                    let used = self.ctx.games.iter().filter(|g| g.source == Source::Rom && !g.missing).map(|g| library::wiiu::runs_on(&g.platform, &g.launch).to_owned()).collect();
                    let (platforms, cfg) = (self.ctx.platforms.clone(), self.ctx.cfg.clone());
                    self.os.run(move |_, out| out.send(Ev::MissingEmulators(library::emulators::missing(&platforms, &used, &cfg, Path::is_file))));
                }
                AppCmd::InstallEmulators(offers) => {
                    let retroarch = self.ctx.cfg.emulators.get("retroarch").cloned();
                    self.heavy.run(move |_, out| { out.report("Can't install emulators", install_emulators(out, &offers, retroarch.as_deref())); });
                    self.rescan();
                }
                AppCmd::MiiFaces(id) => {
                    use library::mii::{Faces, look};
                    match self.ctx.game(id).and_then(look) {
                        Some(Faces::Missing) => self.stack.push(menus::mii_faces(id, None)),
                        Some(Faces::In(from)) => self.stack.push(menus::mii_faces(id, Some(from))),
                        _ => self.toast("Azahar has the Mii faces already".into(), false),
                    }
                }
                AppCmd::CopyMiiFaces(id, from) => if let Some(g) = self.ctx.game(id).cloned() {
                    self.os.run(move |_, out| if out.report("Can't copy the Mii faces", library::mii::copy(&g, &from)) { out.send(Ev::Toast("Azahar has the Mii faces now".into(), false)) });
                },
                AppCmd::ConnectMiiFaces(id, at) => if let Some(g) = self.ctx.game(id).cloned() {
                    self.os.run(move |_, out| { out.report("Can't start the setup", library::mii::connect(&g, &at)); });
                },
                AppCmd::Achievements(id) => self.load_achievements(id),
                AppCmd::FindRecomp(id) => if let Some(g) = self.ctx.game(id).cloned() {
                    self.toast(format!("Looking for a recomp of {}", g.title), false);
                    let (out, dir) = (self.out.clone(), self.paths.dir.clone());
                    // Its own thread: a slow answer must not hold up anything else.
                    std::thread::spawn(move || match library::ports::find(&g.title, &g.platform, &dir) {
                        Ok(v) => out.send(Ev::Recomps(id, v)),
                        Err(e) => { out.report("Can't search", Err(e)); }
                    });
                }
                AppCmd::InstallRecomp(p, id) => self.install_port(*p, id),
                AppCmd::GameMenu => self.open_game_menu(0),
                AppCmd::ResumeGame => self.resume_game(),
                AppCmd::CloseGame { force } => {
                    sys::launch::close(force);
                    // Back to the game, where it may ask whether to save.
                    if force { self.close_game_menu(); } else { self.resume_game() }
                }
                AppCmd::CheckUpdate => { self.toast("Checking for updates".into(), false); self.check_update(true) }
                AppCmd::InstallUpdate => if self.ctx.playing.is_some() { self.toast("Close your game first".into(), true) } else { self.relaunch = true; self.out.send(Ev::Quit) },
                AppCmd::Rescan => self.rescan(),
                AppCmd::Scrape { games, force } => {
                    let (cfg, dir, cancel, z) = (self.ctx.cfg.clone(), self.paths.dir.clone(), self.cancel.clone(), self.zooms());
                    let games: Vec<Game> = if games.is_empty() { self.ctx.games.iter().filter(|g| !g.missing).cloned().collect() } else { games.iter().filter_map(|i| self.ctx.game(*i).cloned()).collect() };
                    cancel.store(false, Relaxed);
                    if !self.ctx.secrets.iter().any(|s| !s.starts_with("retroachievements")) { self.toast("Add an artwork API key in Settings, Integrations".into(), true); continue }
                    self.heavy.run(move |db, out| { do_scrape(db, out, &cfg, &dir, games, force, &cancel, z); out.send(Ev::Busy(None)) });
                }
                AppCmd::SetSecret { name, value } => { let dir = self.paths.dir.clone(); self.os.run(move |_, out| {
                    out.report("Can't store the key", sys::secret::set(&dir, name, &value));
                    out.send(Ev::Secrets(present(&dir)));
                }) }
                AppCmd::SetFavorite(ids, v) => self.write("Can't save", move |db| ids.iter().try_for_each(|i| db.set_favorite(*i, v))),
                AppCmd::SetHidden(ids, v) => self.write("Can't save", move |db| ids.iter().try_for_each(|i| db.set_hidden(*i, v))),
                AppCmd::EditGame { id, title, launch } => self.write("Can't save", move |db| db.edit_game(id, &title, &launch)),
                AppCmd::AddFolder { name, color, rule } => self.write("Can't save", move |db| db.add_folder(&name, &color, None, rule.as_ref()).map(drop)),
                AppCmd::DeleteFolder(id) => self.write("Can't delete", move |db| db.delete_folder(id)),
                AppCmd::AddToFolder(f, ids) => self.write("Can't save", move |db| db.add_to_folder(f, &ids)),
                AppCmd::RemoveFromFolder(f, ids) => self.write("Can't save", move |db| db.remove_from_folder(f, &ids)),
                AppCmd::SaveLayout(z, v) => self.write("Can't save the layout", move |db| db.save_layout(z as i32, &v)),
                AppCmd::SetWatchedRoot(p, r) => self.write("Can't save", move |db| db.set_watched_root(&p, &r)),
                AppCmd::RemoveWatchedRoot(id) => self.write("Can't save", move |db| db.remove_watched_root(id)),
                AppCmd::PickFolder(id) => self.stack.push(Box::new(browser::Browser::new(id, false))),
                AppCmd::PickFile(id) => self.stack.push(Box::new(browser::Browser::new(id, true))),
                AppCmd::OpenUri(u) => self.os.run(move |_, out| { out.report("Can't open that", sys::desktop::open_uri(&u)); }),
                AppCmd::ExitToDesktop { close } => self.os.run(move |_, out| {
                    out.report("Explorer did not start", sys::desktop::ensure_shell());
                    out.send(if close { Ev::Quit } else { Ev::Minimize });
                }),
                AppCmd::PlanImport(p) => { let dir = self.paths.dir.join("platforms"); self.heavy.run(move |db, out| {
                    out.send(Ev::Busy(Some(("Checking ROMs".into(), None))));
                    let known = known_files(db, true);
                    let r = library::import::plan(&p, &library::platforms::load(&dir).0, &known);
                    out.send(Ev::Busy(None));
                    out.send(Ev::ImportPlan(r.as_ref().cloned().unwrap_or_default()));
                    out.report("Can't read that", r.map(drop));
                }) }
                AppCmd::PlanDownloads(picks) => { let (dir, cfg) = (self.paths.dir.join("platforms"), self.ctx.cfg.clone()); self.heavy.run(move |db, out| {
                    out.send(Ev::Busy(Some(("Checking your downloads".into(), None))));
                    let r = (|| {
                        let home = std::env::home_dir().context("Your user folder was not found")?;
                        let roots = db.watched_roots()?;
                        let places = library::downloads::places(&picks, sys::desktop::downloads(), &home, &roots)?;
                        library::downloads::plan(places, &library::platforms::load(&dir).0, &known_files(db, false), &roots, &cfg.emulators)
                    })();
                    out.send(Ev::Busy(None));
                    out.send(Ev::Downloads(r.as_ref().cloned().unwrap_or_default()));
                    out.report("Can't sort this folder", r.map(drop));
                }) }
                AppCmd::SortDownloads { plan, clean } => {
                    let dir = self.paths.dir.join("platforms");
                    self.heavy.run(move |db, out| { out.report("Sorting stopped", sort_downloads(db, out, &plan, clean, &library::platforms::load(&dir).0)); });
                    self.rescan();
                }
                AppCmd::Import { items, root, keep } => {
                    let dir = self.paths.dir.join("platforms");
                    self.heavy.run(move |db, out| { out.report("Import failed", import_roms(db, out, &items, &root, keep, &library::platforms::load(&dir).0)); });
                    self.rescan();
                }
                AppCmd::SelectTheme(t) => self.ctx.config(|c| c.theme = t),
                AppCmd::ImportTheme(zip) => { let dir = self.paths.themes(); self.db.run(move |_, out| {
                    let r = theme::import_zip(&zip, &dir).map(|n| out.send(Ev::Toast(format!("Theme \"{n}\" added"), false)));
                    out.report("Can't import the theme", r);
                    out.send(Ev::Themes(theme::list(&dir)));
                }) }
            }
        }
    }

    fn act(&mut self, a: Action) {
        self.last_input = self.now();
        self.dirty = true;
        if let Some(s) = self.stack.last_mut() {
            match s.handle(a, &mut self.ctx) {
                Nav::Stay => {}
                Nav::Push(s) => self.stack.push(s),
                Nav::Pop => { if self.stack.len() > 1 { self.stack.pop(); } }
                Nav::Replace(s) => { self.stack.pop(); self.stack.push(s) }
                Nav::Home => { self.stack.clear(); self.stack.push(Box::new(home::Home::default())) }
            }
        }
        self.dispatch();
    }

    fn frame(&mut self) {
        let now = self.now();
        self.ctx.t = now;
        self.ctx.dt = self.last.elapsed().as_secs_f32().min(0.05);
        self.last = Instant::now();
        self.dirty = false;
        let base = self.stack.iter().rposition(|s| !s.overlay()).unwrap_or(0);
        for s in &mut self.stack[base..] { s.update(&mut self.ctx) }
        self.want_hw.store(self.stack.last().is_some_and(|s| s.wants_hardware()), Relaxed);
        let mut dl = DrawList::default();
        let want = self.stack[base].backdrop(&self.ctx).or_else(|| self.ctx.cfg.wallpaper.clone()).or_else(|| self.ctx.theme.wallpaper.clone());
        let mut busy = self.back.step(want, now, self.ctx.dt);
        dl.push(Cmd::Backdrop { from: self.back.from.clone(), to: self.back.to.clone(), t: self.back.t, gradient: self.ctx.theme.background, dim: 0.12 });
        let quiet = now - self.last_input;
        let shown = if self.ctx.cfg.always_show_hints { 1. } else { ((4. - quiet) * 3.).clamp(0., 1.) as f32 };
        busy |= shown > 0. && shown < 1.;
        for (i, s) in self.stack.iter_mut().enumerate().skip(base) {
            busy |= s.draw(&mut dl, &self.ctx);
            if i == base { chrome::status_bar(&mut dl, &self.ctx, 1.) }
        }
        if shown > 0. && let Some(s) = self.stack.last() { chrome::hints(&mut dl, &self.ctx, &s.hints(&self.ctx), shown) }
        self.toasts.retain(|t| t.until > now);
        chrome::toasts(&mut dl, &self.ctx, &self.toasts);
        self.dispatch();
        if let Some(g) = &mut self.gfx {
            match g.render(&dl) {
                Ok(f) => { busy |= f.images_pending; self.failures = 0 }
                Err(e) => { log::error!("render: {e:#}"); self.failures += 1 }
            }
        }
        if self.failures > 0 {
            // The device was lost for good (driver update or reset): build a new one, but do not spin on it.
            self.gfx = None;
            if self.failures < 5 && let Some(w) = &self.window {
                match Renderer::for_window(w.clone()) { Ok(g) => self.gfx = Some(g), Err(e) => log::error!("renderer: {e:#}") }
            }
            if self.gfx.is_none() { self.failures += 1; self.dirty = true }
            if self.failures >= 5 { self.fatal = Some(anyhow::anyhow!("The graphics stopped working and could not be restarted. Details are in chrysalis.log.")) }
        }
        self.busy = busy;
    }

    fn to_canvas(&self, x: f64, y: f64) -> (f32, f32) {
        let Some(s) = self.window.as_ref().map(|w| w.inner_size()) else { return (0., 0.) };
        let k = (s.width as f32 / W).min(s.height as f32 / H).max(0.01);
        ((x as f32 - (s.width as f32 - W * k) / 2.) / k, (y as f32 - (s.height as f32 - H * k) / 2.) / k)
    }
}

fn present(dir: &Path) -> Vec<&'static str> { SECRETS.into_iter().filter(|n| sys::secret::get(dir, n).is_some()).collect() }

/// Library entries as the files or folders they came from.
fn known_files(db: &Db, roms_only: bool) -> Vec<String> {
    db.games().unwrap_or_default().into_iter().filter(|g| !g.missing && (g.source == Source::Rom || !roms_only)).map(|g| g.source_key).collect()
}

fn watch(db: &Db, root: &Path, mode: ScanMode) -> Result<()> {
    match db.watched_roots()?.iter().find(|r| r.path == root) {
        Some(r) => { anyhow::ensure!(r.rule.mode == mode && r.rule.platform.is_none(), "{} is already watched for other games. Choose another folder", root.display()); Ok(()) }
        None => db.set_watched_root(root, &WatchRule { mode, platform: None, ignore: vec![], exe_override: Default::default() }),
    }
}

fn sort_downloads(db: &mut Db, out: &Out, plan: &library::downloads::Plan, clean: bool, platforms: &[library::platforms::Platform]) -> Result<()> {
    use library::downloads::{Kind, place, same_contents, spent_folders};
    let (mut errors, mut emulators, mut moved) = (vec![], std::collections::BTreeMap::new(), 0);
    if plan.programs.iter().any(|p| p.kind == Kind::Port) { watch(db, &plan.places.ports, ScanMode::OneGamePerSubfolder)?; }
    for (i, p) in plan.programs.iter().enumerate() {
        out.send(Ev::Busy(Some((format!("Moving {}", p.name), Some(i as f32 / plan.programs.len() as f32)))));
        match (place(p, &plan.places), &p.kind) {
            (Ok(Some(exe)), Kind::Emulator(key)) => { emulators.insert(key.clone(), exe); moved += 1 }
            (Ok(_), _) => moved += 1,
            (Err(e), _) => { log::error!("sort {}: {e:#}", p.from.display()); errors.push(format!("{}: {e}", p.name)) }
        }
    }
    if !emulators.is_empty() { out.send(Ev::EmulatorPaths(emulators)) }
    if moved > 0 { out.send(Ev::Toast(format!("Sorted {moved} {}", if moved == 1 { "program" } else { "programs" }), false)) }
    if !plan.roms.is_empty() { import_roms(db, out, &plan.roms, &plan.places.roms, false, platforms)?; }
    if clean {
        let mut gone = 0;
        // Archives unpacked just now are leftovers too.
        for a in plan.leftovers.iter().chain(plan.roms.iter().filter(|r| r.unpack).map(|r| &r.main)) {
            let name = a.file_name().unwrap_or_default().to_string_lossy();
            out.send(Ev::Busy(Some((format!("Comparing {name}"), None))));
            match same_contents(a, &plan.places.roms).and_then(|same| if same { sys::desktop::recycle(a).map(|()| true) } else { Ok(false) }) {
                Ok(true) => gone += 1,
                Ok(false) => log::info!("kept {}: its contents differ from the ROM folder", a.display()),
                Err(e) => { log::error!("leftover {}: {e:#}", a.display()); errors.push(format!("{name} was kept: {e}")) }
            }
        }
        out.send(Ev::Toast(format!("{gone} leftover {} moved to the {}", if gone == 1 { "archive" } else { "archives" }, sys::TRASH), false));
    }
    let mut gone = 0;
    for d in spent_folders(plan) {
        match sys::desktop::recycle(&d) {
            Ok(()) => gone += 1,
            Err(e) => { log::error!("emptied folder {}: {e:#}", d.display()); errors.push(format!("{} was kept: {e}", d.file_name().unwrap_or_default().to_string_lossy())) }
        }
    }
    if gone > 0 { out.send(Ev::Toast(format!("{gone} emptied {} moved to the {}", if gone == 1 { "folder" } else { "folders" }, sys::TRASH), false)) }
    out.toast_errors(errors);
    Ok(())
}

fn install_emulators(out: &Out, offers: &[library::emulators::Offer], retroarch: Option<&Path>) -> Result<()> {
    let dir = std::env::home_dir().context("Your user folder was not found")?.join("Emulators");
    let (mut found, mut done, mut errors) = (std::collections::BTreeMap::new(), vec![], vec![]);
    for (i, o) in offers.iter().enumerate() {
        let say = |text: String| out.send(Ev::Busy(Some((text, Some(i as f32 / offers.len() as f32)))));
        match library::emulators::install(o, &dir, retroarch, &say) {
            Ok(exe) => { done.push(o.name.as_str()); if let Some(e) = exe { found.insert(o.key.clone(), e); } }
            Err(e) => { log::error!("install {}: {e:#}", o.name); errors.push(format!("{}: {e}", o.name)) }
        }
    }
    if !found.is_empty() { out.send(Ev::EmulatorPaths(found)) }
    if !done.is_empty() { out.send(Ev::Toast(format!("Installed {}", done.join(", ")), false)) }
    out.toast_errors(errors);
    Ok(())
}

/// A folder for every system with ROMs, and one for ports.
fn auto_folders(db: &Db, platforms: &[library::platforms::Platform]) -> Result<()> {
    let games: Vec<Game> = db.games()?.into_iter().filter(|g| !g.missing).collect();
    if games.iter().any(|g| g.source == Source::Port) { db.add_auto_folder("Ports & Recomps", "dawn", &SmartRule::Source(Source::Port))? }
    for p in platforms.iter().filter(|p| games.iter().any(|g| g.source == Source::Rom && g.platform == p.id)) {
        db.add_auto_folder(&p.name, &p.color, &SmartRule::Platform(p.id.clone()))?;
    }
    Ok(())
}

fn import_roms(db: &mut Db, out: &Out, items: &[library::import::Item], root: &Path, keep: bool, platforms: &[library::platforms::Platform]) -> Result<()> {
    watch(db, root, ScanMode::RomPlatform)?;
    let (mut done, mut errors) = (0, vec![]);
    for (i, item) in items.iter().enumerate() {
        out.send(Ev::Busy(Some((format!("Importing {}", item.title), Some(i as f32 / items.len() as f32)))));
        let Some(p) = platforms.iter().find(|p| Some(&p.id) == item.system.as_ref()) else { continue };
        match library::import::import(item, root, p, keep) {
            Ok(()) => done += 1,
            Err(e) => { log::error!("import {}: {e:#}", item.main.display()); errors.push(format!("{}: {e}", item.title)) }
        }
    }
    if done > 0 { out.send(Ev::Toast(format!("Imported {done} {}", if done == 1 { "game" } else { "games" }), false)) }
    out.toast_errors(errors);
    Ok(())
}

fn shots(db: &Db, cfg: &Config, out: &Out) {
    let mut dirs = cfg.picnic_dirs.clone();
    if let Some(h) = std::env::var_os("USERPROFILE").map(PathBuf::from) { dirs.extend([h.join("Videos/Captures"), h.join("Pictures/Screenshots")]) }
    let userdata = library::steam::root().map(|d| d.join("userdata"));
    out.send(Ev::Shots(library::shots::collect(&dirs, userdata.as_deref(), &db.games().unwrap_or_default())));
}

fn do_scrape(db: &mut Db, out: &Out, cfg: &Config, dir: &Path, games: Vec<Game>, force: bool, cancel: &AtomicBool, zooms: usize) {
    if games.is_empty() || present(dir).is_empty() { return }
    let job = scrape::Job { games, force, cfg, key: &|k| sys::secret::get(dir, k), cache: &dir.join("cache") };
    let mut last = Instant::now();
    let errors = scrape::run(&job, db, &mut |s, p| {
        out.send(Ev::Busy(Some((s.into(), Some(p)))));
        if last.elapsed() > Duration::from_secs(3) { last = Instant::now(); publish(db, out, zooms) }
    }, cancel);
    for e in errors.into_iter().take(3) { out.send(Ev::Toast(e, true)) }
    publish(db, out, zooms);
}

impl ApplicationHandler<Ev> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() { return }
        let windowed = std::env::var_os("CHRYSALIS_WINDOWED").is_some();
        let attrs = Window::default_attributes().with_title("Chrysalis").with_visible(false)
            .with_inner_size(winit::dpi::PhysicalSize::new(1920, 1080)).with_fullscreen((!windowed).then_some(Fullscreen::Borderless(None)));
        // Wayland finds the icon and the menu entry by this name.
        #[cfg(not(windows))]
        let attrs = winit::platform::wayland::WindowAttributesExtWayland::with_name(attrs, "chrysalis", "chrysalis");
        let r = el.create_window(attrs).map_err(anyhow::Error::from).and_then(|w| { let w = Arc::new(w); Ok((Renderer::for_window(w.clone())?, w)) });
        match r {
            Ok((g, w)) => {
                w.set_cursor_visible(windowed);
                self.gfx = Some(g);
                self.window = Some(w.clone());
                self.frame();
                w.set_visible(true);
                if !self.autostart { w.focus_window() }
                log::info!("first frame after {:?}", self.start.elapsed());
            }
            Err(e) => { self.fatal = Some(e.context("Could not start the graphics")); el.exit() }
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, e: Ev) {
        self.dirty = true;
        match e {
            Ev::Library(l) => { let c = &mut self.ctx; (c.games, c.folders, c.sessions, c.layouts, c.roots) = (l.games, l.folders, l.sessions, l.layouts, l.roots); c.rev += 1 }
            Ev::Status(s) => self.ctx.status = s,
            Ev::Hardware(h) => { let first = self.ctx.hw.model_name.is_empty(); self.ctx.hw = *h; if first { self.sync_led() } }
            Ev::Shots(s) => self.ctx.shots = s,
            Ev::Theme(t) => { self.ctx.theme = *t; self.ctx.rev += 1; self.audio.configure(&self.ctx.theme, &self.ctx.cfg); self.sync_led() }
            Ev::Themes(t) => self.ctx.themes = t,
            Ev::Platforms(p) => self.ctx.platforms = p,
            Ev::Downloads(p) => self.ctx.downloads = Some(p),
            Ev::MissingEmulators(v) => self.stack.push(Box::new(menus::emulators(v))),
            Ev::Recomps(id, v) => if v.is_empty() {
                let title = self.ctx.game(id).map_or("this game".into(), |g| g.title.clone());
                self.toast(format!("No recomp found for {title}"), false)
            } else { self.stack.push(Box::new(menus::recomps(v, id))) },
            Ev::Ported(title, left) => {
                self.toast(match left { None => format!("{title} is ready"), Some(what) => format!("{title} is installed, but {what}") }, false);
                self.rescan();
            }
            Ev::EmulatorPaths(m) => { self.ctx.config(|c| c.emulators.extend(m)); self.dispatch() }
            Ev::ImportPlan(p) => self.ctx.import_plan = Some(p),
            Ev::Emulators(m) => { for (k, v) in &m { self.applied.emulators.entry(k.clone()).or_insert_with(|| v.clone()); } self.ctx.config(|c| for (k, v) in m { c.emulators.entry(k).or_insert(v); }); self.dispatch() }
            Ev::Secrets(s) => { self.ctx.secrets = s; self.ctx.achievements.clear() }
            Ev::Achievements(id, s) => { self.ctx.achievements.insert(id, (self.ctx.t, s)); }
            Ev::Optimize(f) => self.ctx.optimize = Some(f),
            Ev::Riced(r) => self.ctx.riced = r,
            Ev::Busy(b) => self.ctx.busy = b,
            Ev::Toast(t, e) => self.toast(t, e),
            Ev::Session(_, sys::launch::Event::Started) => { self.toasts.clear(); if !self.focused { self.set_awake(false) } }
            Ev::Session(_, sys::launch::Event::Tick { .. }) => {}
            Ev::Session(id, e) => {
                self.ctx.playing = None;
                if self.ctx.achievements.contains_key(&id) { self.load_achievements(id) }
                self.close_game_menu();
                self.set_awake(true);
                if let Some(h) = self.window.as_deref().and_then(hwnd) { self.os.run(move |_, out| { out.report("Can't return to Chrysalis", sys::desktop::restore_focus(h)); }) }
                if let sys::launch::Event::Failed(m) = e { self.toast(m, true) }
                self.write("Can't save the session", |_| Ok(()));
                let cfg = self.ctx.cfg.clone();
                self.heavy.run(move |db, out| shots(db, &cfg, out));
            }
            Ev::Minimize => { if let Some(w) = &self.window { w.set_minimized(true) } self.set_awake(false) }
            Ev::Quit => el.exit(),
            Ev::GameMenu(front) => if self.ctx.playing.is_some() && let Some(h) = self.window.as_deref().and_then(hwnd) {
                self.open_game_menu(if front == h { 0 } else { front });
                self.set_awake(true);
                sys::desktop::take_focus(h);
            },
            Ev::UpdateDue => if self.ctx.cfg.auto_update && self.update.is_none() && self.ctx.playing.is_none() { self.check_update(false) },
            Ev::UpdateReady(u) => {
                self.toast(format!("Chrysalis {} is ready. It installs when you close Chrysalis", u.version), false);
                self.ctx.update = Some(u.version.clone());
                self.update = Some(u);
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, e: WindowEvent) {
        match e {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) => { if s.width > 0 && s.height > 0 { if let Some(g) = &mut self.gfx { g.resize(s.width, s.height) } self.dirty = true } }
            WindowEvent::RedrawRequested => if self.awake.load(Relaxed) { self.frame() },
            WindowEvent::Focused(f) => {
                self.focused = f;
                if f { self.set_awake(true); self.pads.reset() } else if self.ctx.playing.is_some() { self.set_awake(false) }
            }
            WindowEvent::Occluded(true) => self.set_awake(false),
            WindowEvent::Occluded(false) if self.focused || self.ctx.playing.is_none() => self.set_awake(true),
            WindowEvent::KeyboardInput { event: k, is_synthetic: false, .. } if k.state.is_pressed() => {
                let text = self.stack.last().is_some_and(|s| s.wants_text());
                let a = match &k.logical_key {
                    Key::Named(n) => match n {
                        NamedKey::ArrowUp => Some(Action::Move(Dir::Up, k.repeat)), NamedKey::ArrowDown => Some(Action::Move(Dir::Down, k.repeat)),
                        NamedKey::ArrowLeft => Some(Action::Move(Dir::Left, k.repeat)), NamedKey::ArrowRight => Some(Action::Move(Dir::Right, k.repeat)),
                        NamedKey::Backspace if text => Some(Action::Char('\u{8}')), NamedKey::Space if text => Some(Action::Char(' ')),
                        _ if k.repeat => None,
                        NamedKey::Enter if text => Some(Action::Start), NamedKey::Enter | NamedKey::Space => Some(Action::A),
                        NamedKey::Escape | NamedKey::Backspace => Some(Action::B), NamedKey::Tab => Some(Action::Start), NamedKey::F1 => Some(Action::View),
                        NamedKey::PageUp => Some(Action::Lb), NamedKey::PageDown => Some(Action::Rb), _ => None,
                    },
                    Key::Character(s) if text => { for c in s.chars() { self.act(Action::Char(c)) } None }
                    Key::Character(s) if !k.repeat => match s.to_lowercase().as_str() { "x" => Some(Action::X), "y" | "/" => Some(Action::Y), "-" => Some(Action::Lt), "=" | "+" => Some(Action::Rt), _ => None },
                    _ => None,
                };
                if let Some(a) = a { self.act(a) }
            }
            WindowEvent::CursorMoved { position: p, .. } => self.mouse = (p.x, p.y),
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => { let (x, y) = self.to_canvas(self.mouse.0, self.mouse.1); self.act(Action::Click(x, y)) }
            WindowEvent::MouseWheel { delta, .. } => self.act(Action::Scroll(match delta { MouseScrollDelta::LineDelta(_, y) => y, MouseScrollDelta::PixelDelta(p) => p.y as f32 / 60. })),
            WindowEvent::Touch(t) => match t.phase {
                TouchPhase::Started => self.touch = Some((t.location.x, t.location.y)),
                TouchPhase::Ended => if let Some((x, y)) = self.touch.take() {
                    let (dx, dy) = (t.location.x - x, t.location.y - y);
                    if dx.hypot(dy) < 30. { let (x, y) = self.to_canvas(x, y); self.act(Action::Click(x, y)) }
                    else { self.act(Action::Scroll((if dx.abs() > dy.abs() { dx } else { dy }).signum() as f32)) }
                },
                TouchPhase::Cancelled => self.touch = None,
                _ => {}
            },
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.fatal.is_some() { return el.exit() }
        if !self.awake.load(Relaxed) { return el.set_control_flow(ControlFlow::Wait) }
        if self.focused { for a in self.pads.step(sys::pad::poll(), self.now()) { self.act(a) } }
        let (now, minute) = (self.now(), crate::db::now() / 60);
        let hint_fade = !self.ctx.cfg.always_show_hints && (3.4..4.2).contains(&(now - self.last_input));
        if minute != self.minute || hint_fade || self.toasts.iter().any(|t| t.until <= now) { self.minute = minute; self.dirty = true }
        if self.dirty || self.busy {
            if let Some(w) = &self.window { w.request_redraw() }
        }
        // Without focus only events matter; with it, read the controller at 125 Hz.
        el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(if self.focused { 8 } else { 250 })));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // Let queued settings and layout writes finish.
        let (tx, rx) = channel();
        self.db.run(move |_, _| { let _ = tx.send(()); });
        let _ = rx.recv_timeout(Duration::from_secs(2));
        // Off means off, even for an update that is already here, unless the user just asked for it.
        if let Some(u) = self.update.take_if(|_| self.relaunch || self.ctx.cfg.auto_update) && let Err(e) = crate::update::install(&u, self.relaunch) { log::error!("update: {e:#}") }
    }
}

fn hwnd(w: &Window) -> Option<isize> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match w.window_handle().ok()?.as_raw() { RawWindowHandle::Win32(h) => Some(h.hwnd.get()), _ => None }
}

pub fn run() -> Result<()> {
    let start = Instant::now();
    let paths = Paths::new()?;
    init_log(&paths.dir);
    let lock = std::fs::File::create(paths.dir.join("instance.lock"))?;
    if lock.try_lock().is_err() { return sys::desktop::activate_existing() }
    let cfg = Config::load(&paths.settings());
    let el = EventLoop::<Ev>::with_user_event().build()?;
    let out = Out(el.create_proxy());
    let db = Db::open(&paths.db())?;
    db.close_orphan_sessions()?;
    let lane = |n: &str| Lane::new(n, Db::open(&paths.db())?, out.clone());
    let (awake, want_hw) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
    let (tx, rx) = channel();
    { let (a, h, o) = (awake.clone(), want_hw.clone(), out.clone()); std::thread::Builder::new().name("status".into()).spawn(move || status_thread(rx, a, h, o))?; }
    let mut ctx = Ctx::new(cfg.clone(), resolve_theme(&paths.themes(), &cfg));
    let l = snapshot(&db, cfg.densities.len())?;
    (ctx.games, ctx.folders, ctx.sessions, ctx.layouts, ctx.roots) = (l.games, l.folders, l.sessions, l.layouts, l.roots);
    let first: Box<dyn Screen> = if cfg.setup_done { Box::new(home::Home::default()) } else { Box::new(ui::wizard::Wizard::default()) };
    let mut app = App {
        out: out.clone(), ctx, applied: cfg.clone(), stack: vec![first], window: None, gfx: None, audio: Audio::new(),
        db: lane("db")?, heavy: lane("library")?, os: lane("system")?, status: tx, awake, want_hw, cancel: Arc::default(),
        pads: Default::default(), start, last: Instant::now(), last_input: 0., minute: 0, toasts: vec![],
        back: Backdrop { from: None, to: None, t: 1., want: None, since: 0. }, focused: false, dirty: true, busy: false, touch: None, mouse: (0., 0.),
        autostart: std::env::args().any(|a| a == "--autostart"), failures: 0, fatal: None, paths, update: None, relaunch: false,
        menu_button: Arc::new(AtomicU16::new(cfg.game_button.mask())), game_menu: None,
    };
    app.ctx.updater = crate::update::available();
    if app.ctx.updater {
        let out = out.clone();
        // After the first scan has settled, then a few times a day.
        std::thread::spawn(move || { std::thread::sleep(Duration::from_secs(20)); loop { out.send(Ev::UpdateDue); std::thread::sleep(Duration::from_secs(6 * 3600)) } });
    }
    app.load_theme();
    { let dir = app.paths.dir.clone(); app.os.run(move |_, out| { out.send(Ev::Secrets(present(&dir))); out.send(Ev::Riced(sys::rice::is_applied(&dir))) }) }
    if cfg.setup_done { app.rescan() } else {
        // The wizard lists the emulators it found.
        let dir = app.paths.dir.clone();
        app.heavy.run(move |_, out| { out.send(Ev::Platforms(library::platforms::load(&dir.join("platforms")).0)); out.send(Ev::Emulators(library::platforms::find_emulators())) });
    }
    el.run_app(&mut app)?;
    drop(lock);
    app.fatal.take().map_or(Ok(()), Err)
}

fn init_log(dir: &Path) {
    struct Log(std::sync::Mutex<std::fs::File>);
    impl log::Log for Log {
        fn enabled(&self, m: &log::Metadata) -> bool { m.level() <= if m.target().starts_with("chrysalis") { log::Level::Info } else { log::Level::Warn } }
        fn log(&self, r: &log::Record) {
            use std::io::Write;
            if self.enabled(r.metadata()) && let Ok(mut f) = self.0.lock() { let _ = writeln!(f, "{} {} {}", chrono::Local::now().format("%F %T"), r.level(), r.args()); }
        }
        fn flush(&self) {}
    }
    // One file per run; the previous run is kept.
    let p = dir.join("chrysalis.log");
    let _ = std::fs::rename(&p, dir.join("chrysalis.old.log"));
    if let Ok(f) = std::fs::File::create(p) && log::set_boxed_logger(Box::new(Log(std::sync::Mutex::new(f)))).is_ok() { log::set_max_level(log::LevelFilter::Info) }
    std::panic::set_hook(Box::new(|i| { log::error!("panic: {i}"); sys::desktop::alert(&format!("Chrysalis has stopped because of a bug.\n\n{i}")) }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_system_gets_a_folder_once() {
        let mut db = Db::memory().unwrap();
        let platforms = library::platforms::load(Path::new("/nonexistent")).0;
        let mut scan = |found: &[(Source, &str)]| {
            let found: Vec<Found> = found.iter().map(|(source, platform)| Found { source: *source, source_key: format!("/r/{platform}"), title: "T".into(), platform: (*platform).into(),
                install_dir: None, launch: LaunchSpec { target: LaunchTarget::Exe("x".into()), args: vec![], cwd: None, pre: None, post: None, track_dir: None, env: vec![] } }).collect();
            db.upsert_scan(&found, &[Source::Rom, Source::Port], &["/r".into()]).unwrap();
            auto_folders(&db, &platforms).unwrap();
            let folders = db.folders().unwrap();
            if let Some(f) = folders.iter().find(|f| f.name == "Nintendo 64") { db.delete_folder(f.id).unwrap() }
            folders.into_iter().map(|f| f.name).collect::<Vec<_>>()
        };
        let (n64, nds, port, pc) = ((Source::Rom, "n64"), (Source::Rom, "nds"), (Source::Port, "windows"), (Source::Local, "pc"));
        assert_eq!(scan(&[n64, pc]), ["Nintendo 64"]);
        assert!(scan(&[]).is_empty(), "the deleted folder stays away while its games are missing");
        assert_eq!(scan(&[n64, nds, port]).len(), 2, "and when they return");
        assert_eq!(scan(&[n64, nds, port]).len(), 2);
    }

    #[test]
    fn backdrop_waits_for_focus_then_lands_on_the_newest() {
        let mut b = Backdrop { from: None, to: None, t: 1., want: None, since: 0. };
        let mut t = 0.;
        for i in 0..5 { b.step(Some(format!("{i}").into()), t, 0.016); t += 0.05 }
        assert!(b.to.is_none(), "still moving");
        for _ in 0..200 { b.step(Some("4".into()), t, 0.016); t += 0.016 }
        assert_eq!(b.to.as_deref(), Some(&PathBuf::from("4")));
        assert!(!b.step(Some("4".into()), t, 0.016), "idle once settled");
    }
}
