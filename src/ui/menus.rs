//! Start menu, item menus, search, and small prompts.
use super::{keyboard::*, kit::*, *};
use crate::library::{emulators::{Get, Offer}, ports::{Origin, Project}};
use crate::{config::{GameButton, Sort}, gfx::{draw::*, icons::Icon}, sys::{hardware::{Change, PadMode}, status::{MediaKey, Set}}};

type Act = Box<dyn FnMut(&mut Ctx) -> Nav>;

/// A titled list where each row carries what it does.
pub struct Menu { /// The first row is the media player.
    media: bool, /// Sent when the menu is closed with B.
    on_back: Option<AppCmd>, title: String, rows: Vec<Row>, acts: Vec<Act>, list: List, slide: f32 }

impl Menu {
    pub fn new(title: impl Into<String>) -> Self { Self { media: false, on_back: None, title: title.into(), rows: vec![], acts: vec![], list: List::default(), slide: 0. } }
    pub fn add(&mut self, icon: Icon, title: impl Into<String>, act: impl FnMut(&mut Ctx) -> Nav + 'static) { self.row(Row::new(title, Value::None).icon(icon), act) }
    pub fn row(&mut self, row: Row, act: impl FnMut(&mut Ctx) -> Nav + 'static) { self.rows.push(row); self.acts.push(Box::new(act)) }
    /// Send one command and close.
    fn cmd(&mut self, icon: Icon, title: impl Into<String>, c: AppCmd) { self.add(icon, title, move |ctx| { ctx.send(c.clone()); Nav::Pop }) }
}

impl Screen for Menu {
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        if self.media { self.rows[0] = media_row(ctx) }
        match a {
            Action::B | Action::Start => { ctx.sfx(Sfx::Back); if let Some(c) = self.on_back.clone() { ctx.send(c) } Nav::Pop }
            _ => match self.list.handle(&a, &self.rows, ctx) {
                ListEvent::Adjust(0, step) if self.media => { ctx.send(AppCmd::SetStatus(Set::Media(if step > 0 { MediaKey::Next } else { MediaKey::Previous }))); Nav::Stay }
                ListEvent::Activate(i) | ListEvent::Adjust(i, _) => self.acts[i](ctx),
                _ => Nav::Stay,
            },
        }
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        if self.media { self.rows[0] = media_row(ctx) }
        let busy = approach(&mut self.slide, 1., 18., ctx.dt);
        dl.rect(SCREEN, 0., Color::BLACK.alpha(0.45 * self.slide));
        let h = (self.rows.len() as f32 * 92. + 140.).min(900.);
        let r = Rect::new(40. - (1. - self.slide) * 120., (H - h) / 2., 680., h);
        panel(dl, ctx, r, 36.);
        dl.text(Rect::new(r.x + 36., r.y + 20., r.w - 72., 70.), self.title.as_str(), 36., Weight::Bold, ctx.theme.text, Align::Left);
        self.list.draw(dl, ctx, Rect::new(r.x + 14., r.y + 100., r.w - 28., r.h - 124.), &self.rows) | busy
    }
    fn hints(&self, ctx: &Ctx) -> Vec<(Button, String)> {
        if self.media && self.list.sel == 0 && ctx.status.media.is_some() { return vec![(Button::Dpad, "Previous / next track".into()), (Button::A, "Play / pause".into()), (Button::B, "Close".into())] }
        vec![(Button::A, "Choose".into()), (Button::B, "Close".into())]
    }
    fn overlay(&self) -> bool { true }
}

fn media_row(ctx: &Ctx) -> Row {
    match &ctx.status.media {
        Some(m) => {
            let r = Row::new(if m.title.is_empty() { "Unknown title" } else { m.title.as_str() }, Value::Choice(if m.playing { "Playing" } else { "Paused" }.into())).icon(Icon::Play);
            if m.artist.is_empty() { r } else { r.detail(m.artist.as_str()) }
        }
        None => Row::new("Nothing is playing", Value::None).detail("Shows music and videos from other apps").icon(Icon::Play).enabled(false),
    }
}

/// Menu that starts with the media player. The row below it is selected, so opening the menu and pressing A works as before.
fn with_media(ctx: &Ctx, title: impl Into<String>) -> Menu {
    let mut m = Menu::new(title);
    m.media = true;
    m.row(media_row(ctx), |ctx| { ctx.send(AppCmd::SetStatus(Set::Media(MediaKey::Toggle))); Nav::Stay });
    m.list.sel = 1;
    m
}

/// `open` shows the question: on top of the menu, or in its place.
fn exits(m: &mut Menu, title: String, open: fn(Box<dyn Screen>) -> Nav) {
    let t = title.clone();
    m.add(Icon::Close, "Exit game", move |_| open(Box::new(Confirm::new(format!("Exit {t}?"),
        vec!["Asks the game to close, like its own close button.".into(), "Save first: not every game does that by itself.".into()], "Exit game", AppCmd::CloseGame { force: false }))));
    m.row(Row::new("Force exit", Value::Danger).icon(Icon::Warning), move |_| open(Box::new(Confirm::new(format!("Force {title} to close?"),
        vec!["For a game that no longer responds.".into(), "Progress since your last save is lost.".into()], "Force exit", AppCmd::CloseGame { force: true }))));
}

/// Opened by holding a button during a game.
pub fn in_game(ctx: &Ctx, id: GameId) -> Menu {
    let game = ctx.game(id);
    let title = game.map_or("Game".into(), |g| g.title.clone());
    let mut m = with_media(ctx, title.clone());
    m.on_back = Some(AppCmd::ResumeGame);
    m.add(Icon::Play, "Resume game", |ctx| { ctx.send(AppCmd::ResumeGame); Nav::Pop });
    m.add(Icon::Gamepad, "Controller settings", move |ctx| Nav::Push(Box::new(controller(ctx, id))));
    m.add(Icon::Sun, "Quick Settings", |_| Nav::Push(Box::new(chrome::QuickSettings::default())));
    if game.is_some_and(info::has_achievements) { m.add(Icon::Trophy, "Achievements", move |_| Nav::Push(Box::new(info::Info::achievements(id)))) }
    exits(&mut m, title, Nav::Push);
    m
}

fn controller(ctx: &Ctx, id: GameId) -> Menu {
    let mut m = Menu::new("Controller settings");
    let button = GameButton::ALL.iter().position(|b| b.0 == ctx.cfg.game_button).unwrap_or(0);
    m.row(Row::new("In-game menu", Value::Choice(GameButton::ALL[button].1.into())).icon(Icon::Layers), move |ctx| {
        ctx.config(|c| c.game_button = GameButton::ALL[(button + 1) % GameButton::ALL.len()].0);
        Nav::Replace(Box::new(controller(ctx, id)))
    });
    if ctx.hw.caps.pad_mode {
        for (mode, label) in [(PadMode::Gamepad, "Gamepad mode"), (PadMode::Desktop, "Mouse and keyboard mode")] {
            m.add(Icon::Gamepad, label, move |_| Nav::Push(Box::new(Confirm::new("Switch controller mode?",
                vec!["This replaces button remaps made in Armoury Crate.".into(), "The back buttons are left alone.".into()], "Switch", AppCmd::Hardware(Change::PadMode(mode))))));
        }
    }
    if ctx.hw.caps.armoury_crate { m.cmd(Icon::Handheld, "Open Armoury Crate", AppCmd::OpenArmouryCrate) }
    // Steam's own layout editor, for games Steam starts.
    if let Some(LaunchTarget::Shell(s)) = ctx.game(id).map(|g| &g.launch.target) && let Some(app) = s.strip_prefix("steam://rungameid/") {
        m.cmd(Icon::Edit, "Steam controller layout", AppCmd::OpenUri(format!("steam://controllerconfig/{app}")));
    }
    m
}

/// Emulators the library needs. Nothing is downloaded before the user confirms.
pub fn emulators(offers: Vec<Offer>) -> Menu {
    let mut m = Menu::new("Missing emulators");
    let ask = |v: Vec<Offer>| move |_: &mut Ctx| {
        let mut lines: Vec<String> = v.iter().map(|o| {
            let what = match &o.get { Get::Install { program: false, cores } => format!("{} cores: {}", o.name, cores.join(", ")), _ => o.name.clone() };
            if o.note.is_empty() { what } else { format!("{what}: {}", o.note.replacen("Needs", "needs", 1)) }
        }).collect();
        lines.push("Downloads come from each project's official releases.".into());
        Nav::Replace(Box::new(Confirm::new("Install these emulators?", lines, "Install", AppCmd::InstallEmulators(v.clone()))))
    };
    let all: Vec<Offer> = offers.iter().filter(|o| matches!(o.get, Get::Install { .. })).cloned().collect();
    if all.len() > 1 { m.row(Row::new(format!("Install all {}", all.len()), Value::Chevron).icon(Icon::Download), ask(all)) }
    for o in offers {
        let row = Row::new(o.name.as_str(), Value::None).icon(Icon::Cartridge);
        match o.get {
            Get::Install { .. } => m.row(row.detail(format!("For {}", o.systems.join(", "))), ask(vec![o])),
            Get::Page(url) => m.row(row.icon(Icon::Desktop).detail("Opens its website. Then use Sort Downloads"), move |ctx| { ctx.send(AppCmd::OpenUri(url.into())); Nav::Pop }),
            Get::Nothing => m.row(Row::new(o.name.as_str(), Value::None).icon(Icon::Cartridge).detail("Set its emulator in Settings").enabled(false), |_| Nav::Stay),
        }
    }
    if m.rows.is_empty() { m.row(Row::new("Nothing is missing", Value::None).icon(Icon::Check).enabled(false), |_| Nav::Stay) }
    m
}

/// Ports of the game `id`, as sorted by the search.
pub fn recomps(projects: Vec<Project>, id: GameId) -> Menu {
    let mut m = Menu::new("Possible recomps");
    for p in projects {
        let source = match p.origin { Origin::Known => "Known to Chrysalis".into(), Origin::Listed => "From recomplauncher.com".into(), Origin::Search(stars) => format!("{stars} stars on GitHub") };
        let platform = p.platform.as_ref().map(|p| p.1.clone()).unwrap_or_default();
        m.row(Row::new(p.title.as_str(), Value::Choice(platform)).icon(if p.origin == Origin::Known { Icon::Check } else { Icon::Search }).detail(source),
            move |ctx| Nav::Push(Box::new(recomp(p.clone(), id, ctx.windows))));
    }
    m
}

fn recomp(p: Project, id: GameId, windows: bool) -> Menu {
    let mut m = Menu::new(p.title.clone());
    let url = p.url();
    // shortcut: installing knows only the Windows files of a release, add the Linux ones when `ports::pick` can choose them.
    if windows { m.row(Row::new("Download and set up", Value::Text(p.size.clone())).icon(Icon::Download), move |_| {
        let mut lines = vec![format!("From github.com/{}", p.repo), "Its files go to your ports folder, and its setup may run once.".into()];
        if p.origin != Origin::Known { lines.push("Chrysalis has not checked this program. Install it only if you trust it.".into()) }
        lines.push("You need your own copy of the game.".into());
        lines.extend(wrap(&p.note, 78).into_iter().take(6));
        Nav::Replace(Box::new(Confirm::new(format!("Install {}?", p.title), lines, "Install", AppCmd::InstallRecomp(Box::new(p.clone()), id))))
    }) }
    m.cmd(Icon::Search, "Open on GitHub", AppCmd::OpenUri(url));
    m
}

/// Lines of at most `width` letters, broken at spaces.
fn wrap(s: &str, width: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for w in s.split_whitespace() {
        match out.last_mut() { Some(l) if l.chars().count() + 1 + w.chars().count() <= width => { l.push(' '); l.push_str(w) } _ => out.push(w.into()) }
    }
    out
}

pub fn start(ctx: &Ctx) -> Menu {
    let mut m = with_media(ctx, "Menu");
    if let Some(id) = ctx.playing {
        m.cmd(Icon::Gamepad, "Current game", AppCmd::GameMenu);
        exits(&mut m, ctx.game(id).map_or("the game".into(), |g| g.title.clone()), Nav::Replace);
    }
    if ctx.windows { m.add(Icon::Desktop, "Exit to Desktop", |ctx| { ctx.send(AppCmd::ExitToDesktop { close: false }); Nav::Pop }) }
    m.add(Icon::Sun, "Quick Settings", |_| Nav::Replace(Box::new(chrome::QuickSettings::default())));
    m.add(Icon::Edit, "Edit Grid", |ctx| { ctx.grid_req = Some(GridReq::Edit); Nav::Home });
    m.add(Icon::Plus, "New", |ctx| Nav::Replace(Box::new(new_item(ctx))));
    m.add(Icon::Download, "Import ROMs", |_| Nav::Replace(Box::new(import::Import::default())));
    m.add(Icon::Check, "Select games", |ctx| { ctx.grid_req = Some(GridReq::Select); Nav::Home });
    let label = |s: Sort| match s { Sort::Manual => "Manual", Sort::AZ => "A-Z", Sort::RecentlyPlayed => "Recently Played", Sort::MostPlayed => "Most Played", Sort::DateAdded => "Date Added", Sort::Platform => "Platform" };
    m.row(Row::new("Sort", Value::Text(label(ctx.cfg.sort).into())).icon(Icon::Layers), move |_| {
        let mut m = Menu::new("Sort");
        for s in [Sort::Manual, Sort::AZ, Sort::RecentlyPlayed, Sort::MostPlayed, Sort::DateAdded, Sort::Platform] {
            m.add(Icon::Layers, label(s), move |ctx| { ctx.config(|c| c.sort = s); Nav::Pop });
        }
        Nav::Replace(Box::new(m))
    });
    if ctx.windows { m.add(Icon::Bolt, "Optimize Handheld", |_| Nav::Replace(Box::new(optimize::Optimize::default()))) }
    m.add(Icon::Settings, "Settings", |_| Nav::Replace(Box::new(settings::Settings::default())));
    m.add(Icon::Power, "Close Chrysalis", |ctx| { ctx.send(AppCmd::ExitToDesktop { close: true }); Nav::Pop });
    m
}

fn new_item(_: &Ctx) -> Menu {
    let mut m = Menu::new("New");
    m.add(Icon::Clock, "Add Widget", |_| {
        let mut m = Menu::new("Add Widget");
        for (w, l, i) in [(Widget::Clock, "Clock", Icon::Clock), (Widget::LastPlayed, "Last Played", Icon::Play), (Widget::RecentlyPlayed, "Recently Played", Icon::Layers),
            (Widget::RandomGame, "Random Game", Icon::Dice), (Widget::Log, "Log", Icon::Chart), (Widget::Picnic, "Picnic", Icon::Camera)] {
            m.add(i, l, move |ctx| { ctx.grid_req = Some(GridReq::Add(ItemRef::Widget(w))); Nav::Home });
        }
        Nav::Replace(Box::new(m))
    });
    m.add(Icon::Gamepad, "Add Pod shortcut", |_| {
        let mut m = Menu::new("Add Pod shortcut");
        for (p, l, i) in [(Pod::Log, "Log", Icon::Chart), (Pod::Picnic, "Picnic", Icon::Camera), (Pod::Settings, "Settings", Icon::Settings)] {
            m.add(i, l, move |ctx| { ctx.grid_req = Some(GridReq::Add(ItemRef::Pod(p))); Nav::Home });
        }
        Nav::Replace(Box::new(m))
    });
    m.add(Icon::Folder, "New Folder", |_| Nav::Replace(Box::new(Prompt::new("Folder name", "", |s, ctx| ctx.send(AppCmd::AddFolder { name: s, color: "breeze".into(), rule: None })))));
    m.add(Icon::Star, "New Smart Folder", |ctx| Nav::Replace(Box::new(smart(ctx))));
    m
}

fn smart(ctx: &Ctx) -> Menu {
    let mut m = Menu::new("New Smart Folder");
    for (l, color, icon, rule) in [
        ("Favorites", "sunflower", Icon::Star, SmartRule::Favorites), ("Recent", "breeze", Icon::Clock, SmartRule::Recent),
        ("Most Played", "coral", Icon::Trophy, SmartRule::MostPlayed), ("Unplayed", "mint", Icon::Play, SmartRule::Unplayed),
        ("Newly Added", "wisteria", Icon::Plus, SmartRule::NewlyAdded), ("Ports & Recomps", "dawn", Icon::Chip, SmartRule::Source(Source::Port)),
    ] { m.cmd(icon, l, AppCmd::AddFolder { name: l.into(), color: color.into(), rule: Some(rule) }) }
    let mut pick = |title: &'static str, icon, mut values: Vec<String>, rule: fn(String) -> SmartRule| {
        values.sort();
        values.dedup();
        if values.is_empty() { return }
        m.row(Row::new(title, Value::Chevron).icon(icon), move |_| {
            let mut m = Menu::new(title);
            for v in &values { m.cmd(icon, v.as_str(), AppCmd::AddFolder { name: v.clone(), color: "wisteria".into(), rule: Some(rule(v.clone())) }) }
            Nav::Replace(Box::new(m))
        });
    };
    pick("By platform", Icon::Gamepad, ctx.games.iter().map(|g| g.platform.clone()).collect(), SmartRule::Platform);
    pick("By genre", Icon::Palette, ctx.games.iter().filter_map(|g| g.meta.genre.clone()).collect(), SmartRule::Genre);
    m.add(Icon::Search, "Title contains…", |_| Nav::Replace(Box::new(Prompt::new("Title contains", "", |s, ctx| {
        ctx.send(AppCmd::AddFolder { name: s.clone(), color: "slate".into(), rule: Some(SmartRule::TitleContains(s)) })
    }))));
    m
}

