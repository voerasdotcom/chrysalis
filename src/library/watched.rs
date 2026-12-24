//! User-chosen folders: PC games, loose files and ROMs.
use super::{noise::is_noise, norm, platforms::{self, Platform}, ports, read_text, recomp, wiiu};
use crate::{config::Config, model::*};
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use std::collections::{HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

/// Deep enough for `Name/Binaries/Win64/x.exe` and one wrapper folder above it.
const DEPTH: u32 = 5;
const GAME_ENTRIES: usize = 4_000;
const ROOT_ENTRIES: usize = 50_000;

struct Entry { path: PathBuf, name: String, depth: u32, size: u64, is_dir: bool }

/// Breadth first, so a cut-off keeps the shallow files. Links and junctions are never followed.
fn walk(dir: &Path, depth: u32, limit: usize) -> Result<(Vec<Entry>, bool)> {
    let mut out = vec![];
    let mut queue = VecDeque::from([(dir.to_path_buf(), 0)]);
    let mut seen = 0;
    while let Some((dir, level)) = queue.pop_front() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if level == 0 => return Err(e).with_context(|| format!("read {}", dir.display())),
            Err(e) => { log::warn!("{}: {e}", dir.display()); continue }
        };
        let mut here = vec![];
        for e in entries.flatten() {
            seen += 1;
            if seen > limit { return Ok((out, true)) }
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { continue };
            // is_symlink() is also true for Windows junctions.
            if kind.is_symlink() || name.starts_with('.') { continue }
            let size = if kind.is_file() { e.metadata().map(|m| m.len()).unwrap_or(0) } else { 0 };
            here.push(Entry { path: e.path(), name, depth: level, size, is_dir: kind.is_dir() });
        }
        here.sort_by(|a, b| a.name.cmp(&b.name));
        // The data of an unpacked Wii U game is thousands of files, some with ROM names. Only its program counts.
        let wiiu = here.iter().any(|e| e.is_dir && e.name.eq_ignore_ascii_case("code")) && wiiu::read(&dir).is_some();
        for e in &here {
            if e.is_dir && level < depth && (!wiiu || e.name.eq_ignore_ascii_case("code")) { queue.push_back((e.path.clone(), level + 1)) }
        }
        out.append(&mut here);
    }
    Ok((out, false))
}

pub(crate) fn extension(p: &Path) -> String { p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() }

static TAGS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\{[^}]*\}").ok());
static REGIONS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\([^)]*\)").ok());
static BUILDS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(
    r"(?i)[\s.-]+(?:\((?:v?\d+(?:\.\d+)+|build[^)]*|x64|x86)\)|(?:v\.?\d+(?:\.\d+)*[a-z]?|\d+\.\d+\.\d+(?:\.\d+)*|build[\s.-]?\d+|win(?:32|64)|x64|x86|repack|portable)\b)").ok());

/// "Some_Game_v1.2 [GOG]" becomes "Some Game"; numbers that belong to the name stay.
pub(super) fn clean_title(raw: &str, rom: bool) -> String {
    let cut = |s: String, re: &LazyLock<Option<Regex>>| match re.as_ref() { Some(re) => re.replace_all(&s, " ").into_owned(), None => s };
    let mut s = cut(raw.replace('_', " "), &TAGS);
    if rom { s = cut(s, &REGIONS) }
    s = cut(s, &BUILDS);
    if !s.trim().contains(' ') && s.matches('.').count() >= 2 { s = s.replace('.', " ") }
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_matches([' ', '-', '.']);
    if s.is_empty() { raw.to_owned() } else { s.to_owned() }
}

/// A Linux program. Most have no extension at all, so only the usual forms of game downloads count.
fn native(p: &Path) -> bool {
    cfg!(not(windows)) && (matches!(extension(p).as_str(), "appimage" | "x86_64") || p.file_name().is_some_and(|n| n == "start.sh"))
}

