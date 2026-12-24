//! Renders every screen with invented data to PNG files: cargo run --example screens -- <out dir> [name filter]
use chrysalis::{app::resolve_theme, config::*, db::now, gfx::{draw::*, renderer::Renderer}, model::*, sys::{hardware as hw, status}, ui::*};
use std::{path::{Path, PathBuf}, sync::Arc};

const TITLES: [(&str, Source, &str); 20] = [
    ("Lantern Reef", Source::Steam, "windows"), ("Ship of Harkinian", Source::Port, "windows"), ("Moss & Iron", Source::Xbox, "windows"), ("Zelda 64: Recompiled", Source::Port, "windows"),
    ("Quiet Orbit", Source::Epic, "windows"), ("Paper Kingdom II", Source::Gog, "windows"), ("Saltglass", Source::Steam, "windows"), ("Neon Causeway", Source::Steam, "windows"),
    ("Hollow Tide", Source::Rom, "snes"), ("Little Comet", Source::Rom, "gba"), ("Bramble Run", Source::Rom, "ps2"), ("The Ninth Bell", Source::Steam, "windows"),
    ("Driftwood Radio", Source::Local, "windows"), ("Astral Post", Source::Steam, "windows"), ("Kettle Knights", Source::Xbox, "windows"), ("OpenGOAL: Jak and Daxter", Source::Port, "windows"),
    ("Sundial", Source::Rom, "gc"), ("Copperline", Source::Steam, "windows"), ("Violet Hours", Source::Steam, "windows"), ("Frostbyte", Source::Epic, "windows"),
];

/// Hills under a sky: enough structure to judge blur, cropping and contrast.
fn art(p: PathBuf, w: u32, h: u32, seed: u32) -> PathBuf {
    let hue = |k: f32| { let a = (seed as f32 * 0.61 + k).fract() * std::f32::consts::TAU; [a.sin() * 0.5 + 0.5, (a + 2.1).sin() * 0.5 + 0.5, (a + 4.2).sin() * 0.5 + 0.5] };
    let (sky, sun, hill) = (hue(0.), hue(0.35), hue(0.6));
    let s = seed as f32;
    image::RgbImage::from_fn(w, h, |x, y| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let asp = w as f32 / h as f32;
        let mut c: [f32; 3] = std::array::from_fn(|i| sky[i] * (0.35 + 0.65 * v));
        if ((u - 0.68) * asp).hypot(v - 0.36) < 0.17 { c = std::array::from_fn(|i| 0.4 + 0.6 * sun[i]) }
        for k in 0..4 {
            let k = k as f32;
            let ridge = 0.5 + k * 0.12 + 0.07 * ((u * asp * (2.3 + k) + s + k * 2.).sin() + 0.4 * (u * asp * (7.1 + k) + s * 2.).sin());
            if v > ridge { c = std::array::from_fn(|i| hill[i] * (0.75 - k * 0.17)) }
        }
        image::Rgb(c.map(|c| (c.clamp(0., 1.) * 255.) as u8))
    }).save(&p).unwrap();
    p
}