pub fn folder(id: i64, ctx: &Ctx) -> Menu {
    let name = ctx.folders.iter().find(|(f, _)| f.id == id).map_or(String::new(), |(f, _)| f.name.clone());
    let mut m = Menu::new(name.clone());
    m.row(Row::new("Delete folder", Value::Danger).icon(Icon::Trash).detail("Games stay in your library"), move |_| {
        Nav::Replace(Box::new(Confirm::new(format!("Delete \"{name}\"?"), vec!["The games inside return to Home.".into()], "Delete folder", AppCmd::DeleteFolder(id))))
    });
    m
}

fn add_to_folder(ids: Vec<GameId>, ctx: &Ctx) -> Menu {
    let mut m = Menu::new("Add to folder");
    for (f, _) in ctx.folders.iter().filter(|(f, _)| f.rule.is_none()) { m.cmd(Icon::Folder, f.name.as_str(), AppCmd::AddToFolder(f.id, ids.clone())) }
    if m.rows.is_empty() { m.row(Row::new("No folders yet", Value::None).detail("Make one from Menu, New").enabled(false), |_| Nav::Stay) }
    m
}

pub fn bulk(ids: Vec<GameId>, folder: Option<i64>, _: &Ctx) -> Menu {
    let mut m = Menu::new(format!("{} selected", ids.len()));
    shared(&mut m, ids, folder);
    m
}

