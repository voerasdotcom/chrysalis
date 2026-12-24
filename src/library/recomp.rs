//! Fingerprints for native recompilations, decompilations and engine ports.
//!
//! `recomp_db.json` holds one line per known port. Unknown ports are recognised by the files their toolchains always ship.
use crate::scrape::{THRESHOLD, normalise, similarity};
use anyhow::{Context, Result, ensure};
use super::xbox::unescape;
use regex::Regex;
use serde::Deserialize;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// Clean title for display and scraping, e.g. "Ship of Harkinian".
    pub title: String,
    /// Title to search artwork for when the port itself has none, e.g. "The Legend of Zelda: Ocarina of Time".
    pub art_title: Option<String>,
    pub exe: PathBuf,
    /// 0..=100. Callers accept 60 and up.
    pub confidence: u8,
}

const ACCEPT: u8 = 60;
// shortcut: files past this many in one folder are not seen, raise it if a real port folder is ever larger
const MAX_ENTRIES: usize = 4096;
const MAX_PE_READS: usize = 8;
const MAX_MANIFEST: u64 = 256 * 1024;

#[derive(Default, Deserialize)]
struct Db {
    /// Doom-engine game data: file name to game.
    iwads: std::collections::BTreeMap<String, String>,
    ports: Vec<Port>,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
#[derive(Default)]
struct Port {
    title: String,
    art: Option<String>,
    /// "owner/name" on GitHub, checked by hand.
    repo: Option<String>,
    /// Best one to launch first. `*` and `?` globs.
    exe: Vec<String>,
    /// The exe name alone proves nothing, because another program could carry it.
    weak: bool,
    /// Files or folders shipped or created beside the exe.
    files: Vec<String>,
    folder: Vec<String>,
    /// PE ProductName.
    product: Vec<String>,
    /// What an engine that runs several games has installed.
    games: Vec<Game>,
    iwads: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Game {
    path: Option<String>,
    folder: Option<String>,
    art: String,
}

static DB: LazyLock<Db> = LazyLock::new(|| {
    let mut db: Db = serde_json::from_str(include_str!("recomp_db.json")).unwrap_or_default();
    for p in &mut db.ports {
        for s in p.exe.iter_mut().chain(&mut p.files).chain(&mut p.folder).chain(&mut p.product) {
            *s = s.to_lowercase();
        }
    }
    db
});

/// Look at one directory (not recursive beyond what a fingerprint needs). Never returns a confidence below 60.
///
/// One hit per directory: an engine that runs several games is reported as the engine, and `art_title` names the game only
/// when exactly one is installed.
pub fn identify(dir: &Path) -> Option<Hit> {
    identify_depth(dir, 2)
}

/// Title of a known port, from file names alone. Only for names no other program would carry.
pub fn title_of_exe(names: impl Iterator<Item = String>) -> Option<&'static str> {
    let names: Vec<String> = names.map(|n| n.to_lowercase()).collect();
    DB.ports.iter().filter(|p| !p.weak).find(|p| p.exe.iter().any(|g| names.iter().any(|n| glob_match(g, n)))).map(|p| p.title.as_str())
}

/// Art title for a canonical port title.
pub fn art_title(title: &str) -> Option<&'static str> {
    DB.ports.iter().find(|p| p.title.eq_ignore_ascii_case(title))?.art.as_deref()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Origin { /// From our own list, checked by hand.
    Known, /// On recomplauncher.com, which keeps a list of ports.
    Listed, /// A GitHub search result with this many stars.
    Search(u32) }

/// A project that may replace a console game with a native program.
#[derive(Clone, Debug, PartialEq)]
pub struct Project { pub title: String, /// "owner/name" on GitHub
    pub repo: String, pub origin: Origin }
impl Project { pub fn url(&self) -> String { format!("https://github.com/{}", self.repo) } }

/// From our own list, by the original game's title.
pub fn projects(game: &str) -> Vec<Project> {
    let same = |t: &str| similarity(game, t) >= THRESHOLD;
    DB.ports.iter().filter(|p| p.art.as_deref().is_some_and(same) || p.games.iter().any(|g| same(&g.art)))
        .filter_map(|p| Some(Project { title: p.title.clone(), repo: p.repo.clone()?, origin: Origin::Known })).collect()
}

/// Fake "recomp" downloads exist, and hardly any of them collect stars.
const MIN_STARS: u32 = 20;
const LIST: &str = "https://recomplauncher.com";
const MAX_LISTED: usize = 5;

/// Our list first, then recomplauncher.com's, then a GitHub search.
pub fn find_projects(game: &str) -> Result<Vec<Project>> {
    let known = projects(game);
    if !known.is_empty() { return Ok(known) }
    match listed_projects(game) {
        Ok(v) if !v.is_empty() => return Ok(v),
        Ok(_) => {}
        Err(e) => log::warn!("recomp list: {e:#}"),
    }
    let mut r = crate::scrape::agent().get("https://api.github.com/search/repositories").query("q", format!("{} recomp in:name,description", normalise(game)))
        .query("sort", "stars").query("per_page", "30").header("Accept", "application/vnd.github+json").call().context("GitHub could not be reached")?;
    ensure!(r.status().is_success(), "GitHub answered {}", r.status());
    Ok(matching(game, &r.body_mut().with_config().limit(4 << 20).read_json()?))
}

fn listed_projects(game: &str) -> Result<Vec<Project>> {
    let page = |path: &str| -> Result<String> {
        let mut r = crate::scrape::agent().get(format!("{LIST}{path}")).call()?;
        ensure!(r.status().is_success(), "{LIST} answered {}", r.status());
        Ok(r.body_mut().with_config().limit(8 << 20).read_to_string()?)
    };
    let mut out: Vec<Project> = vec![];
    for (path, title) in in_list(game, &page("/all")?).into_iter().take(MAX_LISTED) {
        if let Some(repo) = page(&path).ok().and_then(|p| repo_in(&p)) && !out.iter().any(|p| p.repo == repo) { out.push(Project { title, repo, origin: Origin::Listed }) }
    }
    Ok(out)
}

/// (page, port title) of every entry for this game: `<a href="/game/x">Port</a> — Original game</li>`
fn in_list(game: &str, html: &str) -> Vec<(String, String)> {
    static ENTRY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"<a href="(/game/[A-Za-z0-9_-]+)">([^<]+)</a>\s*—\s*([^<]+)</li>"#).ok());
    let text = |s: &str| unescape(&s.replace("&#39;", "'").replace("&#x27;", "'"));
    ENTRY.iter().flat_map(|re| re.captures_iter(html)).filter(|c| similarity(game, &text(&c[3])) >= THRESHOLD).map(|c| (c[1].to_owned(), text(&c[2]))).collect()
}

/// The project's repository. The site's own are linked on every page.
fn repo_in(html: &str) -> Option<String> {
    static REPO: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"href="https://github\.com/([A-Za-z0-9-]+/[A-Za-z0-9_.-]+)"#).ok());
    REPO.as_ref()?.captures_iter(html).map(|c| c[1].to_owned()).find(|r| !r.starts_with("elripalda/"))
}

fn matching(game: &str, answer: &serde_json::Value) -> Vec<Project> {
    let squash = |s: &str| normalise(s).replace(' ', "");
    let want = squash(game);
    if want.is_empty() { return vec![] }
    answer["items"].as_array().into_iter().flatten().filter_map(|i| {
        let (repo, name) = (i["full_name"].as_str()?, i["name"].as_str()?);
        let stars = i["stargazers_count"].as_u64()? as u32;
        let safe = repo.split('/').count() == 2 && repo.chars().all(|c| c.is_ascii_alphanumeric() || "/-_.".contains(c));
        let about = i["description"].as_str().unwrap_or_default();
        (safe && stars >= MIN_STARS && (squash(name).contains(&want) || squash(about).contains(&want)))
            .then(|| Project { title: name.into(), repo: repo.into(), origin: Origin::Search(stars) })
    }).take(8).collect()
}

fn identify_depth(dir: &Path, depth: u8) -> Option<Hit> {
    let l = Listing::read(dir)?;
    if !l.exes.is_empty() {
        return from_table(&l).or_else(|| from_toolchain(&l));
    }
    // Release archives often wrap everything in one folder, and some keep the exe in `bin` or `x64`.
    let next = match l.dirs.as_slice() {
        _ if depth == 0 => return None,
        [only] => only,
        many => many.iter().find(|d| d.0 == "bin" || d.0 == "x64")?,
    };
    identify_depth(&next.1, depth - 1)
}

/// Lowercase name and real path.
type Entry = (String, PathBuf);

struct Listing {
    dir: PathBuf,
    folder: String,
    exes: Vec<Entry>,
    dirs: Vec<Entry>,
    /// Every name, folders included.
    names: Vec<String>,
}

impl Listing {
    fn read(dir: &Path) -> Option<Self> {
        let mut l = Listing {
            dir: dir.into(),
            folder: dir.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default(),
            exes: vec![],
            dirs: vec![],
            names: vec![],
        };
        for e in std::fs::read_dir(dir).ok()?.take(MAX_ENTRIES).flatten() {
            let name = e.file_name().to_string_lossy().to_lowercase();
            // Not following links here is what makes loops impossible: junctions report as links too.
            match e.file_type() {
                Ok(t) if t.is_dir() => l.dirs.push((name.clone(), e.path())),
                Ok(t) if t.is_file() && name.ends_with(".exe") => l.exes.push((name.clone(), e.path())),
                Ok(_) => {}
                Err(_) => continue,
            }
            l.names.push(name);
        }
        l.exes.sort();
        Some(l)
    }