fn sample(dir: &Path) -> Ctx {
    let mut db = chrysalis::db::Db::memory().unwrap();
    let found: Vec<Found> = TITLES.iter().enumerate().map(|(i, (t, s, p))| Found { source: *s, source_key: format!("/g/{i}"), title: t.to_string(), platform: p.to_string(), install_dir: None,
        launch: LaunchSpec { target: LaunchTarget::Exe(format!("/g/{i}/game.exe").into()), args: vec![], cwd: None, pre: None, post: None, track_dir: None, env: vec![] } }).collect();
    db.upsert_scan(&found, &[], &[]).unwrap();
    let cfg = Config { setup_done: true, ..Default::default() };
    let mut c = Ctx::new(cfg.clone(), resolve_theme(dir, &cfg));
    c.windows = std::env::var_os("LINUX").is_none();
    c.games = db.games().unwrap();
    std::thread::scope(|s| for (i, g) in c.games.iter_mut().enumerate() { s.spawn(move || {
        if i % 9 != 8 {
            let i = i as u32;
            g.art.grid = Some(art(dir.join(format!("g{i}.png")), 400, 600, i));
            g.art.icon = Some(art(dir.join(format!("i{i}.png")), 400, 400, i));
            g.art.hero = Some(art(dir.join(format!("h{i}.png")), 1920, 1080, i));
            g.art.screenshots = (0..4).map(|k| art(dir.join(format!("s{i}_{k}.png")), 640, 360, i * 7 + k)).collect();
        }
        let n = i as i64;
        g.playtime_s = (n * 7919) % 90000; g.play_count = n % 23 + 1; g.last_played = Some(now() - n * 40000); g.favorite = i % 6 == 0;
        g.meta = Metadata { description: Some("A small crew keeps the last lighthouse burning while the sea climbs the stairs. Chart the reef, barter with the tide, and decide which light to let go out.\n\nEvery night the map changes. Every morning somebody has to draw it again.".into()),
            developer: Some("Example Studio".into()), release_date: Some("29 Sep 2023".into()), genre: Some("Adventure".into()), hltb_main_s: Some(43000), hltb_full_s: Some(56000), ..Default::default() };
    }); });
    c.sessions = (0..60).map(|i| Session { id: i, game_id: c.games[(i as usize * 7) % 20].id, started_at: now() - i * 11000, ended_at: Some(now() - i * 11000 + 5000), active_s: 1200 + (i * 977) % 6000 }).collect();
    let all: Vec<GameId> = c.games.iter().map(|g| g.id).collect();
    let f = |id, name: &str, color: &str, rule| Folder { id, name: name.into(), color: color.into(), icon: None, rule: Some(rule) };
    c.folders = vec![(f(1, "Favorites", "sunflower", SmartRule::Favorites), all[..4].to_vec()), (f(2, "Ports & Recomps", "dawn", SmartRule::Source(Source::Port)), all[4..7].to_vec()),
        (f(3, "SNES", "wisteria", SmartRule::Platform("snes".into())), all[7..9].to_vec())];
    c.shots = c.games.iter().filter(|g| !g.art.screenshots.is_empty()).take(6).map(|g| (Some(g.id), g.art.screenshots.clone())).collect();
    c.status = status::Status { media: Some(status::Media { title: "Night Drive".into(), artist: "Test Artist".into(), playing: true }), battery_pct: Some(76), charging: false, wifi: status::Radio::Connected, bluetooth: status::Radio::On, volume: Some(0.45), muted: false, brightness: Some(60), refresh_hz: Some(120), refresh_options: vec![60, 120], dnd: None };
    c.hw = hw::State { model: hw::Model::RogAlly, model_name: "ROG Ally RC71L".into(),
        caps: hw::Caps { profiles: true, watts: Some((7, 30)), fan_curve: true, cpu_boost: true, led: true, vram_options: vec![hw::Vram::Auto, hw::Vram::Gb(4), hw::Vram::Gb(6), hw::Vram::Gb(8)], pad_mode: true, armoury_crate: true, handheld_companion: false },
        profile: Some(hw::Profile::Performance), watts: Some(hw::Watts { sustained: 15, slow: 20, fast: 25 }), cpu_boost: Some(true), fan_rpm: Some(3200), cpu_temp_c: Some(61), vram: Some(hw::Vram::Gb(4)), vram_now_mb: Some(4096), vrr: None };
    c
}