fn shared(m: &mut Menu, ids: Vec<GameId>, folder: Option<i64>) {
    let i = ids.clone();
    m.add(Icon::Folder, "Add to folder", move |ctx| Nav::Replace(Box::new(add_to_folder(i.clone(), ctx))));
    if let Some(f) = folder { m.cmd(Icon::Close, "Remove from Folder", AppCmd::RemoveFromFolder(f, ids.clone())) }
    if ids.len() > 1 {
        m.cmd(Icon::Star, "Add to Favorites", AppCmd::SetFavorite(ids.clone(), true));
        m.cmd(Icon::StarOutline, "Remove from Favorites", AppCmd::SetFavorite(ids.clone(), false));
    }
    m.cmd(Icon::Download, "Download artwork and info", AppCmd::Scrape { games: ids.clone(), force: ids.len() == 1 });
    m.cmd(Icon::Lock, "Hide", AppCmd::SetHidden(ids, true));
}

/// What the user can do about crossed-out Mii faces.
pub fn mii_faces(id: GameId, found: Option<PathBuf>) -> Box<dyn Screen> {
    let text = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    if let Some(from) = found {
        let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return Box::new(Confirm::new("Copy the Mii faces?", text(&["Azahar is missing the system file that holds them.", &format!("Your {name} folder has it. Chrysalis can copy it over."), "Close Azahar first."]), "Copy", AppCmd::CopyMiiFaces(id, from)));
    }
    let mut m = Menu::new("Missing Mii faces");
    m.row(Row::new("Get them from my 3DS", Value::Chevron).icon(Icon::Download).detail("Needs Luma3DS 13.3.1 or newer"), move |_| Nav::Push(Box::new(Steps(id, Confirm::new("Get them from your 3DS",
        ["The faces are in a system file that Azahar can't include.", "", "1. Start the Azahar Artic Setup Tool on your 3DS and press A.", "2. Choose Next and type in the address it shows.", "3. Azahar opens and copies the files. Both need the same Wi-Fi.", "",
            "This also copies data that identifies your console. Never share your", "Azahar folder, and don't go online with both at the same time."].map(String::from).to_vec(), "Next", AppCmd::MiiFaces(id))))));
    m.row(Row::new("Get the setup tool", Value::Chevron).icon(Icon::Search).detail("Opens its page. It goes on your 3DS"), |ctx| { ctx.send(AppCmd::OpenUri(crate::library::mii::TOOL.into())); Nav::Stay });
    Box::new(m)
}

