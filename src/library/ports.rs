//! Finds native ports ("recomps") of a console game, and installs them from their developer's GitHub release.
//! The list comes from recomplauncher.com. Setup follows the open `recomplauncher.json` format that many ports ship:
//! https://github.com/elripalda/RecompLauncher/blob/main/docs/DEVELOPERS.md. Game files always come from the user.
use super::{archive, downloads::{self, Kind, Places, Program}, recomp, watched::{extension, inside}};
use crate::{model::Game, model::LaunchTarget, scrape::{THRESHOLD, normalise, similarity}, update};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

const CATALOGUE: &str = "https://recomplauncher.com/pc-catalog-web.json";
const DAY: Duration = Duration::from_secs(24 * 3600);
const MAX_SIZE: u64 = 8 << 30;
const MAX_SHOWN: usize = 30;
/// Fake "recomp" downloads exist, and hardly any of them collect stars.
const MIN_STARS: u32 = 20;
/// Written into the folder of a port that Chrysalis installed.
const RECORD: &str = "chrysalis.json";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Origin { /// From our own list, checked by hand.
    Known, /// On recomplauncher.com, which keeps a list of ports.
    Listed, /// A GitHub search result with this many stars.
    Search(u32) }

/// A project that may replace a console game with a native program.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub title: String,
    /// The original game.
    pub game: String,
    /// "owner/name" on GitHub
    pub repo: String,
    pub origin: Origin,
    /// Id (one of ours where there is one) and name.
    pub platform: Option<(String, String)>,
    /// Release to install. None for the newest.
    pub tag: Option<String>,
    pub size: String,
    /// What a player has to know.
    pub note: String,
}
impl Project { pub fn url(&self) -> String { format!("https://github.com/{}", self.repo) } }

#[derive(Deserialize)]
struct Listed {
    name: String,
    game: String,
    origin: String,
    repo: String,
    #[serde(default)] tag: Option<String>,
    #[serde(default)] size: String,
    #[serde(default)] systems: Vec<String>,
    #[serde(default)] player_note: String,
    #[serde(default)] downloads: u64,
    /// Only set for projects outside GitHub.
    #[serde(default)] host: Option<String>,
}

fn is_repo(s: &str) -> bool { s.split('/').count() == 2 && s.split('/').all(|p| !p.is_empty() && !p.starts_with('.')) && s.chars().all(|c| c.is_ascii_alphanumeric() || "/-_.".contains(c)) }
fn is_tag(s: &str) -> bool { !s.is_empty() && !s.contains("..") && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+/".contains(c)) }

/// The catalogue, at most a day old. An older copy is better than none.
fn catalogue(dir: &Path) -> Result<serde_json::Value> {
    let file = dir.join("recomps.json");
    let read = || -> Result<serde_json::Value> { Ok(serde_json::from_slice(&fs::read(&file)?)?) };
    if fs::metadata(&file).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < DAY)) && let Ok(v) = read() { return Ok(v) }
    let fetch = || -> Result<serde_json::Value> {
        let part = file.with_extension("part");
        update::download(CATALOGUE, &part, None, 64 << 20)?;
        let v = serde_json::from_slice(&fs::read(&part)?).context("The list of recomps is damaged")?;
        fs::rename(&part, &file)?;
        Ok(v)
    };
    fetch().or_else(|e| { log::warn!("recomp list: {e:#}"); read().map_err(|_| e) })
}