struct Stage<'a> { gpu: Renderer, out: &'a Path, only: Option<String> }
impl Stage<'_> {
    fn shot(&mut self, name: &str, ctx: &mut Ctx, stack: &mut [Box<dyn Screen>], acts: &[Action]) {
        if self.only.as_ref().is_some_and(|o| !name.contains(o.as_str())) { return }
        ctx.dt = 0.016;
        for s in stack.iter_mut() { s.update(ctx) }
        let top = stack.len() - 1;
        for a in acts { stack[top].handle(a.clone(), ctx); stack[top].update(ctx); }
        let mut dl = DrawList::default();
        for _ in 0..180 {
            ctx.t += 0.016;
            for s in stack.iter_mut() { s.update(ctx) }
            dl = DrawList::default();
            let base = stack.iter().rposition(|s| !s.overlay()).unwrap_or(0);
            let to = stack[base].backdrop(ctx).or(ctx.cfg.wallpaper.clone()).map(Arc::new);
            dl.push(Cmd::Backdrop { from: None, to, t: 1., gradient: ctx.theme.background, dim: 0.12 });
            for (i, s) in stack.iter_mut().enumerate().skip(base) { s.draw(&mut dl, ctx); if i == base { chrome::status_bar(&mut dl, ctx, 1.) } }
            chrome::hints(&mut dl, ctx, &stack[top].hints(ctx), 1.);
        }
        self.gpu.read_rgba(&dl).unwrap().save(self.out.join(format!("{name}.png"))).unwrap();
        println!("{name}");
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("output directory"));
    let tmp = out.join("art");
    std::fs::create_dir_all(&tmp).unwrap();
    let mut st = Stage { gpu: Renderer::headless(1920, 1080).unwrap(), out: &out, only: args.next() };
    let base = sample(&tmp);
    let fresh = |f: &dyn Fn(&mut Config)| { let mut c = Ctx::new(base.cfg.clone(), base.theme.clone()); c.games = base.games.clone(); c.folders = base.folders.clone(); c.sessions = base.sessions.clone();
        c.shots = base.shots.clone(); c.status = base.status.clone(); c.hw = base.hw.clone(); f(&mut c.cfg); c.theme = resolve_theme(&tmp, &c.cfg); c };
    let home = || Box::new(home::Home::default()) as Box<dyn Screen>;
    let mv = |d, n| vec![Action::Move(d, false); n];

    let mut c = fresh(&|_| {});
    st.shot("home_dark", &mut c, &mut [home()], &mv(Dir::Down, 1));
    // For the website: games without a real name.
    for (name, right) in [("web_home_a", 3), ("web_home_b", 5), ("web_home_c", 4)] { st.shot(name, &mut fresh(&|_| {}), &mut [home()], &[mv(Dir::Down, 1), mv(Dir::Right, right)].concat()) }
    st.shot("web_flow", &mut fresh(&|c| { c.zoom = 0; c.row_style = RowStyle::CoverFlow }), &mut [home()], &mv(Dir::Right, 10));
    st.shot("web_carousel", &mut fresh(&|c| { c.zoom = 0; c.row_style = RowStyle::Carousel }), &mut [home()], &mv(Dir::Right, 14));
    st.shot("home_page2", &mut c, &mut [home()], &[Action::Rb]);
    st.shot("home_edit", &mut c, &mut [home()], &[]);
    let mut l = fresh(&|c| c.theme_mode = ThemeMode::Light);
    st.shot("home_light", &mut l, &mut [home()], &mv(Dir::Right, 3));
    st.shot("home_solid_light", &mut fresh(&|c| { c.theme_mode = ThemeMode::Light; c.material = Material::Solid }), &mut [home()], &mv(Dir::Down, 1));
    st.shot("home_dense", &mut fresh(&|c| c.zoom = 3), &mut [home()], &mv(Dir::Down, 1));
    for (n, s) in [("row_standard", RowStyle::Standard), ("row_carousel", RowStyle::Carousel), ("row_coverflow", RowStyle::CoverFlow)] {
        st.shot(n, &mut fresh(&|c| { c.zoom = 0; c.row_style = s }), &mut [home()], &mv(Dir::Right, 12));
    }
    let id = base.games[4].id;
    st.shot("info", &mut c, &mut [Box::new(info::Info::new(id, None))], &[]);
    {
        use chrysalis::achievements::{Achievement, Copy, Set, State};
        let rom = base.games.iter().find(|g| info::has_achievements(g)).unwrap().id;
        let badge = base.games.iter().find_map(|g| g.art.grid.clone());
        let list = (0..14).map(|i| Achievement { title: ["First Steps", "Untouchable", "The Long Way Round Without A Single Jump"][i % 3].into(), about: "Finish the first world without losing a life or using a continue on the way there".into(),
            points: [5, 10, 25][i % 3], earned: (i < 5).then(|| chrono::NaiveDate::from_ymd_opt(2026, 12, 20 - i as u32).unwrap()), hardcore: i % 2 == 0, rarity: 0.6 - i as f32 * 0.04, badge: badge.clone().filter(|_| i != 3) }).collect();
        let mut c = fresh(&|_| {});
        c.achievements.insert(rom, (0., State::NoKey));
        st.shot("trophies_key", &mut c, &mut [Box::new(info::Info::achievements(rom))], &[]);
        c.achievements.insert(rom, (0., State::Ready(Set { title: "x".into(), list, copy: Copy::Unknown })));
        st.shot("trophies", &mut c, &mut [Box::new(info::Info::achievements(rom))], &[]);
        st.shot("trophies_list", &mut c, &mut [Box::new(info::Info::achievements(rom))], &[vec![Action::Move(Dir::Right, false)], mv(Dir::Down, 6)].concat());
    }
    let mut m = menus::mii_faces(id, None);
    if let Nav::Push(steps) = m.handle(Action::A, &mut c) { st.shot("mii_steps", &mut c, &mut [home(), steps], &[]) }
    st.shot("mii_faces", &mut c, &mut [home(), m], &[]);
    st.shot("mii_copy", &mut c, &mut [home(), menus::mii_faces(id, Some("/x/Citra".into()))], &[]);
    st.shot("info_log_light", &mut l, &mut [Box::new(info::Info::new(id, None))], &[Action::Rb]);
    let m = Box::new(menus::start(&c));
    st.shot("menu", &mut c, &mut [home(), m], &[]);
    c.playing = Some(id);
    let m = Box::new(menus::start(&c));
    st.shot("menu_playing", &mut c, &mut [home(), m], &[]);
    c.playing = None;
    st.shot("quick", &mut c, &mut [home(), Box::new(chrome::QuickSettings::default())], &mv(Dir::Down, 1));
    st.shot("search", &mut c, &mut [home(), Box::new(menus::Search::new())], &[Action::Char('o'), Action::Char('n')]);
    for i in 0..6 { st.shot(&format!("settings_{i}"), &mut c, &mut [Box::new(settings::Settings::default())], &(0..i).flat_map(|_| [vec![Action::Move(Dir::Down, true); 12], vec![Action::A]].concat()).collect::<Vec<_>>()) }
    st.shot("settings_library", &mut c, &mut [Box::new(settings::Settings::default())], &[vec![Action::Rb, Action::A], vec![Action::Move(Dir::Down, true); 40]].concat());
    st.shot("pod_log", &mut l, &mut [Box::new(pods::LogPod::default())], &[]);
    st.shot("pod_log_rank", &mut c, &mut [Box::new(pods::LogPod::default())], &[Action::Rb]);
    st.shot("pod_picnic", &mut c, &mut [Box::new(pods::PicnicPod::default())], &[]);
    let rom = |t: &str, s: Option<&str>, f: &str, unpack, problem: Option<&str>| chrysalis::library::import::Item { main: format!("D:/Downloads/{f}").into(), title: t.into(),
        system: s.map(Into::into), choices: vec!["genesis".into(), "psx".into()], unpack, problem: problem.map(Into::into) };
    let mut im = fresh(&|_| {});
    im.platforms = chrysalis::library::platforms::load(Path::new("/nonexistent")).0;
    im.cfg.emulators = [("retroarch".into(), "C:/RetroArch/retroarch.exe".into()), ("pcsx2".into(), "C:/PCSX2/pcsx2-qt.exe".into())].into();
    im.roots = vec![WatchedRoot { id: 1, path: "D:/ROMs".into(), rule: WatchRule { mode: ScanMode::RomPlatform, platform: None, ignore: vec![], exe_override: Default::default() } }];
    let mut screen = import::Import::default();
    screen.update(&mut im);
    im.import_plan = Some(chrysalis::library::import::Plan { known: 2, items: vec![rom("Quest", Some("snes"), "Quest (USA).sfc", false, None), rom("Epic", Some("ps2"), "Epic.zip", true, None),
        rom("Racer", Some("psp"), "Racer.iso", false, None), rom("Mystery", None, "mystery.bin", false, None), rom("Broken", None, "Broken.cue", false, Some("Broken (Track 1).bin is missing"))] });
    st.shot("import", &mut im, &mut [Box::new(screen)], &mv(Dir::Down, 4));
    let pick = |v: &[(&str, bool)]| v.iter().map(|(l, keep)| chrysalis::sys::optimize::Item { id: (*l).into(), label: (*l).into(), keep: *keep }).collect::<Vec<_>>();
    for (name, steps) in [("optimize", mv(Dir::Down, 5)), ("optimize_review", vec![])] {
        let mut o = fresh(&|_| {});
        let mut screen = optimize::Optimize::default();
        screen.update(&mut o);
        o.optimize = Some(chrysalis::sys::optimize::Found {
            pins: pick(&[("Firefox", true), ("File Explorer", true), ("Microsoft Edge", false), ("Microsoft Store", false), ("Outlook", false)]),
            apps: pick(&["Clipchamp", "Microsoft News", "Weather", "Copilot", "Get Help", "Tips", "Microsoft 365 Copilot", "Solitaire", "Outlook", "Power Automate", "Microsoft To Do", "Dev Home", "Feedback Hub",
                "Maps", "Phone Link", "Microsoft Family", "Quick Assist", "Teams", "Widgets", "LinkedIn"].map(|l| (l, false))),
            removed: vec![],
        });
        if name == "optimize" { st.shot(name, &mut o, &mut [Box::new(screen)], &steps); continue }
        screen.update(&mut o);
        if let Nav::Push(dialog) = screen.handle(Action::A, &mut o) { st.shot(name, &mut o, &mut [Box::new(screen), dialog], &mv(Dir::Right, 1)) }
    }
    use chrysalis::library::downloads as dls;
    let mut d = fresh(&|_| {});
    d.platforms = im.platforms.clone();
    d.cfg.emulators = im.cfg.emulators.clone();
    let mut screen = downloads::Downloads::default();
    screen.update(&mut d);
    let prog = |name: &str, kind, note: Option<&str>| dls::Program { from: name.into(), name: name.into(), kind, take: note.is_none(), note: note.map(Into::into) };
    d.downloads = Some(dls::Plan { places: dls::Places { from: "C:/Users/me/Downloads".into(), roms: "D:/ROMs".into(), emulators: "C:/Users/me/Emulators".into(), ports: "C:/Users/me/Games/Ports".into() },
        programs: vec![prog("Dolphin", dls::Kind::Emulator("dolphin".into()), None), prog("PCSX2", dls::Kind::Emulator("pcsx2".into()), Some("You already use C:/PCSX2/pcsx2-qt.exe")), prog("Ship of Harkinian", dls::Kind::Port, None)],
        roms: vec![rom("Quest", Some("snes"), "Quest (USA).sfc", false, None)], leftovers: vec!["a.zip".into(), "b.rar".into()], unknown: 3 });
    screen.update(&mut d);
    st.shot("downloads", &mut d, &mut [Box::new(screen)], &[]);
    let mut screen = downloads::Downloads::default();
    screen.update(&mut d);
    d.downloads = Some(dls::Plan { places: dls::Places { from: "C:/Users/me/Downloads".into(), roms: "D:/ROMs".into(), emulators: "C:/Users/me/Emulators".into(), ports: "C:/Users/me/Games/Ports".into() }, ..Default::default() });
    st.shot("downloads_folders", &mut d, &mut [Box::new(screen)], &[Action::Move(Dir::Down, false), Action::A]);
    {
        let mut c = fresh(&|_| {});
        let id = c.games[0].id;
        c.playing = Some(id);
        let m = Box::new(menus::in_game(&c, id));
        st.shot("game_menu", &mut c, &mut [home(), m], &mv(Dir::Up, 1));
        let m = Box::new(menus::in_game(&c, id));
        st.shot("game_exit", &mut c, &mut [home(), m], &mv(Dir::Down, 3));
    }
    {
        use chrysalis::library::{emulators::missing, platforms, ports::{Origin, Project}};
        let mut c = fresh(&|_| {});
        let all = platforms::load(std::path::Path::new("/nonexistent")).0;
        let used = ["wiiu", "ps2", "snes", "nes", "gc", "wii", "switch"].map(String::from).into();
        let offers = missing(&all, &used, &Default::default(), |_| false);
        st.shot("missing_emulators", &mut c, &mut [home(), Box::new(menus::emulators(offers.clone()))], &[]);
        let mut m = menus::emulators(offers);
        if let Nav::Replace(confirm) = m.handle(Action::A, &mut c) { st.shot("missing_confirm", &mut c, &mut [home(), confirm], &[]) }
        let project = |t: &str, r: &str, origin, platform: Option<(&str, &str)>| Project { title: t.into(), game: "Banjo-Kazooie".into(), repo: r.into(), origin, platform: platform.map(|p| (p.0.into(), p.1.into())), tag: None, size: "18 MB".into(),
            note: "The first time it starts, it asks for your ROM of the USA version and turns it into the files it plays from. That takes about a minute.".into() };
        let m = menus::recomps(vec![project("Banjo: Recompiled", "BanjoRecomp/BanjoRecomp", Origin::Known, Some(("n64", "Nintendo 64"))), project("Banjo-Kazooie Port", "someone/bk-port", Origin::Listed, Some(("n64", "Nintendo 64"))),
            project("Nuts & Bolts Recomp", "someone/nuts", Origin::Listed, Some(("xbox360", "Xbox 360"))), project("SomeRecomp", "someone/SomeRecomp", Origin::Search(41), None)], base.games[0].id);
        let mut m: Box<dyn Screen> = Box::new(m);
        m.handle(Action::Move(Dir::Down, false), &mut c);
        if let Nav::Push(mut one) = m.handle(Action::A, &mut c) && let Nav::Replace(ask) = one.handle(Action::A, &mut c) { st.shot("recomp_confirm", &mut c, &mut [home(), ask], &[]) }
        st.shot("recomps", &mut c, &mut [home(), m], &[]);
    }
    st.shot("start_menu", &mut fresh(&|_| {}), &mut [Box::new(menus::start(&fresh(&|_| {})))], &mv(Dir::Down, 7));
    for i in 0..8 { st.shot(&format!("wizard_{i}"), &mut c, &mut [Box::new(wizard::Wizard::default())], &(0..i).flat_map(|_| [vec![Action::Move(Dir::Down, true); 12], vec![Action::A]].concat()).collect::<Vec<_>>()) }
}