    fn has(&self, glob: &str) -> bool {
        self.names.iter().any(|n| glob_match(glob, n))
    }

    /// Newest-looking match: versioned names sort by version, debug builds lose.
    fn exe(&self, glob: &str) -> Option<&Entry> {
        self.exes.iter().filter(|e| glob_match(glob, &e.0)).max_by_key(|e| (!e.0.contains("dbg") && !e.0.contains("debug"), &e.0))
    }
}

fn from_table(l: &Listing) -> Option<Hit> {
    let manifest = Manifest::read(l);
    let mut best = best_port(l, &[], &manifest);
    if best.as_ref().is_none_or(|b| b.0 < ACCEPT) {
        let products: Vec<_> =
            l.exes.iter().take(MAX_PE_READS).filter_map(|e| Some((e, product_name(&e.1)?.to_lowercase()))).collect();
        if !products.is_empty() {
            best = best_port(l, &products, &manifest);
        }
    }
    if let Some((confidence, _, port, exe)) = best.filter(|b| b.0 >= ACCEPT) {
        return Some(Hit { title: port.title.clone(), art_title: port.art_in(l), exe: exe.1.clone(), confidence });
    }
    let (title, exe) = manifest?;
    let art_title = split_recomp(&title).map(|(base, _)| base.trim_end_matches([' ', ':', '-']).to_string());
    Some(Hit { title, art_title, exe: exe.1.clone(), confidence: 90 })
}

/// Highest confidence, then the longest exe pattern, then table order.
fn best_port<'a>(
    l: &'a Listing,
    products: &[(&'a Entry, String)],
    manifest: &Option<(String, &'a Entry)>,
) -> Option<(u8, usize, &'static Port, &'a Entry)> {
    let mut best: Option<(u8, usize, &'static Port, &'a Entry)> = None;
    for p in &DB.ports {
        let named = p.exe.iter().find_map(|g| Some((g, l.exe(g)?)));
        let product = products.iter().find(|(_, name)| p.product.contains(name));
        let (mut score, specific, exe) = match (named, product) {
            (Some((g, e)), _) => (if p.weak { 35 } else { 70 }, g.len(), e),
            // The exe was renamed.
            (None, Some((e, _))) => (if p.weak { 15 } else { 40 }, 0, *e),
            (None, None) => continue,
        };
        score += 25 * u8::from(product.is_some());
        score += 25 * u8::from(p.files.iter().any(|f| l.has(f)));
        score += 10 * u8::from(p.folder.iter().any(|f| glob_match(f, &l.folder)));
        if named.is_some() && manifest.as_ref().is_some_and(|m| m.1.0 == exe.0) {
            score = score.max(90);
        }
        let score = score.min(100);
        if best.as_ref().is_none_or(|b| (score, specific) > (b.0, b.1)) {
            best = Some((score, specific, p, exe));
        }
    }
    best
}

impl Port {
    fn art_in(&self, l: &Listing) -> Option<String> {
        let mut found: Vec<&str> = self
            .games
            .iter()
            .filter(|g| {
                g.path.as_ref().is_some_and(|p| l.dir.join(p).exists())
                    || g.folder.as_ref().is_some_and(|f| glob_match(f, &l.folder))
            })
            .map(|g| g.art.as_str())
            .collect();
        if self.iwads {
            found.extend(DB.iwads.iter().filter(|(f, _)| l.names.contains(f)).map(|(_, art)| art.as_str()));
        }
        found.sort_unstable();
        found.dedup();
        match found.as_slice() {
            [one] => Some(one.to_string()),
            _ => self.art.clone(),
        }
    }
}

/// `recomplauncher.json`, which many recompilations ship to describe themselves.
#[derive(Deserialize)]
struct Manifest {
    name: Option<String>,
    start: Option<Start>,
}

#[derive(Deserialize)]
struct Start {
    #[serde(default)]
    program: Vec<String>,
}

impl Manifest {
    /// Name and the exe it starts, only if that exe is really here.
    fn read(l: &Listing) -> Option<(String, &Entry)> {
        if !l.has("recomplauncher.json") {
            return None;
        }
        let mut text = vec![];
        File::open(l.dir.join("recomplauncher.json")).ok()?.take(MAX_MANIFEST).read_to_end(&mut text).ok()?;
        let m: Manifest = serde_json::from_slice(&text).ok()?;
        let exe = m.start?.program.iter().find_map(|p| l.exes.iter().find(|e| e.0 == p.to_lowercase()))?;
        let name: String = m.name?.chars().filter(|c| !c.is_control()).take(100).collect();
        let name = name.trim();
        (!name.is_empty()).then(|| (name.to_string(), exe))
    }
}

/// Ports missing from the table, recognised by what their toolchain leaves in the folder.
fn from_toolchain(l: &Listing) -> Option<Hit> {
    let exes: Vec<_> = l.exes.iter().filter(|e| !is_helper(&e.0)).collect();
    let runtime = l.has("recompcontrollerdb.txt") || l.has("rexruntime*.dll");
    let hit = |title: String, art_title, exe: &Entry, confidence| Some(Hit { title, art_title, exe: exe.1.clone(), confidence });

    // N64Recomp, XenonRecomp and similar: FooRecomp.exe, FooRecompiled-v1.2.exe.
    let stem = |e: &Entry| e.1.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let recomp = exes.iter().filter_map(|e| Some((*e, split_recomp(&stem(e)).map(|(b, w)| (pretty(b), w))?)));
    if let Some((exe, (game, word))) = recomp.min_by_key(|(e, _)| e.0.len()) {
        let nrm = l.has("*.nrm") || l.has("mods") && Listing::read(&l.dir.join("mods")).is_some_and(|m| m.has("*.nrm"));
        return hit(format!("{game} {word}"), Some(game), exe, if runtime || nrm { 85 } else { 65 });
    }
    // libultraship (Harbour Masters): Foo.exe beside foo.o2r.
    let ship = exes.iter().find(|e| {
        let s = e.0.trim_end_matches(".exe");
        !is_generic(s) && l.names.iter().any(|n| n.strip_suffix(".o2r").or(n.strip_suffix(".otr")) == Some(s))
    });
    if let Some(exe) = ship {
        return hit(pretty(&stem(exe)), None, exe, 65);
    }
    match exes.as_slice() {
        [exe] if runtime && !is_generic(exe.0.trim_end_matches(".exe")) => hit(pretty(&stem(exe)), None, exe, ACCEPT),
        _ => None,
    }
}

fn is_generic(stem: &str) -> bool {
    ["pc", "game", "launcher", "main", "start", "play", "run", "app", "client", "port", "default"].contains(&stem)
}

fn is_helper(name: &str) -> bool {
    ["setup", "install", "unins", "update", "launcher", "crash", "server", "config", "redist", "tool"].iter().any(|w| name.contains(w))
}

/// "MegaMan64Recompiled" to ("MegaMan64", "Recompiled"). None for the recompilers themselves.
fn split_recomp(name: &str) -> Option<(&str, &'static str)> {
    let low = name.to_ascii_lowercase();
    let at = low.rfind("recomp")?;
    let rest = low.get(at + 6..)?;
    let (rest, word) = match rest.strip_prefix("iled") {
        Some(r) => (r, "Recompiled"),
        None => (rest, "Recomp"),
    };
    let base = name.get(..at)?.trim_end_matches(['_', '-', '.', ' ']);
    let tool = ["", "n64", "xenon", "rsp", "ps2", "ps3", "gc", "gb", "rex", "static"].contains(&base.to_ascii_lowercase().as_str());
    (!tool && !rest.starts_with(|c: char| c.is_ascii_alphabetic())).then_some((base, word))
}

/// "MegaMan64" to "Mega Man 64", "king_kong" to "King Kong".
fn pretty(stem: &str) -> String {
    let mut out = String::new();
    let mut prev = ' ';
    for c in stem.chars() {
        let c = if matches!(c, '_' | '-' | '.') { ' ' } else { c };
        if prev.is_lowercase() && (c.is_uppercase() || c.is_ascii_digit()) || prev.is_ascii_digit() && c.is_uppercase() {
            out.push(' ');
        }
        if prev == ' ' || out.ends_with(' ') {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        prev = c;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `*` and `?`. Both sides lowercase.
fn glob_match(glob: &str, name: &str) -> bool {
    let (g, n): (Vec<char>, Vec<char>) = (glob.chars().collect(), name.chars().collect());
    let (mut gi, mut ni, mut star) = (0, 0, None);
    while let Some(c) = n.get(ni) {
        match g.get(gi) {
            Some('*') => {
                star = Some((gi, ni));
                gi += 1;
            }
            Some(p) if *p == '?' || p == c => {
                gi += 1;
                ni += 1;
            }
            _ => {
                let Some((sg, sn)) = star else { return false };
                star = Some((sg, sn + 1));
                gi = sg + 1;
                ni = sn + 1;
            }
        }
    }
    g.iter().skip(gi).all(|c| *c == '*')
}

/// ProductName from a PE file's version resource. Reads the headers and that resource, not the whole file.
fn product_name(exe: &Path) -> Option<String> {
    let mut f = File::open(exe).ok()?;
    let mut read = |at: u64, len: usize| -> Option<Vec<u8>> {
        let mut b = Vec::new();
        f.seek(SeekFrom::Start(at)).ok()?;
        f.by_ref().take(len as u64).read_to_end(&mut b).ok()?;
        Some(b)
    };
    let dos = read(0, 64)?;
    if !dos.starts_with(b"MZ") {
        return None;
    }
    let pe = u32_at(&dos, 60)? as u64;
    let head = read(pe, 24)?;
    if !head.starts_with(b"PE\0\0") {
        return None;
    }
    let sections = u16_at(&head, 6)?.min(96) as usize;
    let opt_len = u16_at(&head, 20)? as usize;
    let opt = read(pe + 24, opt_len)?;
    // Data directory 2 is the resources; PE32+ has a 16 byte longer fixed part.
    let rsrc = u32_at(&opt, if u16_at(&opt, 0)? == 0x20b { 112 } else { 96 } + 16)?;
    let table = read(pe + 24 + opt_len as u64, sections * 40)?;
    let to_file = |rva: u32| {
        table.as_chunks::<40>().0.iter().find_map(|s| {
            let into = rva.checked_sub(u32_at(s, 12)?)?;
            (into < u32_at(s, 16)?).then_some(u32_at(s, 20)? as u64 + into as u64)
        })
    };
    let base = to_file(rsrc)?;

    // Type 16 (version), then the first name, then the first language.
    let mut at = 0;
    for want in [Some(16), None, None] {
        let dir = read(base + at, 16)?;
        let count = (u16_at(&dir, 12)? as usize + u16_at(&dir, 14)? as usize).min(512);
        let list = read(base + at + 16, count * 8)?;
        let entry = list.as_chunks::<8>().0.iter().find(|e| want.is_none() || u32_at(*e, 0) == want)?;
        at = (u32_at(entry, 4)? & 0x7fff_ffff) as u64;
    }
    let data = read(base + at, 8)?;
    let info = read(to_file(u32_at(&data, 0)?)?, (u32_at(&data, 4)? as usize).min(64 * 1024))?;

    let words: Vec<u16> = info.as_chunks::<2>().0.iter().filter_map(|b| u16_at(b, 0)).collect();
    let key: Vec<u16> = "ProductName\0".encode_utf16().collect();
    let after = words.windows(key.len()).position(|w| w == key)? + key.len();
    // The value is aligned to 4 bytes, so one padding word may precede it.
    let value: Vec<u16> = words.get(after + after % 2..)?.iter().copied().take_while(|w| *w != 0).take(200).collect();
    let name = String::from_utf16_lossy(&value).trim().to_string();
    (!name.is_empty()).then_some(name)
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_for_a_game() {
        let names = |t: &str| projects(t).into_iter().map(|p| p.repo).collect::<Vec<_>>();
        assert_eq!(names("Legend of Zelda, The - Majora's Mask (USA)"), ["2ship2harkinian/2ship2harkinian", "Zelda64Recomp/Zelda64Recomp"]);
        assert_eq!(names("Sonic Unleashed"), ["hedge-dev/UnleashedRecomp"]);
        assert!(names("Kirby 64: The Crystal Shards").is_empty());
        let answer = serde_json::json!({"items": [
            {"full_name": "a/KirbySuperStarRecomp", "name": "KirbySuperStarRecomp", "stargazers_count": 90, "description": null},
            {"full_name": "b/fake", "name": "Kirby Super Star", "stargazers_count": 3, "description": "download now"},
            {"full_name": "c/other", "name": "other", "stargazers_count": 900, "description": "Some recomp"},
            {"full_name": "../../evil", "name": "Kirby Super Star", "stargazers_count": 900, "description": ""}]});
        assert_eq!(matching("Kirby Super Star", &answer).into_iter().map(|p| p.repo).collect::<Vec<_>>(), ["a/KirbySuperStarRecomp"]);
        let list = r#"<li><a href="/game/shake-it">Shake It! &amp; more</a> — Wario Land: Shake It!</li><li><a href="/game/x5">X5</a> — Mega Man X5</li><li><a href="/game/x4">X4</a> — Mega Man X4</li>"#;
        assert_eq!(in_list("Wario Land - Shake It! (USA)", list), [("/game/shake-it".to_string(), "Shake It! & more".to_string())]);
        assert_eq!(in_list("Mega Man X5", list).len(), 1);
        let page = r#"<a href="https://github.com/elripalda/RecompLauncher">x</a><a href="https://github.com/me/my.port/releases">y</a>"#;
        assert_eq!(repo_in(page).as_deref(), Some("me/my.port"));
    }

    #[test]
    #[ignore = "asks the internet"]
    fn live_search() {
        for (game, origin) in [("Super Mario 64", 0), ("Army of Two", 1), ("Wario Land: Shake It!", 1)] {
            let v = find_projects(game).unwrap();
            println!("{game}: {v:?}");
            assert!(v.iter().all(|p| matches!((p.origin, origin), (Origin::Known, 0) | (Origin::Listed, 1))) && !v.is_empty());
        }
        println!("{:?}", find_projects("Zzyzx Nonexistent Quest").unwrap());
    }

    use std::fs;

    /// Creates `folder` with these files. A trailing slash makes a folder.
    fn fixture(root: &Path, folder: &str, names: &[&str]) -> PathBuf {
        let dir = root.join(folder);
        fs::create_dir_all(&dir).unwrap();
        for n in names {
            let p = dir.join(n);
            if n.ends_with('/') {
                fs::create_dir_all(p).unwrap();
            } else {
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, b"").unwrap();
            }
        }
        dir
    }

    fn found(folder: &str, names: &[&str]) -> Option<(String, String, u8)> {
        let t = tempfile::tempdir().unwrap();
        let h = identify(&fixture(t.path(), folder, names))?;
        Some((h.title, h.exe.file_name().unwrap().to_string_lossy().into_owned(), h.confidence))
    }

    fn title(folder: &str, names: &[&str]) -> Option<String> {
        found(folder, names).map(|h| h.0)
    }

    /// A 64-bit PE with one section holding only a version resource.
    fn pe(product: &str) -> Vec<u8> {
        let mut info = vec![0u8; 6];
        for s in ["ProductName\0", product, "\0"] {
            info.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
            if s.starts_with("ProductName") && !info.len().is_multiple_of(4) {
                info.extend([0, 0]);
            }
        }
        let mut b = vec![0u8; 0x200];
        b[..2].copy_from_slice(b"MZ");
        b[60] = 0x40;
        b[0x40..0x44].copy_from_slice(b"PE\0\0");
        b[0x46] = 1; // one section
        b[0x54] = 0xf0; // optional header size
        b[0x58..0x5a].copy_from_slice(&0x20bu16.to_le_bytes());
        b[0x58 + 128..0x58 + 132].copy_from_slice(&0x1000u32.to_le_bytes());
        let section = 0x58 + 0xf0;
        for (at, v) in [(12, 0x1000u32), (16, 0x1000), (20, 0x200)] {
            b[section + at..section + at + 4].copy_from_slice(&v.to_le_bytes());
        }
        // Three nested directories with one entry each, then the data entry.
        for (id, next) in [(16u32, 0x8000_0018u32), (1, 0x8000_0030), (1033, 0x48)] {
            b.extend([0; 14]);
            b.extend([1, 0]);
            b.extend(id.to_le_bytes());
            b.extend(next.to_le_bytes());
        }
        b.extend(0x1058u32.to_le_bytes());
        b.extend((info.len() as u32).to_le_bytes());
        b.extend([0; 8]);
        b.extend(info);
        b
    }

    #[test]
    fn table_is_sound() {
        assert!(DB.ports.len() > 100 && !DB.iwads.is_empty());
        for p in &DB.ports {
            assert!(!p.title.is_empty() && !p.exe.is_empty(), "{}", p.title);
            assert!(!p.weak || !p.files.is_empty(), "{} can never be found", p.title);
            for e in &p.exe {
                assert!(e.ends_with(".exe") && !is_generic(e.trim_end_matches(".exe")), "{e}");
            }
        }
    }

    #[test]
    fn every_port_is_found_and_none_shadows_another() {
        let real = |g: &str| g.replace('?', "u").replace('*', "x");
        for p in &DB.ports {
            let mut names = vec![real(&p.exe[0])];
            names.extend(p.files.first().map(|f| real(f)));
            let names: Vec<_> = names.iter().map(String::as_str).collect();
            assert_eq!(title("renamed by the user", &names).as_ref(), Some(&p.title));
        }
    }

    #[test]
    fn real_release_layouts() {
        for (names, want, exe) in [
            (&["soh.exe", "soh.o2r", "gamecontrollerdb.txt", "assets/", "debug/"][..], "Ship of Harkinian", "soh.exe"),
            (&["2ship.exe", "2ship.o2r", "mods/"], "2 Ship 2 Harkinian", "2ship.exe"),
            (&["Starship.exe", "starship.o2r", "config.yml"], "Starship", "Starship.exe"),
            (&["Spaghettify.exe", "spaghetti.o2r", "yamls/"], "SpaghettiKart", "Spaghettify.exe"),
            (&["Zelda64Recompiled.exe", "recompcontrollerdb.txt", "dxil.dll"], "Zelda 64: Recompiled", "Zelda64Recompiled.exe"),
            (&["sm64.us.f3dex2e.exe"], "sm64ex", "sm64.us.f3dex2e.exe"),
            (&["sm64.us.f3dex2e.exe", "dynos/"], "Render96ex", "sm64.us.f3dex2e.exe"),
            (&["coopdx_updater.exe", "sm64coopdx.exe", "dynos/"], "sm64coopdx", "sm64coopdx.exe"),
            (&["extractor.exe", "gk.exe", "goalc.exe", "data/"], "OpenGOAL", "gk.exe"),
            (&["UnleashedRecomp.exe", "D3D12/", "dxil.dll"], "Unleashed Recompiled", "UnleashedRecomp.exe"),
            (&["pd.jpn.x86_64.exe", "pd.pal.x86_64.exe", "pd.x86_64.exe", "data/"], "Perfect Dark", "pd.x86_64.exe"),
            (&["openmw-launcher.exe", "openmw.exe"], "OpenMW", "openmw.exe"),
            (&["devilutionx.exe", "devilutionx.mpq"], "DevilutionX", "devilutionx.exe"),
            (&["updater.exe", "uzdoom.exe", "uzdoom.pk3"], "UZDoom", "uzdoom.exe"),
            (&["TRX.exe", "cfg/", "games/"], "TRX", "TRX.exe"),
        ] {
            let (t, e, c) = found("x", names).unwrap();
            assert_eq!((t.as_str(), e.as_str()), (want, exe));
            assert!(c >= ACCEPT);
        }
    }

    #[test]
    fn versioned_names_take_the_newest_release_build() {
        let names = ["fs2_open_25_0_0_AVX.exe", "fs2_open_26_2_0_AVX.exe", "fs2_open_26_2_0_AVX-FASTDBG.exe"];
        assert_eq!(found("x", &names).unwrap().1, "fs2_open_26_2_0_AVX.exe");
    }

    #[test]
    fn false_positives() {
        for names in [
            &["pc.exe", "data/"][..],
            &["game.exe", "launcher.exe", "recompcontrollerdb.txt"],
            &["texture.o2r", "voices.o2r"],
            &["mygame.exe", "texture.o2r"],
            &["isle.exe", "lego1.dll"],          // the 1997 original
            &["Descent3.exe", "d3.hog"],
            &["crackdown.exe"],
            &["Starship.exe", "UnityPlayer.dll"],
            &["N64Recomp.exe", "RSPRecomp.exe"], // the tools
            &["FooRecompLauncher.exe"],
            &[],
        ] {
            assert_eq!(found("Ship of Harkinian", names), None, "{names:?}");
        }
    }

    #[test]
    fn ties_and_launchers() {
        // Launcher and game together: the distinctive launcher name outranks the short game name.
        assert_eq!(found("x", &["gk.exe", "OpenGOAL-Launcher.exe"]).unwrap().1, "OpenGOAL-Launcher.exe");
        // Equal confidence: the longer pattern is the more specific one.
        assert_eq!(found("x", &["SpeedBreaker.exe", "SpeedBreaker-Carbon.exe"]).unwrap().1, "SpeedBreaker-Carbon.exe");
        // More evidence beats a longer name.
        assert_eq!(title("x", &["SpeedBreaker-Carbon.exe", "soh.exe", "soh.otr"]).unwrap(), "Ship of Harkinian");
    }

    #[test]
    fn engines_name_a_game_only_when_one_is_installed() {
        let t = tempfile::tempdir().unwrap();
        let art = |folder: &str, names: &[&str]| identify(&fixture(t.path(), folder, names)).unwrap().art_title;
        assert_eq!(art("a", &["gk.exe", "goalc.exe", "data/out/jak2/"]).unwrap(), "Jak II");
        assert_eq!(art("b", &["gk.exe", "goalc.exe", "data/out/jak2/", "data/out/jak3/"]).as_deref(), art_title("OpenGOAL"));
        assert_eq!(art("c", &["gzdoom.exe", "HERETIC.WAD"]).unwrap(), "Heretic");
        assert_eq!(art("d", &["gzdoom.exe", "heretic.wad", "doom2.wad"]).unwrap(), "DOOM");
        assert_eq!(art("e", &["gzdoom.exe", "tnt.wad", "plutonia.wad"]).unwrap(), "Final DOOM");
        assert_eq!(art("Sonic 2", &["RSDKv4.exe", "Data.rsdk"]).unwrap(), "Sonic the Hedgehog 2");
        assert_eq!(art("f", &["RSDKv4.exe", "Data.rsdk"]), None);
    }

    #[test]
    fn unknown_ports_by_toolchain() {
        assert_eq!(found("x", &["MegaManLegends2Recompiled-v1.2.exe", "mods/a.nrm"]), Some(("Mega Man Legends 2 Recompiled".into(), "MegaManLegends2Recompiled-v1.2.exe".into(), 85)));
        assert_eq!(found("x", &["Rowboat.exe", "rowboat.o2r"]), Some(("Rowboat".into(), "Rowboat.exe".into(), 65)));
        assert_eq!(found("x", &["some_racer.exe", "rexruntime.dll", "rexcrashreporter.exe"]), Some(("Some Racer".into(), "some_racer.exe".into(), 60)));
    }

    #[test]
    fn manifest() {
        let t = tempfile::tempdir().unwrap();
        let d = fixture(t.path(), "x", &["play.exe", "skate3.exe"]);
        let write = |s: &str| fs::write(d.join("recomplauncher.json"), s).unwrap();
        write(r#"{"format":1,"name":"Some Game Recomp","start":{"program":["linux.AppImage","Play.exe"]}}"#);
        let h = identify(&d).unwrap();
        assert_eq!((h.title.as_str(), h.art_title.as_deref(), h.confidence), ("Some Game Recomp", Some("Some Game"), 90));
        // A known port keeps its table title.
        write(r#"{"name":"Other","start":{"program":["skate3.exe"]}}"#);
        assert_eq!(identify(&d).unwrap().title, "Skate 3 Recomp");
        for bad in [r#"{"name":"X","start":{"program":["../evil.exe"]}}"#, r#"{"name":" ","start":{"program":["play.exe"]}}"#, "{", ""] {
            write(bad);
            assert_eq!(identify(&d), None, "{bad}");
        }
    }

    #[test]
    fn renamed_exe_by_product_name() {
        let t = tempfile::tempdir().unwrap();
        let d = fixture(t.path(), "x", &[]);
        let exe = d.join("game.exe");
        fs::write(&exe, pe("Ship of Harkinian")).unwrap();
        assert_eq!(product_name(&exe).unwrap(), "Ship of Harkinian");
        assert_eq!(identify(&d).unwrap().title, "Ship of Harkinian");
        fs::write(&exe, pe("Starship")).unwrap();
        assert_eq!(identify(&d), None);
        // Every truncation and a flipped byte anywhere must be survivable.
        let good = pe("Starship");
        for i in 0..good.len() {
            fs::write(&exe, &good[..i]).unwrap();
            product_name(&exe);
            let mut b = good.clone();
            b[i] ^= 0xff;
            fs::write(&exe, b).unwrap();
            product_name(&exe);
        }
    }

    #[test]
    fn wrapped_in_folders() {
        assert_eq!(title("x", &["pd-x86_64-windows/pd.x86_64.exe"]).unwrap(), "Perfect Dark");
        assert_eq!(title("x", &["bin/isle.exe", "bin/isle-config.exe", "lib/"]).unwrap(), "isle-portable");
        assert_eq!(title("x", &["docs/", "x64/ico_pc_x64.exe"]).unwrap(), "ICO PC");
        assert_eq!(title("x", &["a/b/c/soh.exe"]), None);
        assert_eq!(title("library", &["one/soh.exe", "two/2ship.exe"]), None);
    }

    #[test]
    fn huge_directory_is_bounded() {
        let t = tempfile::tempdir().unwrap();
        for i in 0..MAX_ENTRIES + 500 {
            fs::write(t.path().join(format!("{i}.dat")), b"").unwrap();
        }
        assert_eq!(Listing::read(t.path()).unwrap().names.len(), MAX_ENTRIES);
        assert_eq!(identify(t.path()), None);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_and_looping() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let t = tempfile::tempdir().unwrap();
        assert_eq!(identify(&t.path().join("missing")), None);
        symlink(t.path(), t.path().join("loop")).unwrap();
        assert_eq!(identify(t.path()), None);
        // Names still identify a port whose files cannot be opened.
        let d = fixture(t.path(), "d", &["soh.exe", "recomplauncher.json"]);
        for f in ["soh.exe", "recomplauncher.json"] {
            fs::set_permissions(d.join(f), fs::Permissions::from_mode(0o0)).unwrap();
        }
        assert_eq!(identify(&d).unwrap().title, "Ship of Harkinian");
        let locked = fixture(t.path(), "locked", &["soh.exe"]);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o0)).unwrap();
        assert_eq!(identify(&locked), None);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn names() {
        assert_eq!(art_title("ship of harkinian"), Some("The Legend of Zelda: Ocarina of Time"));
        assert_eq!(art_title("nothing"), None);
        assert_eq!(pretty("king_kong"), "King Kong");
        assert_eq!(split_recomp("Lost Odyssey Recomp"), Some(("Lost Odyssey", "Recomp")));
        assert_eq!(split_recomp("RecompModTool"), None);
        for (g, n, want) in [("a*c", "abbc", true), ("a*c", "abcd", false), ("*", "", true), ("a?", "a", false), ("*b*b", "abab", true)] {
            assert_eq!(glob_match(g, n), want, "{g} {n}");
        }
    }
}