/// Ports of `game` for Windows. Ours come with the same details if they are in the catalogue.
fn listed(game: &str, list: &serde_json::Value) -> Vec<(u64, Project)> {
    let names: BTreeMap<&str, &str> = list["origins"].as_array().into_iter().flatten().filter_map(|o| Some((o["id"].as_str()?, o["name"].as_str()?))).collect();
    let known = recomp::known(game);
    let mut out: Vec<(u64, Project)> = vec![];
    for a in list["apps"].as_array().into_iter().flatten().filter_map(|a| Listed::deserialize(a).ok()) {
        let ours = known.iter().any(|(_, r)| r.eq_ignore_ascii_case(&a.repo));
        if a.host.is_some() || !a.systems.iter().any(|s| s == "windows") || !is_repo(&a.repo) || !(ours || similarity(game, &a.game) >= THRESHOLD) { continue }
        if out.iter().any(|(_, p)| p.repo.eq_ignore_ascii_case(&a.repo)) { continue }
        let id = match a.origin.as_str() { "x360" => "xbox360", "ps1" => "psx", "ds" => "nds", "3ds" => "n3ds", "dc" => "dreamcast", "vita" => "psvita", "s32x" => "sega32x", "gg" => "gamegear", "pce" => "tg16", other => other };
        let name = names.get(a.origin.as_str()).copied().unwrap_or("Other");
        out.push((a.downloads, Project { title: a.name, game: a.game, repo: a.repo, origin: if ours { Origin::Known } else { Origin::Listed }, platform: Some((id.into(), name.into())),
            tag: a.tag.filter(|t| is_tag(t)), size: a.size, note: a.player_note }));
    }
    for (title, repo) in known {
        if !out.iter().any(|(_, p)| p.repo.eq_ignore_ascii_case(&repo)) {
            out.push((0, Project { title, game: game.into(), repo, origin: Origin::Known, platform: None, tag: None, size: String::new(), note: String::new() }));
        }
    }
    out
}

/// Ports of the game's own system first, then by system. Inside a system: ours, then the most downloaded.
fn sort(mut v: Vec<(u64, Project)>, platform: &str) -> Vec<Project> {
    v.sort_by_cached_key(|(downloads, p)| {
        let (id, name) = p.platform.clone().unwrap_or_default();
        (id != platform, name.is_empty(), name, p.origin != Origin::Known, std::cmp::Reverse(*downloads), p.title.clone())
    });
    v.into_iter().map(|(_, p)| p).take(MAX_SHOWN).collect()
}

/// The catalogue and our own list first, then a GitHub search. `dir` keeps the catalogue.
pub fn find(game: &str, platform: &str, dir: &Path) -> Result<Vec<Project>> {
    let list = catalogue(dir).unwrap_or_default();
    let found = listed(game, &list);
    if !found.is_empty() { return Ok(sort(found, platform)) }
    let mut r = crate::scrape::agent().get("https://api.github.com/search/repositories").query("q", format!("{} recomp in:name,description", normalise(game)))
        .query("sort", "stars").query("per_page", "30").header("Accept", "application/vnd.github+json").call().context("GitHub could not be reached")?;
    ensure!(r.status().is_success(), "GitHub answered {}", r.status());
    Ok(matching(game, &r.body_mut().with_config().limit(4 << 20).read_json()?))
}

fn matching(game: &str, answer: &serde_json::Value) -> Vec<Project> {
    let squash = |s: &str| normalise(s).replace(' ', "");
    let want = squash(game);
    if want.is_empty() { return vec![] }
    answer["items"].as_array().into_iter().flatten().filter_map(|i| {
        let (repo, name) = (i["full_name"].as_str()?, i["name"].as_str()?);
        let stars = i["stargazers_count"].as_u64()? as u32;
        let about = i["description"].as_str().unwrap_or_default();
        (is_repo(repo) && stars >= MIN_STARS && (squash(name).contains(&want) || squash(about).contains(&want)))
            .then(|| Project { title: name.into(), game: game.into(), repo: repo.into(), origin: Origin::Search(stars), platform: None, tag: None, size: String::new(), note: String::new() })
    }).take(8).collect()
}