fn spec(exe: PathBuf, track_dir: Option<PathBuf>) -> LaunchSpec {
    let cwd = exe.parent().map(Path::to_path_buf);
    // Shortcuts, scripts and links are for the shell to open.
    let target = if extension(&exe) == "exe" || native(&exe) { LaunchTarget::Exe(exe) } else { LaunchTarget::Shell(exe.to_string_lossy().into_owned()) };
    LaunchSpec { target, args: vec![], cwd, pre: None, post: None, track_dir, env: vec![] }
}

/// Lower is worse. `rel` is the exe relative to the game folder.
fn score(folder: &str, rel: &Path, size: u64) -> i32 {
    let squash = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let stem = rel.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let title = clean_title(folder, true);
    let (want, have) = (squash(&title), squash(&stem));
    let have = ["win64shipping", "wingdkshipping", "x64"].iter().find_map(|s| have.strip_suffix(s)).unwrap_or(&have);
    let acronym: String = title.split_whitespace().filter_map(|w| w.chars().next()).collect::<String>().to_lowercase();
    let mut score = if have == want { 60 }
        else if have.len().min(want.len()) >= 3 && (have.contains(&want) || want.contains(have)) { 35 }
        else if acronym.len() >= 2 && have == acronym { 25 }
        else { 0 };
    score += ((u64::BITS - (size >> 20).leading_zeros()) as i32 * 3).min(30);
    let dirs: Vec<String> = rel.parent().into_iter().flat_map(Path::components).map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
    score -= 10 * dirs.len() as i32;
    if dirs.iter().any(|d| ["_commonredist", "commonredist", "redist", "_redist", "redistributables", "directx", "dotnet", "support", "extras",
        "prerequisites", "engine", "tools", "__installer"].contains(&d.as_str())) { score -= 100 }
    let name = stem.to_lowercase();
    if ["launcher", "setup", "install", "redist", "crash", "helper", "server", "benchmark", "editor", "config", "settings", "unins", "updater", "patcher"]
        .iter().any(|w| name.contains(w) && !want.contains(w)) { score -= 40 }
    score
}

/// A user override is only accepted when it names a file that really is inside the folder.
pub(super) fn inside(dir: &Path, rel: &Path) -> Option<PathBuf> {
    if !rel.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) { return None }
    let full = dir.join(rel);
    let real = full.canonicalize().ok()?;
    (real.is_file() && real.starts_with(dir.canonicalize().ok()?)).then_some(full)
}

/// The game in one subfolder, if there is one.
fn subfolder_game(dir: &Path, folder: &str, rule: &WatchRule, skip: &[String]) -> Result<Option<Found>> {
    let port = recomp::identify(dir).filter(|h| h.confidence >= 60);
    let own = ports::Installed::read(dir);
    let chosen = rule.exe_override.get(folder).and_then(|rel| {
        let exe = inside(dir, rel);
        if exe.is_none() { log::warn!("{folder}: the chosen program {} is not in the folder", rel.display()) }
        exe
    });
    let found = |source, title, exe: PathBuf, track: PathBuf| Found {
        source, title, platform: "windows".into(), source_key: dir.to_string_lossy().into_owned(),
        launch: spec(exe, Some(track)), install_dir: Some(dir.to_path_buf()),
    };
    let title = || clean_title(folder, false);
    if let Some(own) = &own && let Some(s) = own.start(dir) {
        let mut f = found(Source::Port, own.title.clone(), chosen.unwrap_or(s.exe), dir.to_path_buf());
        (f.launch.args, f.launch.env) = (s.args, s.env);
        return Ok(Some(f));
    }
    let title = || own.as_ref().map_or_else(title, |o| o.title.clone());
    let kind = if own.is_some() { Source::Port } else { Source::Local };
    if let Some(h) = port {
        return Ok(Some(found(Source::Port, own.map_or(h.title, |o| o.title), chosen.unwrap_or(h.exe), dir.to_path_buf())));
    }
    if let Some(exe) = chosen {
        return Ok(Some(found(kind, title(), exe, dir.to_path_buf())));
    }
    let (entries, _) = walk(dir, DEPTH, GAME_ENTRIES)?;
    let mut exes: Vec<(i32, &Entry)> = entries.iter()
        .filter(|e| !e.is_dir && (extension(&e.path) == "exe" || native(&e.path)) && !is_noise(&e.name, skip))
        .map(|e| (score(folder, e.path.strip_prefix(dir).unwrap_or(&e.path), e.size) + if native(&e.path) { 200 } else { 0 }, e))
        .filter(|(s, _)| *s > -50)
        .collect();
    exes.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.depth.cmp(&b.1.depth)).then_with(|| a.1.name.cmp(&b.1.name)));
    let shipping = |e: &Entry| { let n = e.name.to_lowercase(); n.ends_with("-win64-shipping.exe") || n.ends_with("-wingdk-shipping.exe") };
    // Unreal: the small root program starts the shipping one, which is the process to follow.
    let (launch, track) = match exes.iter().find(|(_, e)| shipping(e)) {
        Some((_, ship)) => {
            let root = exes.iter().find(|(_, e)| e.depth == 0 && !shipping(e)).map(|(_, e)| *e);
            (root.unwrap_or(ship).path.clone(), ship.path.parent().unwrap_or(dir).to_path_buf())
        }
        None => match exes.first() {
            Some((_, best)) => (best.path.clone(), dir.to_path_buf()),
            None => return Ok(None),
        },
    };
    Ok(Some(found(kind, title(), launch, track)))
}