/// A page of steps that leads to the address prompt.
struct Steps(GameId, Confirm);
impl Screen for Steps {
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        let id = self.0;
        if a == Action::A && self.1.on_yes { ctx.sfx(Sfx::Select); return Nav::Replace(Box::new(Prompt::new("Address on the 3DS", "", move |s, ctx| ctx.send(AppCmd::ConnectMiiFaces(id, s))))) }
        self.1.handle(a, ctx)
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool { self.1.draw(dl, ctx) }
    fn hints(&self, ctx: &Ctx) -> Vec<(Button, String)> { self.1.hints(ctx) }
    fn overlay(&self) -> bool { true }
}

pub fn game(id: GameId, folder: Option<i64>, ctx: &Ctx) -> Menu {
    let Some(g) = ctx.game(id).cloned() else { return Menu::new("Options") };
    let mut m = Menu::new("Options");
    if ctx.playing == Some(id) { exits(&mut m, g.title.clone(), Nav::Replace) }
    shared(&mut m, vec![id], folder);
    if g.hidden { m.acts.pop(); m.rows.pop(); m.cmd(Icon::Lock, "Show again", AppCmd::SetHidden(vec![id], false)) }
    m.cmd(Icon::Chip, "Search for a recomp", AppCmd::FindRecomp(id));
    if crate::library::mii::concerns(&g) { m.cmd(Icon::Warning, "Missing Mii faces", AppCmd::MiiFaces(id)) }
    let edit = |g: &Game, f: fn(&mut Game, String)| { let g = g.clone(); move |s: String, ctx: &mut Ctx| { let mut g = g.clone(); f(&mut g, s); ctx.send(AppCmd::EditGame { id: g.id, title: g.title, launch: g.launch }) } };
    let (e, t) = (edit(&g, |g, s| if !s.trim().is_empty() { g.title = s.trim().into() }), g.title.clone());
    m.add(Icon::Edit, "Rename", move |_| Nav::Replace(Box::new(Prompt::new("Title", &t, e.clone()))));
    if let LaunchTarget::Exe(exe) = &g.launch.target {
        let (e, args) = (edit(&g, |g, s| g.launch.args = split_args(&s)), join_args(&g.launch.args));
        m.row(Row::new("Launch arguments", Value::None).icon(Icon::Bolt).detail(if args.is_empty() { "None".into() } else { args.clone() }), move |_| Nav::Replace(Box::new(Prompt::new("Launch arguments", &args, e.clone()))));
        for (title, icon, now, set) in [
            ("Executable", Icon::Play, Some(exe.clone()), (|g, p| g.launch.target = LaunchTarget::Exe(p)) as fn(&mut Game, PathBuf)),
            ("Run before launch", Icon::ChevronLeft, g.launch.pre.clone(), |g, p| g.launch.pre = Some(p)),
            ("Run after exit", Icon::ChevronRight, g.launch.post.clone(), |g, p| g.launch.post = Some(p)),
        ] {
            let g = g.clone();
            m.row(Row::new(title, Value::None).icon(icon).detail(now.map_or("None".into(), |p| p.to_string_lossy().into_owned())), move |_| Nav::Replace(Box::new(Pick { browser: browser::Browser::new("game-file", true), game: Some(g.clone()), set })));
        }
        let gd = g.clone();
        m.row(Row::new("Working directory", Value::None).icon(Icon::Folder).detail(g.launch.cwd.as_ref().map_or("Same as executable".into(), |p| p.to_string_lossy().into_owned())),
            move |_| Nav::Replace(Box::new(Pick { browser: browser::Browser::new("game-file", false), game: Some(gd.clone()), set: |g, p| g.launch.cwd = Some(p) })));
    }
    m
}

