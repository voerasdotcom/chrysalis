//! RetroAchievements: which achievements a game has, and which ones the user already earned.
//! Emulators unlock them; this only reads the site's web API with the user's own key. The account password is never needed.
//! Files are recognised by https://docs.retroachievements.org/developer-docs/game-identification.html. Disc games go by their name.
use crate::{library::{archive, watched::extension}, model::*, scrape::{Fail, THRESHOLD, http, search_titles, similarity}};
use md5::{Digest, Md5};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, atomic::AtomicBool};
use std::time::Duration;

const API: &str = "https://retroachievements.org/API";
/// The site asks that its large game lists are kept.
const LIST_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
/// The site's own programs do not look at more of a file either.
const MAX_ROM: u64 = 64 << 20;
const DOWNLOADS: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Achievement {
    pub title: String,
    pub about: String,
    pub points: u32,
    /// Day it was unlocked.
    pub earned: Option<chrono::NaiveDate>,
    /// Unlocked without save states and cheats.
    pub hardcore: bool,
    /// Share of the players who have it, 0..=1.
    pub rarity: f32,
    pub badge: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Set {
    pub title: String,
    /// Earned ones first, newest on top. The rest in the site's order.
    pub list: Vec<Achievement>,
    pub copy: Copy,
}

/// How sure it is that the user's file can unlock these.
#[derive(Clone, core::marker::Copy, Debug, PartialEq)]
pub enum Copy { Supported, /// The site knows the game, but not this version of it.
    Unknown, /// Disc games are only matched by name.
    ByName }

#[derive(Clone, Debug, PartialEq)]
pub enum State { NoKey, Loading, Ready(Set), /// The game has none.
    Nothing, Failed(String) }

/// The site's number for a system. None if it has no achievements there.
pub fn console(platform: &str) -> Option<u32> {
    Some(match platform {
        "genesis" => 1, "n64" => 2, "snes" => 3, "gb" => 4, "gba" => 5, "gbc" => 6, "nes" => 7, "tg16" => 8, "segacd" => 9, "sega32x" => 10,
        "mastersystem" => 11, "psx" => 12, "atarilynx" => 13, "ngpc" => 14, "gamegear" => 15, "gc" => 16, "nds" => 18, "wii" => 19, "ps2" => 21,
        "atari2600" => 25, "mame" | "neogeo" => 27, "saturn" => 39, "dreamcast" => 40, "psp" => 41, "atari7800" => 51, "wonderswancolor" => 53, "tg-cd" => 76,
        _ => return None,
    })
}

fn is_disc(console: u32) -> bool { matches!(console, 9 | 12 | 16 | 19 | 21 | 39..=41 | 76) }

/// The site's fingerprint of a game file. None for disc games, and for files it can't be worked out for.
fn fingerprint(rom: &Path, console: u32) -> anyhow::Result<Option<String>> {
    if is_disc(console) { return Ok(None) }
    if console == 27 { return Ok(rom.file_stem().map(|s| hex(&Md5::digest(s.to_string_lossy().as_bytes())))) }
    if !archive::is_archive(rom) {
        let mut f = File::open(rom)?;
        if console == 18 { let len = f.metadata()?.len(); return ds(&mut f, len) }
        let mut b = vec![];
        f.take(MAX_ROM).read_to_end(&mut b)?;
        return Ok(cartridge(b, console));
    }
    let b = if extension(rom) == "zip" {
        let mut z = archive::open_zip(rom)?;
        // Anything beside the game is a small text or picture.
        let Some((_, i)) = (0..z.len()).filter_map(|i| Some((z.by_index_raw(i).ok()?.size(), i))).max() else { return Ok(None) };
        let mut b = vec![];
        z.by_index(i)?.take(MAX_ROM).read_to_end(&mut b)?;
        b
    } else { archive::start(rom, MAX_ROM)? };
    if console == 18 { let len = b.len() as u64; return if len < MAX_ROM { ds(&mut Cursor::new(b), len) } else { Ok(None) } }
    Ok(cartridge(b, console))
}

/// Copiers' headers do not count, and Nintendo 64 files count in the console's byte order.
fn cartridge(mut b: Vec<u8>, console: u32) -> Option<String> {
    let skip = match console {
        2 => {
            match b.first()? {
                0x80 => {}
                0x37 => b.chunks_exact_mut(2).for_each(<[u8]>::reverse),
                0x40 => b.chunks_exact_mut(4).for_each(<[u8]>::reverse),
                _ => return None,
            }
            0
        }
        3 if b.len() % 0x2000 == 512 => 512,
        7 if b.starts_with(b"NES\x1a") || b.starts_with(b"FDS\x1a") => 16,
        8 if b.len() & 512 != 0 => 512,
        13 if b.starts_with(b"LYNX\0") => 64,
        51 if b.get(1..10) == Some(b"ATARI7800") => 128,
        _ => 0,
    };
    Some(hex(&Md5::digest(b.get(skip..)?)))
}

/// Header, both programs and the icon.
fn ds(f: &mut (impl Read + Seek), len: u64) -> anyhow::Result<Option<String>> {
    let mut head = [0u8; 0x200];
    if f.read_exact(&mut head).is_err() { return Ok(None) }
    let at = |i: usize| head.get(i..i + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes) as u64;
    let parts = [(at(0x20), at(0x2C)), (at(0x30), at(0x3C)), (at(0x68), 0xA00)];
    if parts[0].1 + parts[1].1 > 16 << 20 || parts[..2].iter().any(|(from, size)| from + size > len) { return Ok(None) }
    let mut sum = Md5::new();
    sum.update(&head[..0x160]);
    for (from, size) in parts {
        f.seek(SeekFrom::Start(from))?;
        let mut b = vec![];
        f.by_ref().take(size).read_to_end(&mut b)?;
        b.resize(size as usize, 0);
        sum.update(&b);
    }
    Ok(Some(hex(&sum.finalize())))
}

fn hex(b: &[u8]) -> String { b.iter().map(|b| format!("{b:02x}")).collect() }

/// The site's id for a game: by its file, else by its name.
fn find(list: &Value, print: Option<&str>, titles: &[String]) -> Option<(u64, Copy)> {
    let games = || list.as_array().into_iter().flatten().filter_map(|g| Some((g["ID"].as_u64()?, g["Title"].as_str()?, g)));
    // Extra sets for a game that is in the list as well.
    let extra = |t: &str| t.contains("[Subset");
    if let Some(p) = print {
        let mut hits: Vec<_> = games().filter(|(.., g)| g["Hashes"].as_array().is_some_and(|h| h.iter().any(|h| h.as_str().is_some_and(|h| h.eq_ignore_ascii_case(p))))).collect();
        hits.sort_by_key(|(_, t, _)| extra(t));
        if let Some((id, ..)) = hits.first() { return Some((*id, Copy::Supported)) }
    }
    // "~Hack~" and the like are other games. "A | B" is one set for two versions.
    let score = |t: &str| t.split(" | ").flat_map(|t| titles.iter().map(move |o| similarity(o, t))).fold(0., f32::max);
    let (id, best) = games().filter(|(_, t, _)| !extra(t) && !t.starts_with('~')).map(|(id, t, _)| (id, score(t))).max_by(|a, b| a.1.total_cmp(&b.1))?;
    (best >= THRESHOLD).then_some((id, if print.is_some() { Copy::Unknown } else { Copy::ByName }))
}

/// The set, with the name of each badge.
fn parse(v: &Value, copy: Copy) -> Option<(Set, Vec<String>)> {
    let title = v["Title"].as_str()?.to_owned();
    // An empty set arrives as a list.
    let all: Vec<&Value> = v["Achievements"].as_object().map(|o| o.values().collect()).unwrap_or_default();
    let players = v["NumDistinctPlayers"].as_u64().unwrap_or(0).max(1) as f32;
    let when = |a: &Value, key: &str| a[key].as_str().and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok());
    let mut rows: Vec<_> = all.into_iter().filter_map(|a| {
        let (soft, hard) = (when(a, "DateEarned"), when(a, "DateEarnedHardcore"));
        let earned = soft.or(hard);
        let one = Achievement { title: a["Title"].as_str()?.into(), about: a["Description"].as_str().unwrap_or_default().into(), points: a["Points"].as_u64().unwrap_or(0) as u32,
            earned: earned.map(|t| t.and_utc().with_timezone(&chrono::Local).date_naive()), hardcore: hard.is_some(),
            rarity: (a["NumAwarded"].as_u64().unwrap_or(0) as f32 / players).min(1.), badge: None };
        let badge = a["BadgeName"].as_str().filter(|b| !b.is_empty() && b.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or_default().to_owned();
        Some(((std::cmp::Reverse(earned), a["DisplayOrder"].as_i64().unwrap_or(0), a["ID"].as_u64()), one, badge))
    }).collect();
    rows.sort_by_key(|r| r.0);
    let (list, badges) = rows.into_iter().map(|(_, a, b)| (a, b)).unzip();
    Some((Set { title, list, copy }, badges))
}

/// Asks the site. The key travels in the address, so no error may contain that.
fn ask(page: &str, key: &str, query: &[(&str, &str)]) -> Result<Option<Value>, Fail> {
    let url = format!("{API}/{page}.php");
    http::json(http::send(&AtomicBool::new(false), 64 << 20, || http::agent().get(&url).query("y", key).query_pairs(query.iter().copied()).call())?)
}

fn list(console: u32, key: &str, dir: &Path) -> Result<Value, Fail> {
    let file = dir.join(format!("games-{console}.json"));
    let read = || -> Option<Value> { serde_json::from_slice(&fs::read(&file).ok()?).ok() };
    if fs::metadata(&file).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < LIST_AGE)) && let Some(v) = read() { return Ok(v) }
    match ask("API_GetGameList", key, &[("i", &console.to_string()), ("h", "1"), ("f", "1")]) {
        Ok(v) => {
            let v = v.filter(Value::is_array).ok_or_else(|| Fail::soft("unreadable reply"))?;
            let part = file.with_extension("part");
            if let Err(e) = fs::write(&part, v.to_string()).and_then(|()| fs::rename(&part, &file)) { log::warn!("achievement list not kept: {e}") }
            Ok(v)
        }
        Err(e) => read().ok_or(e),
    }
}