fn per_subfolder(root: &WatchedRoot, skip: &[String], platforms: &[Platform], cfg: &Config) -> Result<Vec<Found>> {
    let (entries, cut) = walk(&root.path, 0, ROOT_ENTRIES)?;
    ensure!(!cut, "too many items in {}", root.path.display());
    let mut out = vec![];
    for e in entries.iter().filter(|e| e.is_dir && !is_noise(&e.name, skip)) {
        let had = out.len();
        wiiu_in(&e.path, 0, platforms, cfg, &mut out);
        if out.len() > had { continue }
        match subfolder_game(&e.path, &e.name, &root.rule, skip) {
            Ok(found) => out.extend(found),
            Err(e) => log::warn!("{e:#}"),
        }
    }
    Ok(out)
}

fn flat(root: &WatchedRoot, skip: &[String]) -> Result<Vec<Found>> {
    let (entries, cut) = walk(&root.path, 0, ROOT_ENTRIES)?;
    ensure!(!cut, "too many items in {}", root.path.display());
    Ok(entries.into_iter()
        .filter(|e| !e.is_dir && (matches!(extension(&e.path).as_str(), "exe" | "lnk" | "bat" | "url") || native(&e.path)) && !is_noise(&e.name, skip))
        .map(|e| {
            let stem = e.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            // A .bat runs its game from the same folder; a link can point anywhere.
            let track = (extension(&e.path) == "bat").then(|| root.path.clone());
            Found { source: Source::Local, source_key: e.path.to_string_lossy().into_owned(), title: clean_title(&stem, false),
                platform: "windows".into(), launch: spec(e.path, track), install_dir: None }
        })
        .collect())
}

/// Every file below `dir`, not following links.
pub(super) fn files_in(dir: &Path) -> Result<Vec<PathBuf>> {
    let (entries, cut) = walk(dir, DEPTH, ROOT_ENTRIES)?;
    ensure!(!cut, "too many files in {}", dir.display());
    Ok(entries.into_iter().filter(|e| !e.is_dir).map(|e| e.path).collect())
}

/// File names in an "m3u", "cue" or "gdi", as written.
pub(super) fn listed_names(kind: &str, text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter_map(|line| match kind {
        "m3u" => (!line.is_empty() && !line.starts_with('#')).then_some(line),
        "cue" => {
            let rest = line.get(..5).filter(|w| w.eq_ignore_ascii_case("FILE ")).and_then(|_| line.get(5..))?.trim();
            match rest.strip_prefix('"') { Some(q) => q.split('"').next(), None => rest.split_whitespace().next() }
        }
        _ => match line.split_once('"') { Some((_, q)) => q.split('"').next(), None => line.split_whitespace().nth(4) },
    }).map(str::to_owned).collect()
}