/// The release file with the Windows program: an archive, or a program that is not an installer.
fn pick<'a>(names: &[&'a str]) -> Option<&'a str> {
    // Words are between - _ . and spaces.
    let words = |n: &str| n.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).map(str::to_owned).collect::<Vec<_>>();
    let all: Vec<Vec<String>> = names.iter().map(|n| words(n)).collect();
    // A word in every file belongs to the game's name.
    let marks = |w: &[String], list: &[&str]| w.iter().any(|w| list.contains(&w.as_str()) && !(all.len() > 1 && all.iter().all(|a| a.contains(w))));
    const OTHER: &[&str] = &["linux", "macos", "mac", "osx", "darwin", "android", "ios", "switch", "wiiu", "vita", "steamdeck", "appimage", "flatpak", "web", "wasm", "arm64", "aarch64", "arm", "x86", "win32", "i686",
        "debug", "symbols", "pdb", "pdbs", "source", "src", "sdk", "server", "dedicated", "relay", "tool", "tools", "patcher", "extractor", "converter", "dumper", "packer", "shader", "shaders", "translator", "compiler", "config",
        "setup", "installer", "install"];
    names.iter().zip(&all).filter(|(n, w)| matches!(extension(Path::new(n)).as_str(), "zip" | "7z" | "rar" | "exe") && !marks(w, OTHER) && !n.to_lowercase().contains("installer"))
        .max_by_key(|(n, w)| {
            let windows = w.iter().any(|w| matches!(w.as_str(), "windows" | "win64" | "win" | "win10" | "pc"));
            let test = marks(w, &["playtest", "beta", "alpha", "test", "nightly"]);
            (windows, !test, w.iter().any(|w| matches!(w.as_str(), "x64" | "amd64" | "64")), extension(Path::new(n)) != "exe", std::cmp::Reverse(n.len()))
        }).map(|(n, _)| *n)
}

/// What Chrysalis knows about a port it installed.
#[derive(Deserialize, Serialize)]
pub struct Installed {
    pub title: String,
    /// The original game, for artwork.
    pub game: String,
    /// The user's files, by the name the port has for them.
    #[serde(default)] inputs: BTreeMap<String, PathBuf>,
}

pub struct Start { pub exe: PathBuf, pub args: Vec<String>, pub env: Vec<(String, String)> }

impl Installed {
    pub fn read(dir: &Path) -> Option<Self> { serde_json::from_str(&super::read_text(&dir.join(RECORD), 64 << 10).ok()?).ok() }

    /// None if the port does not say what to start.
    pub fn start(&self, dir: &Path) -> Option<Start> {
        let m = Manifest::read(dir)?;
        let s = m.start.as_ref()?;
        let exe = program(dir, &s.program)?;
        let full = m.wants().all(|i| self.inputs.contains_key(&i.id)).then(|| self.fill(dir, s).ok()).flatten();
        let (args, env) = full.unwrap_or_default();
        Some(Start { exe, args, env })
    }

    /// Arguments and environment with every path filled in. What needs an optional file the user does not have is left out.
    fn fill(&self, dir: &Path, s: &Step) -> Result<(Vec<String>, Vec<(String, String)>)> {
        let data = dir.join("recompdata");
        let known = |key: &str| -> Option<String> {
            let folder = |name: &str| std::env::var(name).ok();
            Some(match key {
                "install" => dir.to_string_lossy().into_owned(),
                "data" => data.to_string_lossy().into_owned(),
                "pad" => "xbox".into(),
                "home" => std::env::home_dir()?.to_string_lossy().into_owned(),
                "documents" => std::env::home_dir()?.join("Documents").to_string_lossy().into_owned(),
                "local" => folder("LOCALAPPDATA")?,
                "config" | "appdata" => folder("APPDATA")?,
                _ => self.inputs.get(key.strip_prefix("input:")?)?.to_string_lossy().into_owned(),
            })
        };
        let args = s.args.iter().filter_map(|a| substitute(a, &known)).collect();
        let mut env: Vec<(String, String)> = [("RECOMPLAUNCHER", "1".into()), ("RECOMPLAUNCHER_MODE", "bigpicture".into()), ("RECOMPLAUNCHER_PAD", "xbox".into()), ("RECOMPLAUNCHER_DATA", data.to_string_lossy().into_owned())]
            .map(|(k, v)| (k.to_owned(), v)).into();
        for (k, v) in &s.env {
            ensure!(!k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !["PATH", "PATHEXT", "COMSPEC", "SYSTEMROOT"].contains(&k.to_uppercase().as_str()), "it sets {k}");
            if let Some(v) = substitute(v, &known) { env.push((k.clone(), v)) }
        }
        Ok((args, env))
    }
}