/// Quotes group words; a backslash is literal because these are Windows paths.
pub fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (vec![], String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' => { quoted = !quoted; any = true }
            c if c.is_whitespace() && !quoted => { if any || !cur.is_empty() { out.push(std::mem::take(&mut cur)) } any = false }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() { out.push(cur) }
    out
}
fn join_args(a: &[String]) -> String { a.iter().map(|s| if s.is_empty() || s.contains(char::is_whitespace) { format!("\"{s}\"") } else { s.clone() }).collect::<Vec<_>>().join(" ") }

/// File picker that edits one field of a game.
struct Pick { browser: browser::Browser, game: Option<Game>, set: fn(&mut Game, PathBuf) }
impl Screen for Pick {
    fn update(&mut self, ctx: &mut Ctx) { self.browser.update(ctx) }
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        let nav = self.browser.handle(a, ctx);
        if ctx.picked.as_ref().is_some_and(|p| p.0 == "game-file") && let (Some((_, p)), Some(mut g)) = (ctx.picked.take(), self.game.take()) {
            (self.set)(&mut g, p);
            ctx.send(AppCmd::EditGame { id: g.id, title: g.title, launch: g.launch });
        }
        nav
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool { self.browser.draw(dl, ctx) }
    fn hints(&self, ctx: &Ctx) -> Vec<(Button, String)> { self.browser.hints(ctx) }
    fn overlay(&self) -> bool { true }
}