/// Files that an .m3u, .cue or .gdi stands in for, in `norm` form.
fn listed_discs(list: &Path, text: &str) -> Vec<String> {
    let dir = list.parent().unwrap_or(Path::new(""));
    listed_names(&extension(list), text).iter().map(|name| norm(&dir.join(name.replace('\\', "/").trim_start_matches("./")))).collect()
}

pub(super) fn accepts(p: &Platform, file: &Path) -> bool {
    let name = file.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let ends = |ext: &str| name.ends_with(&format!(".{}", ext.to_lowercase()));
    // Wii discs in a Wii U package only work inside that package, which `wiiu` finds.
    if p.ignore.iter().any(|e| ends(e)) || ends("nfs") { return false }
    // PS3 disc folders are full of .bin files; only the boot program is the game.
    if p.id == "ps3" && ends("bin") { return name == "eboot.bin" }
    let mut wanted = p.players.iter().flat_map(|x| &x.files).peekable();
    if wanted.peek().is_some() { return wanted.any(|e| ends(e)) }
    // No player lists extensions, so take anything that is not obviously something else.
    ![ "txt", "nfo", "md", "pdf", "jpg", "jpeg", "png", "gif", "webp", "mp4", "xml", "json", "yaml", "ini", "cfg", "log", "dat", "db",
        "sav", "srm", "state", "exe", "bat", "cmd", "com", "lnk", "url", "ps1", "vbs", "js", "msi", "scr", "dll", "reg"].iter().any(|e| ends(e))
}

fn roms_in(dir: &Path, p: &Platform, platforms: &[Platform], skip: &[String], cfg: &Config, out: &mut Vec<Found>) -> Result<()> {
    let (entries, cut) = walk(dir, DEPTH, ROOT_ENTRIES)?;
    ensure!(!cut, "too many files in {}", dir.display());
    let hidden: HashSet<String> = entries.iter()
        .filter(|e| !e.is_dir && matches!(extension(&e.path).as_str(), "m3u" | "cue" | "gdi"))
        .flat_map(|e| listed_discs(&e.path, &read_text(&e.path, 64 << 10).unwrap_or_default()))
        .collect();
    for e in entries {
        if e.is_dir || is_noise(&e.name, skip) { continue }
        // These say what they are, whatever folder they are in.
        if let Some(t) = wiiu::of(&e.path) {
            if t.rpx == e.path { out.extend(packaged(t, platforms, cfg)) }
            continue;
        }
        if !accepts(p, &e.path) || hidden.contains(&norm(&e.path)) { continue }
        let boot = p.id == "ps3" && e.name.eq_ignore_ascii_case("EBOOT.BIN");
        // Disc folders are named after the game: Name/PS3_GAME/USRDIR/EBOOT.BIN
        let named = if boot {
            e.path.ancestors().skip(1).filter_map(Path::file_name).find(|n| !n.eq_ignore_ascii_case("USRDIR") && !n.eq_ignore_ascii_case("PS3_GAME"))
        } else { e.path.file_stem() };
        out.push(rom(&e.path, clean_title(&named.map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), true), p, cfg));
    }
    Ok(())
}

/// Updates and DLC are not games.
fn packaged(t: wiiu::Title, platforms: &[Platform], cfg: &Config) -> Option<Found> {
    if t.extra.is_some() { return None }
    let runner = by_folder(platforms, if t.system == "wii" { "wii" } else { "wiiu" })?;
    let mut found = rom(&t.start, t.name, runner, cfg);
    found.source_key = t.rpx.to_string_lossy().into_owned();
    found.platform = by_folder(platforms, t.system)?.id.clone();
    Some(found)
}

pub(super) fn rom(path: &Path, title: String, p: &Platform, cfg: &Config) -> Found {
    // Without a configured emulator the file is left to whatever the system associates with it.
    let launch = platforms::launch_for(p, path, cfg).unwrap_or_else(|_| LaunchSpec {
        target: LaunchTarget::Shell(path.to_string_lossy().into_owned()), args: vec![], cwd: None, pre: None, post: None, track_dir: None, env: vec![] });
    Found { source: Source::Rom, source_key: path.to_string_lossy().into_owned(), title, platform: p.id.clone(), launch, install_dir: None }
}