/// None if something in braces is unknown.
fn substitute(s: &str, known: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let (mut out, mut rest) = (String::new(), s);
    while let Some((before, after)) = rest.split_once('{') {
        let (key, tail) = after.split_once('}')?;
        out.push_str(before);
        out.push_str(&known(key)?);
        rest = tail;
    }
    Some(out + rest)
}

/// The parts of `recomplauncher.json` that are needed to set a port up and start it.
#[derive(Deserialize)]
struct Manifest {
    #[serde(default)] inputs: Vec<Input>,
    start: Option<Step>,
    prepare: Option<Step>,
}
#[derive(Deserialize)]
struct Step {
    #[serde(default)] program: Vec<String>,
    #[serde(default)] args: Vec<String>,
    #[serde(default)] env: BTreeMap<String, String>,
    #[serde(default)] done: Vec<String>,
}
#[derive(Deserialize)]
struct Input {
    id: String,
    #[serde(default)] label: String,
    #[serde(default)] role: Option<String>,
    #[serde(default)] optional: bool,
    #[serde(default)] formats: Vec<Format>,
    #[serde(default)] check: Option<Check>,
}
#[derive(Deserialize)]
struct Format { #[serde(rename = "type")] kind: String, #[serde(default)] extensions: Vec<String>, #[serde(default)] requires: Vec<String> }
#[derive(Default, Deserialize)]
struct Check { #[serde(default)] ids: Vec<String>, #[serde(default)] n64_id: Option<String> }

impl Manifest {
    fn read(dir: &Path) -> Option<Self> {
        let text = super::read_text(&dir.join("recomplauncher.json"), 256 << 10).ok()?;
        serde_json::from_str(&text).map_err(|e| log::warn!("{}: recomplauncher.json: {e}", dir.display())).ok()
    }
    /// Files the user has to bring.
    fn wants(&self) -> impl Iterator<Item = &Input> { self.inputs.iter().filter(|i| !i.optional) }
}

impl Input {
    /// Why `rom` can't be this input.
    fn refuse(&self, rom: &Path, platform: &str) -> Option<String> {
        let ext = extension(rom);
        let fits = |f: &&Format| f.kind == "file" && f.requires.is_empty() && if f.extensions.is_empty() { !archive::is_archive(rom) } else { f.extensions.iter().any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(&ext)) };
        if self.role.as_deref().is_some_and(|r| r != "game") || !(self.formats.is_empty() || self.formats.iter().any(|f| fits(&f))) { return Some(format!("it needs {}", self.wish())) }
        let (check, id) = (self.check.as_ref()?, game_id(rom, platform)?);
        let plain = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase();
        let wrong = !check.ids.is_empty() && !check.ids.iter().any(|w| { let w = plain(w); !w.is_empty() && id.starts_with(&w) })
            || check.n64_id.as_ref().is_some_and(|w| id.get(1..3) != Some(&plain(w)));
        wrong.then(|| format!("your copy is another version ({id}). It needs {}", self.wish()))
    }
    fn wish(&self) -> String { let l: String = self.label.chars().filter(|c| !c.is_control()).take(120).collect(); if l.is_empty() { "a file of your own".into() } else { l } }
}

/// The code a console knows the game by. None where it is not at a fixed place.
fn game_id(rom: &Path, platform: &str) -> Option<String> {
    let (at, len) = match (platform, extension(rom).as_str()) { ("n64", _) => (0x3B, 4), ("nds", "nds") => (0x0C, 4), ("gba", "gba") => (0xAC, 4), ("gc" | "wii", "iso" | "gcm") => (0, 6), _ => return None };
    let mut b = vec![];
    fs::File::open(rom).ok()?.take(0x100).read_to_end(&mut b).ok()?;
    if platform == "n64" && !b.starts_with(&[0x80, 0x37, 0x12, 0x40]) { return None }
    let id = b.get(at..at + len)?;
    id.iter().all(u8::is_ascii_alphanumeric).then(|| String::from_utf8_lossy(id).to_uppercase())
}

/// The first of `list` that is in the folder and that Windows can start.
fn program(dir: &Path, list: &[String]) -> Option<PathBuf> { list.iter().filter(|p| p.to_lowercase().ends_with(".exe")).find_map(|p| inside(dir, Path::new(p))) }

/// The file an emulator would open for `g`.
pub fn rom_of(g: &Game) -> PathBuf {
    let opened = match &g.launch.target { LaunchTarget::Shell(s) => Some(s), _ => g.launch.args.last() }.map(PathBuf::from).filter(|p| p.is_file());
    opened.unwrap_or_else(|| PathBuf::from(&g.source_key))
}

/// Downloads a port into `ports` and prepares it with the user's own `rom`. Returns what is left for the user to do.
pub fn install(p: &Project, rom: Option<(&Path, &str)>, ports: &Path, say: &dyn Fn(String)) -> Result<Option<String>> {
    let program = Program { from: PathBuf::new(), name: downloads::folder_name(&p.title), kind: Kind::Port, take: true, note: None };
    let places = Places { ports: ports.into(), ..Default::default() };
    let to = downloads::dir_for(&places, &program);
    ensure!(!program.name.is_empty() && !to.exists(), "{} is already there", to.display());
    say(format!("Looking for {}", p.title));
    let tag = match &p.tag { Some(t) => t.clone(), None => update::latest(&p.repo)?.context("It has no release yet")? };
    let files = update::assets(&p.repo, &tag)?;
    let name = pick(&files.iter().map(|a| a.name.as_str()).collect::<Vec<_>>()).context("It has no Windows download that Chrysalis can unpack. Look on its GitHub page")?;
    let file = files.iter().find(|a| a.name == name).context("no file")?;
    ensure!(!name.contains(['/', '\\', ':']), "It has an unexpected download");
    fs::create_dir_all(ports).with_context(|| format!("create {}", ports.display()))?;
    let part = archive::Staging::new(ports, "download")?;
    let from = part.0.join(name);
    say(format!("Downloading {}{}", p.title, if p.size.is_empty() { String::new() } else { format!(" ({})", p.size) }));
    update::download(&file.url, &from, file.sha256.as_deref(), MAX_SIZE)?;
    say(format!("Unpacking {}", p.title));
    downloads::place(&Program { from, ..program }, &places)?;
    let mut own = Installed { title: p.title.clone(), game: p.game.clone(), inputs: BTreeMap::new() };
    let left = match set_up(&to, &mut own, rom, say) {
        Ok(()) => None,
        Err(e) => { log::warn!("{} is not set up: {e:#}", p.title); own.inputs.clear(); Some(format!("{e}")) }
    };
    fs::write(to.join(RECORD), serde_json::to_string_pretty(&own)?)?;
    Ok(left)
}

fn set_up(dir: &Path, own: &mut Installed, rom: Option<(&Path, &str)>, say: &dyn Fn(String)) -> Result<()> {
    let Some(m) = Manifest::read(dir) else { bail!("it asks for your copy of the game itself, if it needs one") };
    let wants: Vec<&Input> = m.wants().collect();
    match (&wants[..], rom) {
        ([], _) => {}
        ([one], Some((rom, platform))) => {
            if let Some(why) = one.refuse(rom, platform) { bail!(why) }
            own.inputs.insert(one.id.clone(), rom.into());
        }
        (all, _) => bail!("it needs {}", all.iter().map(|i| i.wish()).collect::<Vec<_>>().join(", ")),
    }
    let Some(step) = &m.prepare else { return Ok(()) };
    fs::create_dir_all(dir.join("recompdata"))?;
    let (args, env) = own.fill(dir, step)?;
    let exe = program(dir, &step.program).context("its setup program is missing")?;
    say(format!("Setting up {}", own.title));
    run(archive::quiet(&exe).args(args).envs(env).current_dir(dir), &|text| say(format!("{}: {text}", own.title)))?;
    let empty = Installed { title: String::new(), game: String::new(), inputs: own.inputs.clone() };
    let done = empty.fill(dir, &Step { program: vec![], args: step.done.clone(), env: BTreeMap::new(), done: vec![] })?.0;
    ensure!(done.iter().all(|f| Path::new(f).exists()), "its setup ended without the files it should make");
    Ok(())
}

/// Runs a port's setup step. It has no time limit, but has to print something every hour.
fn run(c: &mut std::process::Command, progress: &dyn Fn(&str)) -> Result<()> {
    let (out, into) = std::io::pipe()?;
    let mut child = c.stdin(std::process::Stdio::null()).stdout(into.try_clone()?).stderr(into).spawn().context("its setup could not be started")?;
    // The command keeps its ends of the pipe open, which would hide the end of the output.
    c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let (send, lines) = channel();
    std::thread::spawn(move || for l in BufReader::new(out).split(b'\n').map_while(Result::ok) { if send.send(String::from_utf8_lossy(&l).trim().to_owned()).is_err() { break } });
    let mut last = String::new();
    loop {
        match lines.recv_timeout(Duration::from_secs(3600)) {
            Ok(l) => match l.strip_prefix("progress ") {
                Some(p) => if let Some((_, text)) = p.split_once(' ') { progress(text) },
                None => if !l.is_empty() { log::info!("setup: {l}"); last = l.chars().take(200).collect() },
            },
            Err(RecvTimeoutError::Timeout) => { let _ = child.kill(); let _ = child.wait(); bail!("its setup got stuck") }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let end = child.wait()?;
    ensure!(end.success(), "its setup stopped: {}", if last.is_empty() { end.to_string() } else { last });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> serde_json::Value {
        let app = |name: &str, game: &str, origin: &str, repo: &str, downloads: u32| serde_json::json!({"name": name, "game": game, "origin": origin, "repo": repo, "tag": "v1", "size": "9 MB", "systems": ["windows"], "downloads": downloads});
        let mut apps = vec![app("Zelda 64: Recompiled", "The Legend of Zelda: Majora's Mask", "n64", "Zelda64Recomp/Zelda64Recomp", 5), app("MM 3D", "The Legend of Zelda: Majora's Mask", "3ds", "a/mm3d", 900),
            app("Popular", "The Legend of Zelda: Majora's Mask", "n64", "a/popular", 800), app("Quiet", "The Legend of Zelda: Majora's Mask", "n64", "a/quiet", 1), app("Evil", "The Legend of Zelda: Majora's Mask", "n64", "../evil", 1),
            app("Other game", "Super Mario 64", "n64", "a/sm64", 1)];
        apps.push(serde_json::json!({"name": "broken"}));
        for (key, value) in [("host", serde_json::json!("gitlab")), ("systems", serde_json::json!(["linux"]))] { let mut a = app("No", "The Legend of Zelda: Majora's Mask", "n64", "a/no", 1); a[key] = value; apps.push(a) }
        serde_json::json!({"apps": apps, "origins": [{"id": "n64", "name": "Nintendo 64"}, {"id": "3ds", "name": "Nintendo 3DS"}]})
    }

    #[test]
    fn sorted_by_platform() {
        let find = |platform: &str| sort(listed("Legend of Zelda, The - Majora's Mask (USA)", &list()), platform).into_iter().map(|p| p.repo).collect::<Vec<_>>();
        let n64 = ["Zelda64Recomp/Zelda64Recomp", "a/popular", "a/quiet"];
        // 2 Ship 2 Harkinian is only in our own list here, so its system is unknown.
        assert_eq!(find("n64"), [&n64[..], &["a/mm3d", "2ship2harkinian/2ship2harkinian"]].concat());
        assert_eq!(find("n3ds"), [&["a/mm3d"][..], &n64, &["2ship2harkinian/2ship2harkinian"]].concat());
        assert!(listed("Kirby 64: The Crystal Shards", &list()).is_empty());
        assert_eq!(listed("Sonic Unleashed", &serde_json::Value::Null)[0].1.repo, "hedge-dev/UnleashedRecomp");
    }

    #[test]
    fn github_results_are_filtered() {
        let answer = serde_json::json!({"items": [
            {"full_name": "a/KirbySuperStarRecomp", "name": "KirbySuperStarRecomp", "stargazers_count": 90, "description": null},
            {"full_name": "b/fake", "name": "Kirby Super Star", "stargazers_count": 3, "description": "download now"},
            {"full_name": "c/other", "name": "other", "stargazers_count": 900, "description": "Some recomp"},
            {"full_name": "../../evil", "name": "Kirby Super Star", "stargazers_count": 900, "description": ""}]});
        assert_eq!(matching("Kirby Super Star", &answer).into_iter().map(|p| p.repo).collect::<Vec<_>>(), ["a/KirbySuperStarRecomp"]);
    }

    #[test]
    fn picks_the_windows_file() {
        for (want, names) in [
            (Some("Shader-Quest-1.0-windows-x64.zip"), &["Shader-Quest-1.0-windows-x64.zip", "Shader-Quest-1.0-linux-x64.tar.gz"][..]),
            (Some("Game.zip"), &["Game.zip", "engine-sdk-windows-x64.zip"]),
            (Some("Game-1.1-win64.zip"), &["Game-1.1-win64-PDBs.7z", "Game-1.1-win64-tools.zip", "Game-1.1-win64.zip", "Game-1.1-source.zip"]),
            (Some("Game-0.5-pc.zip"), &["Game-0.5-pc.zip", "Game-0.5-switch.zip", "Game-0.5-android-arm64.apk"]),
            (Some("G-1.3-windows-x64.zip"), &["G-1.3-windows-x64.msi", "G-1.3-windows-x64.zip", "G-1.3-windows-x64-setup.exe"]),
            (Some("G-v1-windows-x64.zip"), &["G-v1-playtest-windows-x64.zip", "G-v1-windows-x64.zip"]),
            (Some("SoH-Win64.zip"), &["SoH-Linux.zip", "SoH-Mac.zip", "SoH-Win64.zip"]),
            (Some("game.exe"), &["game.exe", "SHA256SUMS"]),
            (None, &["Game-Setup.exe", "Game-linux.zip", "GameInstaller.exe"]),
            (None, &[]),
        ] { assert_eq!(pick(names), want, "{names:?}") }
    }

    #[test]
    fn setup_uses_the_right_copy() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("Port");
        fs::create_dir(&d).unwrap();
        let put = |json: &str| fs::write(d.join("recomplauncher.json"), json).unwrap();
        let rom = t.path().join("game.z64");
        let mut b = vec![0u8; 0x1000];
        b[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        b[0x3B..0x3F].copy_from_slice(b"NSME");
        fs::write(&rom, &b).unwrap();
        for f in ["port.exe", "../outside.exe"] { fs::write(d.join(f), "#!/bin/sh\necho progress 0.5 Half\nmkdir -p \"$RECOMPLAUNCHER_DATA\"\necho \"$2\" > recompdata/made\nexit ${FAIL:-0}\n").unwrap() }
        #[cfg(unix)]
        std::process::Command::new("chmod").arg("+x").arg(d.join("port.exe")).status().unwrap();
        let mut own = Installed { title: "Port".into(), game: "Super Mario 64".into(), inputs: BTreeMap::new() };
        let mut setup = |rom: Option<(&Path, &str)>| { own.inputs.clear(); let r = set_up(&d, &mut own, rom, &|_| {}).map_err(|e| e.to_string()); fs::write(d.join(RECORD), serde_json::to_string(&own).unwrap()).unwrap(); r };
        let start = || { let s = Installed::read(&d).unwrap().start(&d).unwrap(); assert_eq!(s.exe, d.join("port.exe")); s };
        assert!(setup(None).unwrap_err().contains("asks for your copy"));

        let input = |check: &str| format!(r#""inputs": [{{"id": "game", "label": "The USA ROM", "formats": [{{"type": "file", "extensions": ["z64"]}}], "check": {check}}}, {{"id": "dlc", "role": "dlc", "optional": true}}],
            "start": {{"program": ["../outside.exe", "Port.AppImage", "port.exe"], "args": ["--rom={{input:game}}", "--dlc={{input:dlc}}", "-f"], "env": {{"HERE": "{{data}}/x"}}}}"#);
        put(&format!("{{{}}}", input(r#"{"ids": ["NSM"]}"#)));
        assert_eq!(setup(Some((&rom, "n64"))), Ok(()));
        let s = start();
        assert_eq!(s.args, [format!("--rom={}", rom.display()), "-f".into()]);
        assert!(s.env.iter().any(|(k, v)| k == "HERE" && v.ends_with("recompdata/x")) && s.env.iter().any(|e| e.0 == "RECOMPLAUNCHER_DATA"));
        assert_eq!(setup(None).unwrap_err(), "it needs The USA ROM");
        assert!(start().args.is_empty(), "without the copy it starts plainly");
        put(&format!("{{{}}}", input(r#"{"ids": ["NZSE"]}"#)));
        assert!(setup(Some((&rom, "n64"))).unwrap_err().contains("another version (NSME)"));
        let zip = t.path().join("game.zip");
        fs::write(&zip, "x").unwrap();
        assert_eq!(setup(Some((&zip, "n64"))).unwrap_err(), "it needs The USA ROM");

        #[cfg(unix)]
        for (env, want) in [("0", Ok(())), ("3", Err(()))] {
            put(&format!(r#"{{{}, "prepare": {{"program": ["port.exe"], "args": ["--from", "{{input:game}}"], "env": {{"FAIL": "{env}"}}, "done": ["{{data}}/made"]}}}}"#, input("{}")));
            assert_eq!(setup(Some((&rom, "n64"))).map_err(drop), want);
            assert_eq!(fs::read_to_string(d.join("recompdata/made")).unwrap().trim(), rom.to_string_lossy());
        }
        put(&format!(r#"{{{}, "prepare": {{"program": ["port.exe"], "env": {{"Path": "x"}}}}}}"#, input("{}")));
        assert!(setup(Some((&rom, "n64"))).unwrap_err().contains("sets Path"));
    }

    #[test]
    #[ignore = "downloads two ports"]
    fn live() {
        let t = tempfile::tempdir().unwrap();
        for (game, platform) in [("Banjo-Kazooie", "n64"), ("Wario Land: Shake It!", "wii"), ("Army of Two", "xbox360"), ("Zzyzx Nonexistent Quest", "nes")] {
            let v = find(game, platform, t.path()).unwrap();
            println!("{game}:");
            for p in &v { println!("  {:?} {} {} {:?} {}", p.origin, p.title, p.repo, p.platform, p.size) }
            assert_eq!(v.is_empty(), platform == "nes");
            assert!(v.iter().take(1).all(|p| p.platform.as_ref().is_none_or(|x| x.0 == platform)));
        }
        for (game, platform) in [("Banjo-Kazooie", "n64"), ("The Legend of Zelda: Majora's Mask", "n64")] {
            let p = find(game, platform, t.path()).unwrap().remove(0);
            let left = install(&p, None, &t.path().join("Ports"), &|s| println!("{s}")).unwrap();
            let dir = t.path().join("Ports").join(downloads::folder_name(&p.title));
            println!("{} left: {left:?} files: {:?}", p.title, fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>());
            assert!(install(&p, None, &t.path().join("Ports"), &|_| {}).is_err(), "never twice");
        }
    }
}