pub struct Prompt { kb: Keyboard, done: Box<dyn FnMut(String, &mut Ctx)>, allow_empty: bool }
impl Prompt {
    pub fn new(title: &str, initial: &str, done: impl FnMut(String, &mut Ctx) + 'static) -> Self { Self { kb: Keyboard::new(title, initial, false), done: Box::new(done), allow_empty: !initial.is_empty() } }
}
impl Screen for Prompt {
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        match self.kb.handle(&a, ctx) {
            KeyEvent::None => Nav::Stay,
            KeyEvent::Cancel => Nav::Pop,
            KeyEvent::Done(s) => { if self.allow_empty || !s.trim().is_empty() { (self.done)(s, ctx) } Nav::Pop }
        }
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool { dl.rect(SCREEN, 0., Color::BLACK.alpha(0.5)); self.kb.draw(dl, ctx); false }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![(Button::A, "Type".into()), (Button::Start, "Done".into()), (Button::B, "Cancel".into())] }
    fn overlay(&self) -> bool { true }
    fn wants_text(&self) -> bool { true }
}

/// Instant search. Left/right bumpers walk the results while the keyboard keeps the D-pad.
pub struct Search { kb: Keyboard, sel: usize }
impl Search {
    pub fn new() -> Self {
        let mut kb = Keyboard::new("Search", "", false);
        kb.dy = 48.;
        Self { kb, sel: 0 }
    }
    fn results<'a>(&self, ctx: &'a Ctx) -> Vec<&'a Game> { search(&ctx.games, &self.kb.text, 7) }
}
impl Default for Search { fn default() -> Self { Self::new() } }