/// Unpacked Wii U games say what they are, so they count wherever they lie: `dir` itself or up to `levels` folders below it.
fn wiiu_in(dir: &Path, levels: u32, platforms: &[Platform], cfg: &Config, out: &mut Vec<Found>) {
    if let Some(t) = wiiu::read(dir) {
        out.extend(packaged(t, platforms, cfg));
    } else if levels > 0 && let Ok((entries, _)) = walk(dir, 0, ROOT_ENTRIES) {
        for e in entries.iter().filter(|e| e.is_dir) { wiiu_in(&e.path, levels - 1, platforms, cfg, out) }
    }
}

pub(super) fn by_folder<'a>(platforms: &'a [Platform], name: &str) -> Option<&'a Platform> {
    platforms.iter().find(|p| p.id.eq_ignore_ascii_case(name))
        .or_else(|| platforms.iter().find(|p| p.folders.iter().any(|f| f.eq_ignore_ascii_case(name))))
}

fn roms(root: &WatchedRoot, skip: &[String], platforms: &[Platform], cfg: &Config) -> Result<Vec<Found>> {
    let mut out = vec![];
    if let Some(id) = &root.rule.platform {
        let Some(p) = by_folder(platforms, id) else { bail!("unknown platform {id}") };
        roms_in(&root.path, p, platforms, skip, cfg, &mut out)?;
    } else {
        let (entries, cut) = walk(&root.path, 0, ROOT_ENTRIES)?;
        ensure!(!cut, "too many items in {}", root.path.display());
        for e in entries.iter().filter(|e| e.is_dir) {
            // An error here fails the root, so games are not marked missing over an unreadable folder.
            if let Some(p) = by_folder(platforms, &e.name) { roms_in(&e.path, p, platforms, skip, cfg, &mut out)? }
            else { wiiu_in(&e.path, 1, platforms, cfg, &mut out) }
        }
        // The game folder itself was added.
        wiiu_in(&root.path, 0, platforms, cfg, &mut out);
    }
    Ok(out)
}