/// Blocks. `show` gets the achievements first, and again once their pictures are there. `dir` keeps lists and pictures.
pub fn load(g: &Game, user: &str, key: &str, dir: &Path, show: &dyn Fn(State)) {
    // Two at once would fetch the same list twice.
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let found = (|| {
        let Some(console) = console(&g.platform) else { return Ok(None) };
        fs::create_dir_all(dir).map_err(|e| Fail::soft(format!("can't save: {}", e.kind())))?;
        let print = fingerprint(&crate::library::ports::rom_of(g), console).unwrap_or_else(|e| { log::warn!("{}: {e:#}", g.title); None });
        let Some((id, copy)) = find(&list(console, key, dir)?, print.as_deref(), &search_titles(g)) else { return Ok(None) };
        let v = ask("API_GetGameInfoAndUserProgress", key, &[("g", &id.to_string()), ("u", user)])?.ok_or_else(|| Fail::soft("this user name does not exist"))?;
        Ok(parse(&v, copy))
    })();
    drop(one);
    let (mut set, badges) = match found {
        Ok(Some(x)) => x,
        Ok(None) => return show(State::Nothing),
        Err(Fail { msg, .. }) => return show(State::Failed(msg)),
    };
    let badge = |b: &str| Some(dir.join(format!("{b}.png"))).filter(|p| !b.is_empty() && p.is_file());
    let attach = |set: &mut Set| for (a, b) in set.list.iter_mut().zip(&badges) { a.badge = badge(b) };
    attach(&mut set);
    show(State::Ready(set.clone()));
    let mut todo: Vec<&String> = badges.iter().filter(|b| !b.is_empty() && badge(b).is_none()).collect();
    if todo.is_empty() { return }
    todo.sort();
    todo.dedup();
    std::thread::scope(|s| for part in todo.chunks(todo.len().div_ceil(DOWNLOADS)) {
        s.spawn(move || for b in part {
            if let Err(e) = http::download_image(&format!("https://media.retroachievements.org/Badge/{b}.png"), dir, b, &AtomicBool::new(false)) { log::warn!("badge {b}: {}", e.msg) }
        });
    });
    attach(&mut set);
    show(State::Ready(set));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md5(b: &[u8]) -> String { hex(&Md5::digest(b)) }

    #[test]
    fn headers_do_not_count() {
        let rom: Vec<u8> = (0..0x4000u32).map(|i| (i * 7 % 251) as u8).collect();
        let with = |head: &[u8], len: usize| { let mut v = head.to_vec(); v.resize(len, 0); v.extend(&rom); v };
        for (console, file) in [(3, with(b"", 512)), (7, with(b"NES\x1a", 16)), (7, with(b"FDS\x1a", 16)), (8, with(b"", 512)), (13, with(b"LYNX\0", 64)), (51, with(b"\x01ATARI7800", 128)), (3, rom.clone()), (1, rom.clone())] {
            assert_eq!(cartridge(file, console), Some(md5(&rom)), "{console}");
        }
        let mut n64 = rom.clone();
        n64[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        let swapped = |n: usize| n64.chunks(n).flat_map(|c| c.iter().rev().copied()).collect::<Vec<u8>>();
        for file in [n64.clone(), swapped(2), swapped(4)] { assert_eq!(cartridge(file, 2), Some(md5(&n64))) }
        assert_eq!(cartridge(rom.clone(), 2), None);
        assert_eq!(cartridge(vec![], 2), None);
    }

    #[test]
    fn files_and_archives_are_the_same_game() {
        let t = tempfile::tempdir().unwrap();
        let mut rom = vec![7u8; 0x3000];
        for (at, v) in [(0x20, 0x400u32), (0x2C, 0x100), (0x30, 0x800), (0x3C, 0x80), (0x68, 0x2C00)] { rom[at..at + 4].copy_from_slice(&v.to_le_bytes()) }
        rom[0x400..0x500].fill(1);
        rom[0x800..0x880].fill(2);
        // The icon runs past the end, which counts as zeros.
        let want = md5(&[&rom[..0x160], &[1; 0x100], &[2; 0x80], &rom[0x2C00..], &[0; 0xA00 - 0x400]].concat());
        let (nds, zip) = (t.path().join("a.nds"), t.path().join("a.zip"));
        fs::write(&nds, &rom).unwrap();
        let mut z = zip::ZipWriter::new(File::create(&zip).unwrap());
        for (name, data) in [("readme.txt", &b"hi"[..]), ("a.nds", &rom)] { z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap(); std::io::Write::write_all(&mut z, data).unwrap() }
        z.finish().unwrap();
        for f in [&nds, &zip] { assert_eq!(fingerprint(f, 18).unwrap().as_ref(), Some(&want)) }
        assert_eq!(fingerprint(&zip, 5).unwrap(), Some(md5(&rom)));
        rom[0x20..0x24].fill(0xFF);
        fs::write(&nds, &rom).unwrap();
        assert_eq!(fingerprint(&nds, 18).unwrap(), None);
        assert_eq!(fingerprint(&t.path().join("gone.iso"), 21).unwrap(), None);
        assert!(fingerprint(&t.path().join("gone.gba"), 5).is_err());
        assert_eq!(fingerprint(Path::new("roms/galaga.zip"), 27).unwrap(), Some(md5(b"galaga")));
    }

    #[test]
    fn game_by_file_then_by_name() {
        let list = serde_json::json!([{"ID": 9, "Title": "Super Metroid [Subset - Low%]", "Hashes": ["AB"]}, {"ID": 1, "Title": "Super Metroid", "Hashes": ["ab"]}, {"ID": 2, "Title": "~Hack~ Super Metroid", "Hashes": ["cd"]},
            {"ID": 3, "Title": "Pokemon Red Version | Pokemon Blue Version", "Hashes": []}, {"ID": "bad"}]);
        let by = |p, t: &str| find(&list, p, &[t.to_owned()]);
        assert_eq!(by(Some("ab"), "whatever"), Some((1, Copy::Supported)));
        assert_eq!(by(Some("cd"), "Super Metroid"), Some((2, Copy::Supported)));
        assert_eq!(by(Some("ff"), "Super Metroid (Europe)"), Some((1, Copy::Unknown)));
        assert_eq!(by(None, "Pokémon Blue Version"), Some((3, Copy::ByName)));
        assert_eq!(by(None, "Metroid Fusion"), None);
        assert_eq!(find(&Value::Null, Some("ab"), &[]), None);
    }

    #[test]
    fn progress_is_sorted() {
        let one = |id: u32, order: u32, soft: Option<&str>, hard: Option<&str>| serde_json::json!({"ID": id, "Title": format!("T{id}"), "Description": "d", "Points": 5, "BadgeName": if id == 4 { "../x" } else { "00136" }, "DisplayOrder": order, "NumAwarded": 25, "DateEarned": soft, "DateEarnedHardcore": hard});
        let v = serde_json::json!({"Title": "Game", "NumDistinctPlayers": 100, "Achievements": {
            "1": one(1, 2, None, None), "2": one(2, 1, None, None), "3": one(3, 9, Some("2024-01-02 12:00:00"), None), "4": one(4, 9, Some("2024-03-02 12:00:00"), Some("2024-03-02 12:00:00"))}});
        let (set, badges) = parse(&v, Copy::Supported).unwrap();
        assert_eq!(set.list.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["T4", "T3", "T2", "T1"]);
        assert_eq!((set.list[0].hardcore, set.list[1].hardcore, set.list[1].earned.is_some(), set.list[2].earned, set.list[0].rarity), (true, false, true, None, 0.25));
        assert_eq!(badges, ["", "00136", "00136", "00136"]);
        assert!(parse(&serde_json::json!({"Title": "Empty", "Achievements": []}), Copy::ByName).unwrap().0.list.is_empty());
        assert!(parse(&serde_json::json!({"message": "no"}), Copy::ByName).is_none());
    }

    #[test]
    fn every_console_is_one_of_ours() {
        let all = crate::library::platforms::load(Path::new("/nonexistent")).0;
        assert_eq!(all.iter().filter(|p| console(&p.id).is_some()).count(), 28);
    }
}