/// Every word must match. Titles that start with the query come first, then word starts.
pub fn search<'a>(games: &'a [Game], q: &str, limit: usize) -> Vec<&'a Game> {
    let q = q.trim().to_lowercase();
    if q.is_empty() { return vec![] }
    let words: Vec<&str> = q.split_whitespace().collect();
    let mut v: Vec<(u8, &Game)> = games.iter().filter(|g| !g.missing && !g.hidden).filter_map(|g| {
        let t = g.title.to_lowercase();
        words.iter().all(|w| t.contains(w)).then(|| (if t.starts_with(&q) || g.sort_title.starts_with(&q) { 0 } else if t.split_whitespace().any(|w| w.starts_with(words[0])) { 1 } else { 2 }, g))
    }).collect();
    v.sort_by(|a, b| (a.0, &a.1.sort_title).cmp(&(b.0, &b.1.sort_title)));
    v.into_iter().take(limit).map(|(_, g)| g).collect()
}

impl Screen for Search {
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        let ids: Vec<GameId> = self.results(ctx).iter().map(|g| g.id).collect();
        match a {
            Action::Lb => { self.sel = self.sel.saturating_sub(1); ctx.sfx(Sfx::Navigate); return Nav::Stay }
            Action::Rb => { self.sel = (self.sel + 1).min(ids.len().saturating_sub(1)); ctx.sfx(Sfx::Navigate); return Nav::Stay }
            Action::Rt => return self.open(&ids, ctx),
            _ => {}
        }
        let before = self.kb.text.clone();
        match self.kb.handle(&a, ctx) {
            KeyEvent::Cancel => Nav::Pop,
            KeyEvent::Done(_) => self.open(&ids, ctx),
            KeyEvent::None => { if self.kb.text != before { self.sel = 0 } Nav::Stay }
        }
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        dl.rect(SCREEN, 0., Color::BLACK.alpha(0.55));
        let r = Rect::new(60., 16., W - 120., 228.);
        panel(dl, ctx, r, 36.);
        let found = self.results(ctx);
        if found.is_empty() {
            let t = if self.kb.text.trim().is_empty() { "Type to search your library" } else { "No games match" };
            dl.text(r, t, 30., Weight::SemiBold, ctx.theme.text2, Align::Center);
        }
        for (i, g) in found.iter().enumerate() {
            let c = Rect::new(r.x + 80. + i as f32 * 250., r.y + 20., 150., 150.);
            if i == self.sel { ring(dl, ctx, c, 26., 1.) }
            home::game_tile(dl, ctx, g, c, 26., 0.);
            dl.text(Rect::new(c.x - 42., c.y + 162., c.w + 84., 36.), g.title.as_str(), 20., Weight::SemiBold, ctx.theme.text, Align::Center);
        }
        self.kb.draw(dl, ctx);
        false
    }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![(Button::A, "Type".into()), (Button::Lb, "Previous".into()), (Button::Rb, "Next".into()), (Button::Rt, "Open".into()), (Button::B, "Close".into())] }
    fn overlay(&self) -> bool { true }
    fn wants_text(&self) -> bool { true }
}
impl Search {
    fn open(&self, ids: &[GameId], ctx: &mut Ctx) -> Nav {
        let Some(id) = ids.get(self.sel) else { ctx.sfx(Sfx::Error); return Nav::Stay };
        ctx.sfx(Sfx::Select);
        Nav::Replace(Box::new(info::Info::new(*id, None)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn game_menu_controls_media_and_returns_to_the_game() {
        let mut c = crate::ui::home::tests::ctx(3);
        let id = c.games[0].id;
        c.playing = Some(id);
        c.status.media = Some(Default::default());
        let mut m = in_game(&c, id);
        let mut go = |a, c: &mut Ctx| { c.cmds.clear(); let n = m.handle(a, c); c.cmds.retain(|x| !matches!(x, AppCmd::Sfx(_))); (std::mem::take(&mut c.cmds), n) };
        assert!(matches!(go(Action::B, &mut c), (v, Nav::Pop) if matches!(v[..], [AppCmd::ResumeGame])));
        go(Action::Move(Dir::Up, false), &mut c);
        assert!(matches!(&go(Action::A, &mut c).0[..], [AppCmd::SetStatus(Set::Media(MediaKey::Toggle))]));
        assert!(matches!(&go(Action::Move(Dir::Right, false), &mut c).0[..], [AppCmd::SetStatus(Set::Media(MediaKey::Next))]));
        c.status.media = None;
        assert!(go(Action::A, &mut c).0.is_empty(), "nothing to play");
        assert!(go(Action::Move(Dir::Left, false), &mut c).0.is_empty());
    }
    #[test]
    fn a_running_game_can_be_closed_from_the_launcher() {
        let mut c = crate::ui::home::tests::ctx(3);
        let id = c.games[0].id;
        let row = |m: &Menu| m.rows.iter().position(|r| r.title == "Exit game");
        assert!(row(&start(&c)).is_none() && row(&game(id, None, &c)).is_none());
        c.playing = Some(id);
        assert!(row(&game(c.games[1].id, None, &c)).is_none(), "another game");
        for mut m in [start(&c), game(id, None, &c)] {
            m.list.sel = row(&m).unwrap();
            let Nav::Replace(mut ask) = m.handle(Action::A, &mut c) else { panic!("asks first") };
            ask.handle(Action::Move(Dir::Right, false), &mut c);
            c.cmds.clear();
            ask.handle(Action::A, &mut c);
            assert!(c.cmds.iter().any(|x| matches!(x, AppCmd::CloseGame { force: false })));
        }
    }
    #[test]
    fn args_round_trip() {
        for s in [r#"--fullscreen -w 1920"#, r#"-mod "C:\My Mods\x" -y"#, r#""" a"#] { assert_eq!(join_args(&split_args(s)), s) }
        assert_eq!(split_args(r#"--path="C:\a b""#), [r"--path=C:\a b"]);
    }
}