/// Err when the root itself cannot be read (unplugged SD card), so its games are not marked missing.
pub fn scan(root: &WatchedRoot, noise: &[String], platforms: &[Platform], cfg: &crate::config::Config) -> Result<Vec<Found>> {
    let skip: Vec<String> = noise.iter().chain(&root.rule.ignore).cloned().collect();
    match root.rule.mode {
        ScanMode::OneGamePerSubfolder => per_subfolder(root, &skip, platforms, cfg),
        ScanMode::Flat => flat(root, &skip),
        ScanMode::RomPlatform => roms(root, &skip, platforms, cfg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, rel: &str, bytes: usize) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![b'x'; bytes]).unwrap();
    }
    fn root(path: &Path, mode: ScanMode) -> WatchedRoot {
        WatchedRoot { id: 1, path: path.into(), rule: WatchRule { mode, platform: None, ignore: vec![], exe_override: Default::default() } }
    }
    fn run(r: &WatchedRoot, platforms: &[Platform]) -> Vec<Found> {
        let cfg = Config::default();
        scan(r, &cfg.noise, platforms, &cfg).unwrap()
    }

    #[test]
    fn titles() {
        for (raw, rom, want) in [("Portal 2", false, "Portal 2"), ("Some_Game_v1.2.3 [GOG]", false, "Some Game"), ("Hades (v1.38)", false, "Hades"),
            ("V8 Supercars", false, "V8 Supercars"), ("Celeste.Build.123.x64", false, "Celeste"), ("Zelda (USA) (Rev 1) [!]", true, "Zelda"),
            ("Resident Evil 4", false, "Resident Evil 4"), ("[x]", false, "[x]")] {
            assert_eq!(clean_title(raw, rom), want, "{raw}");
        }
    }

    #[test]
    fn unpacked_wii_u_games() {
        let t = tempfile::tempdir().unwrap();
        let game = |at: &str, id: &str, name: &str| {
            for f in ["code/main.rpx", "code/other.rpx", "code/lib.rpl", "content/deep/a/b/rom.nes", "meta/iconTex.tga"] { put(t.path(), &format!("{at}/{f}"), 9) }
            std::fs::write(t.path().join(at).join("code/cos.xml"), "<app><argstr type=\"string\">main.rpx -x</argstr></app>").unwrap();
            std::fs::write(t.path().join(at).join("meta/meta.xml"), format!("<menu><title_id type=\"hexBinary\" length=\"8\">{id}</title_id><longname_en type=\"string\" length=\"512\">{name}</longname_en></menu>")).unwrap();
        };
        game("roms/Zelda [0005]", "0005000010101D00", "The Legend\nof Zelda &amp; Link");
        game("roms/Zelda [Update]", "0005000E10101D00", "Update");
        game("roms/Zelda [DLC]", "0005000C10101D00", "DLC");
        game("wiiu/Kart", "000500001010EC00", "Kart");
        game("Party [Game]", "", "");
        put(t.path(), "project/code/main.rs", 5);
        let (all, _) = platforms::load(Path::new("/nonexistent"));
        let titles = |r: &WatchedRoot| { let mut v: Vec<_> = run(r, &all).into_iter().map(|f| { assert!(f.platform == "wiiu" && f.source_key.ends_with("main.rpx"), "{f:?}"); f.title }).collect(); v.sort(); v };
        assert_eq!(titles(&root(t.path(), ScanMode::RomPlatform)), ["Kart", "Party", "The Legend of Zelda & Link"]);
        assert_eq!(titles(&root(&t.path().join("roms"), ScanMode::OneGamePerSubfolder)), ["The Legend of Zelda & Link"]);
        assert_eq!(titles(&root(&t.path().join("wiiu/Kart"), ScanMode::RomPlatform)), ["Kart"]);
        let mut fixed = root(&t.path().join("roms"), ScanMode::RomPlatform);
        fixed.rule.platform = Some("wiiu".into());
        assert_eq!(titles(&fixed), ["The Legend of Zelda & Link"]);
    }

    #[test]
    fn virtual_console_games_keep_their_system() {
        let t = tempfile::tempdir().unwrap();
        for (name, rpx, files) in [
            ("N64", "VESSEL.rpx", &["content/rom/Unmfe0.443", "content/config/Unmfe0.443.ini"][..]), ("DS", "hachihachi_ntr.rpx", &["content/0010/rom.zip"]),
            ("GBA", "m2engage.rpx", &["content/alldata.psb.m"]), ("PCE", "pce.rpx", &["content/pceemu/pce.pkg"]), ("NES", "WUP-FAME.rpx", &["content/x.txt"]),
            ("SNES", "WUP-JBBE.rpx", &["content/x.txt"]), ("Wii", "frisbiiU.rpx", &["content/hif_000000.nfs", "content/hif_000001.nfs", "code/htk.bin"]),
            ("WiiU", "Game.rpx", &["content/rom/level.bin"]),
        ] {
            put(t.path(), &format!("all/{name}/code/{rpx}"), 1);
            for f in files { put(t.path(), &format!("all/{name}/{f}"), 1) }
        }
        let (all, _) = platforms::load(Path::new("/nonexistent"));
        let mut cfg = Config::default();
        for e in ["cemu", "dolphin", "retroarch"] { cfg.emulators.insert(e.into(), format!("/{e}.exe").into()); }
        let want = [("DS", "nds"), ("GBA", "gba"), ("N64", "n64"), ("NES", "nes"), ("PCE", "tg16"), ("SNES", "snes"), ("Wii", "wii"), ("WiiU", "wiiu")];
        // A system folder must not change the answer.
        for dir in ["all", "wiiu", "n64"] {
            if dir != "all" { std::fs::rename(t.path().join(if dir == "n64" { "wiiu" } else { "all" }), t.path().join(dir)).unwrap() }
            let mut got = scan(&root(t.path(), ScanMode::RomPlatform), &cfg.noise, &all, &cfg).unwrap();
            got.sort_by(|a, b| a.title.cmp(&b.title));
            assert_eq!(got.iter().map(|f| (f.title.as_str(), f.platform.as_str())).collect::<Vec<_>>(), want, "{dir}");
            for f in &got {
                let (exe, file) = if f.platform == "wii" { ("dolphin", "hif_000000.nfs") } else { ("cemu", ".rpx") };
                assert_eq!(f.launch.target, LaunchTarget::Exe(format!("/{exe}.exe").into()), "{}", f.title);
                assert!(f.launch.args.last().unwrap().ends_with(file) && f.source_key.ends_with(".rpx"), "{f:?}");
            }
        }
    }

    #[test]
    fn picks_main_exe_per_subfolder() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        put(r, "Hollow Knight/hollow_knight.exe", 100);
        put(r, "Hollow Knight/UnityCrashHandler64.exe", 3 << 20);
        put(r, "Hollow Knight/_CommonRedist/vc/big.exe", 9 << 20);
        put(r, "Stray/Stray.exe", 100);
        put(r, "Stray/Hk_project/Binaries/Win64/Stray-Win64-Shipping.exe", 5 << 20);
        put(r, "Stray/Engine/Binaries/Win64/CrashReportClient.exe", 100);
        put(r, "Only Redist/redist/thing.exe", 100);
        put(r, "Picked/a.exe", 100);
        put(r, "Picked/sub/b.exe", 100);
        put(r, "loose.exe", 100);
        let mut w = root(r, ScanMode::OneGamePerSubfolder);
        w.rule.exe_override.insert("Picked".into(), "sub/b.exe".into());
        let got = run(&w, &[]);
        let exe = |t: &str| got.iter().find(|f| f.title == t).unwrap().launch.target.clone();
        assert_eq!(got.len(), 3);
        assert_eq!(exe("Hollow Knight"), LaunchTarget::Exe(r.join("Hollow Knight/hollow_knight.exe")));
        assert_eq!(exe("Stray"), LaunchTarget::Exe(r.join("Stray/Stray.exe")));
        assert_eq!(exe("Picked"), LaunchTarget::Exe(r.join("Picked/sub/b.exe")));
        let stray = got.iter().find(|f| f.title == "Stray").unwrap();
        assert_eq!(stray.launch.track_dir, Some(r.join("Stray/Hk_project/Binaries/Win64")));
        assert_eq!(stray.source_key, r.join("Stray").to_string_lossy());
        assert!(inside(&r.join("Picked"), Path::new("../loose.exe")).is_none());
        assert!(scan(&root(&r.join("gone"), ScanMode::Flat), &[], &[], &Config::default()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn flat_and_links() {
        let t = tempfile::tempdir().unwrap();
        for f in ["A_Game.exe", "B.lnk", "C.url", "D.bat", "unins000.exe", "readme.txt", "sub/e.exe"] { put(t.path(), f, 1) }
        std::os::unix::fs::symlink(t.path().join("A_Game.exe"), t.path().join("link.exe")).unwrap();
        let got = run(&root(t.path(), ScanMode::Flat), &[]);
        assert_eq!(got.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), ["A Game", "B", "C", "D"]);
        assert!(matches!(got[1].launch.target, LaunchTarget::Shell(_)));
    }

    #[test]
    fn roms_by_folder() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        for f in ["PS1/FF (Disc 1).bin", "PS1/FF (Disc 2).chd", "PS1/notes.txt", "PS1/Solo (USA).bin", "ps3/Demon Game/PS3_GAME/USRDIR/EBOOT.BIN",
            "ps3/Demon Game/PS3_GAME/USRDIR/data.bin", "unknown/x.bin"] { put(r, f, 1) }
        std::fs::write(r.join("PS1/FF (Disc 1).cue"), "FILE \"FF (Disc 1).bin\" BINARY\n").unwrap();
        std::fs::write(r.join("PS1/FF.m3u"), "# discs\nFF (Disc 1).cue\nFF (Disc 2).chd\n").unwrap();
        let (platforms, errors) = platforms::load(Path::new("/nonexistent"));
        assert!(errors.is_empty());
        let mut got: Vec<_> = run(&root(r, ScanMode::RomPlatform), &platforms).into_iter().map(|f| (f.platform, f.title)).collect();
        got.sort();
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(got, [s("ps3", "Demon Game"), s("psx", "FF"), s("psx", "Solo")]);
    }
}
