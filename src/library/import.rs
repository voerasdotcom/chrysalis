//! ROM import: works out which system a file is for, then files it under `<ROM folder>/<system>/`.
//! The file's own header decides. The extension only decides when a single system uses it.
use super::{archive, downloads::{ambiguous, copy_dir, folder_name}, norm, platforms::Platform, read_text, watched, wiiu};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The ROM, or the .cue / .gdi / .m3u that lists the real files.
    pub main: PathBuf, pub title: String,
    /// Platform id. None = could not tell, so it is skipped unless the user picks one of `choices`.
    pub system: Option<String>, pub choices: Vec<String>,
    /// An archive whose emulator cannot read it: its contents are extracted and the archive is left alone.
    pub unpack: bool,
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan { pub items: Vec<Item>, /// Already in the library, so left out.
    pub known: usize }

trait Source: Read + Seek {}
impl<T: Read + Seek> Source for T {}

/// Up to `len` bytes at `off`; fewer or none past the end.
fn at(r: &mut dyn Source, off: u64, len: usize) -> Vec<u8> {
    let mut v = vec![];
    if r.seek(SeekFrom::Start(off)).is_ok() { let _ = r.take(len as u64).read_to_end(&mut v); }
    v
}
fn has(b: &[u8], off: usize, what: &[u8]) -> bool { b.get(off..off + what.len()) == Some(what) }
fn find(b: &[u8], what: &[u8]) -> bool { b.windows(what.len()).any(|w| w.eq_ignore_ascii_case(what)) }
fn le32(b: &[u8], off: usize) -> u32 { b.get(off..off + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes) }
fn be32(b: &[u8], off: usize) -> u32 { le32(b, off).swap_bytes() }

const SECTOR: usize = 2048;
/// (bytes per sector, offset of the 2048 data bytes): plain ISO, raw CD, and the same with CHD's 96 subcode bytes.
const LAYOUTS: [(u64, u64); 6] = [(2048, 0), (2352, 16), (2352, 24), (2448, 0), (2448, 16), (2448, 24)];

/// PlayStation family discs share the ISO 9660 file system; the names in it tell them apart.
fn iso9660(r: &mut dyn Source) -> Option<&'static str> {
    let (pitch, skip) = LAYOUTS.into_iter().find(|(p, s)| at(r, 16 * p + s + 1, 5) == b"CD001")?;
    let volume = at(r, 16 * pitch + skip, SECTOR);
    if has(&volume, 8, b"PSP GAME") { return Some("psp") }
    let mut read = |first: u32, size: u32, max: u32| -> Vec<u8> {
        (0..size.div_ceil(SECTOR as u32).min(max)).flat_map(|i| at(r, (u64::from(first) + u64::from(i)) * pitch + skip, SECTOR)).collect()
    };
    let root = read(le32(&volume, 156 + 2), le32(&volume, 156 + 10), 16);
    let entry = |name: &[u8]| root.chunks(SECTOR).find_map(|sector| {
        let mut rest = sector;
        while let Some(&len) = rest.first().filter(|l| **l >= 34) {
            let rec = rest.get(..len as usize)?;
            let n = rec.get(33..33 + rec[32] as usize)?;
            if n.split(|b| *b == b';').next().is_some_and(|n| n.eq_ignore_ascii_case(name)) { return Some((le32(rec, 2), le32(rec, 10))) }
            rest = &rest[len as usize..];
        }
        None
    });
    if entry(b"PS3_GAME").or(entry(b"PS3_DISC.SFB")).is_some() { return Some("ps3") }
    if entry(b"UMD_DATA.BIN").is_some() { return Some("psp") }
    if let Some((first, size)) = entry(b"SYSTEM.CNF") { return Some(if find(&read(first, size, 1), b"BOOT2") { "ps2" } else { "psx" }) }
    has(&volume, 8, b"PLAYSTATION").then_some("psx")
}

/// Xbox and Xbox 360 use the same file system. The boot program's name differs.
fn xbox(r: &mut dyn Source) -> Option<&'static str> {
    // Start of the game partition: extracted image, then full Xbox, 360 (XGD2) and 360 (XGD3) discs.
    [0, 0x1830_0000, 0x0FD9_0000, 0x0208_0000].into_iter().find_map(|base: u64| {
        let head = at(r, base + 0x10000, 28);
        if !head.starts_with(b"MICROSOFT*XBOX*MEDIA") { return None }
        let root = at(r, base + u64::from(le32(&head, 20)) * SECTOR as u64, le32(&head, 24).min(1 << 20) as usize);
        if find(&root, b"default.xex") { Some("xbox360") } else if find(&root, b"default.xbe") { Some("xbox") } else { None }
    })
}

/// Sector 16 of a compressed ISO, which holds the system name.
fn cso(r: &mut dyn Source, head: &[u8]) -> Option<&'static str> {
    let block = u64::from(le32(head, 16));
    if !(2048..=1 << 20).contains(&block) { return None }
    let (offset, shift) = (16 * SECTOR as u64, u32::from(*head.get(21)?).min(31));
    let index = at(r, 24 + offset / block * 4, 8);
    let place = |w: u32| u64::from(w & 0x7FFF_FFFF) << shift;
    let (from, to) = (place(le32(&index, 0)), place(le32(&index, 4)));
    let packed = at(r, from, to.checked_sub(from)?.min(2 << 20) as usize);
    let mut plain = vec![];
    if le32(&index, 0) >> 31 == 1 { plain = packed } else { let _ = flate2::read::DeflateDecoder::new(&packed[..]).take(block).read_to_end(&mut plain); }
    let volume = plain.get((offset % block) as usize..)?;
    if has(volume, 8, b"PSP GAME") { Some("psp") } else if has(volume, 8, b"PLAYSTATION") { Some("ps2") } else { None }
}

/// The system named by the data itself. `ext` only separates Game Boy games that run on both models.
fn signature(r: &mut dyn Source, ext: &str) -> Option<&'static str> {
    let h = at(r, 0, 0x200);
    const LOGO: [u8; 4] = [0x24, 0xFF, 0xAE, 0x51]; // start of Nintendo's boot logo on GBA and DS
    if h.starts_with(b"NES\x1A") || h.starts_with(b"FDS\x1A") { return Some("nes") }
    if [[0x80, 0x37, 0x12, 0x40], [0x37, 0x80, 0x40, 0x12], [0x40, 0x12, 0x37, 0x80]].iter().any(|m| h.starts_with(m)) { return Some("n64") }
    if has(&h, 4, &LOGO) && has(&h, 0xB2, &[0x96]) { return Some("gba") }
    if has(&h, 0xC0, &LOGO) { return Some("nds") }
    if has(&h, 0x104, &[0xCE, 0xED, 0x66, 0x66]) { return Some(if h[0x143] == 0xC0 || ext == "gbc" { "gbc" } else { "gb" }) }
    if has(&h, 1, b"ATARI7800") { return Some("atari7800") }
    if h.starts_with(b"LYNX") { return Some("atarilynx") }
    if h.starts_with(b"COPYRIGHT BY SNK") || h.starts_with(b" LICENSED BY SNK") { return Some("ngpc") }
    if h.starts_with(b"\0PBP") {
        let data = at(r, u64::from(le32(&h, 0x24)), 8);
        return Some(if data == b"PSISOIMG" || data == b"PSTITLEI" { "psx" } else { "psp" });
    }
    // Sega discs, plain or raw.
    for (name, id) in [(&b"SEGA SEGASATURN"[..], "saturn"), (b"SEGA SEGAKATANA", "dreamcast"), (b"SEGADISC", "segacd")] {
        if has(&h, 0, name) || has(&h, 16, name) { return Some(id) }
    }
    if has(&h, 0x100, b"SEGA") { return Some(if find(&h[0x100..0x110], b"32X") { "sega32x" } else { "genesis" }) }
    if be32(&h, 0x18) == 0x5D1C_9EA3 || h.starts_with(b"WBFS") { return Some("wii") }
    if be32(&h, 0x1C) == 0xC233_9F3D { return Some("gc") }
    let disc = |kind, gc, wii| if kind == gc { Some("gc") } else if kind == wii { Some("wii") } else { None };
    if h.starts_with(b"RVZ\x01") || h.starts_with(b"WIA\x01") { return disc(be32(&h, 0x48), 1, 2) }
    if le32(&h, 0) == 0xB10B_C001 { return disc(le32(&h, 4), 0, 1) }
    if h.starts_with(b"CISO") {
        // The same four letters mark two formats. GameCube and Wii ones have the disc after a 32 KB map.
        if let Some(id) = cso(r, &h) { return Some(id) }
        let d = at(r, 0x8000, 0x20);
        return if be32(&d, 0x18) == 0x5D1C_9EA3 { Some("wii") } else if be32(&d, 0x1C) == 0xC233_9F3D { Some("gc") } else { None };
    }
    for off in [0x7FF0, 0x3FF0, 0x1FF0] {
        let t = at(r, off, 16);
        if t.starts_with(b"TMR SEGA") && t.len() == 16 { return match t[15] >> 4 { 3 | 4 => Some("mastersystem"), 5..=7 => Some("gamegear"), _ => None } }
    }
    iso9660(r).or_else(|| xbox(r)).or_else(|| {
        // PC Engine discs start with an audio track and have no file system.
        if !matches!(ext, "bin" | "img" | "chd") { return None }
        let start = at(r, 0, 24 << 20);
        memchr_find(&start, b"PC Engine CD-ROM SYSTEM").then_some("tg-cd")
    })
}

/// Like `find`, but exact and fast enough for megabytes.
fn memchr_find(b: &[u8], what: &[u8]) -> bool {
    let mut from = 0;
    while let Some(i) = b[from..].iter().position(|c| *c == what[0]) {
        if b[from + i..].starts_with(what) { return true }
        from += i + 1;
    }
    false
}

fn ext(p: &Path) -> String { watched::extension(p) }

fn signature_of(path: &Path, depth: u8) -> Option<&'static str> {
    let e = ext(path);
    if matches!(e.as_str(), "cue" | "gdi" | "m3u" | "ccd" | "mds") {
        if depth > 2 { return None }
        return parts(path).ok()?.into_iter().find_map(|rel| signature_of(&path.with_file_name(rel), depth + 1));
    }
    let mut f = File::open(path).ok()?;
    if e != "chd" { return signature(&mut f, &e) }
    let mut chd = chd::Chd::open(std::io::BufReader::new(f), None).ok()?;
    let gd = [*b"CHGD", *b"CHGT"].map(u32::from_be_bytes);
    if chd.metadata_refs().flatten().any(|m| gd.contains(&chd::metadata::MetadataTag::metatag(&m))) { return Some("dreamcast") }
    signature(&mut chd::read::ChdReader::new(chd), &e)
}

/// Files that belong to `main` and must travel with it, relative to its folder.
fn parts(main: &Path) -> Result<Vec<PathBuf>> {
    let sibling = |x: &str| main.with_extension(x).file_name().map(PathBuf::from).filter(|n| main.with_file_name(n).is_file());
    let e = ext(main);
    Ok(match e.as_str() {
        "cue" | "gdi" | "m3u" => {
            let mut out = vec![];
            for name in watched::listed_names(&e, &read_text(main, 64 << 10)?) {
                let rel: PathBuf = name.replace('\\', "/").split('/').filter(|p| !p.is_empty() && *p != ".").collect();
                ensure!(!Path::new(&name).is_absolute() && !name.contains(':') && rel.components().all(|c| matches!(c, Component::Normal(_))),
                    "It lists a file in another folder: {name}");
                ensure!(main.with_file_name(&rel).is_file(), "{} is missing", rel.display());
                if e == "m3u" {
                    let dir = rel.parent().unwrap_or(Path::new("")).to_path_buf();
                    if ext(&rel) != "m3u" { out.extend(parts(&main.with_file_name(&rel))?.into_iter().map(|p| dir.join(p))) }
                }
                out.push(rel);
            }
            out
        }
        "ccd" => ["img", "sub"].iter().filter_map(|x| sibling(x)).collect(),
        "mds" => sibling("mdf").into_iter().collect(),
        _ => vec![],
    })
}

/// Systems with an emulator that opens this kind of file. Ones that take any file say nothing, so they are left out.
fn candidates<'a>(platforms: &'a [Platform], file: &Path) -> Vec<&'a Platform> {
    platforms.iter().filter(|p| p.players.iter().any(|x| !x.files.is_empty()) && watched::accepts(p, file)).collect()
}

fn decide(sig: Option<&str>, c: &[&Platform], ext: &str) -> Option<String> {
    match (c.iter().find(|p| Some(p.id.as_str()) == sig), c) { (Some(p), _) => Some(p.id.clone()), (None, [only]) if !ambiguous(ext) => Some(only.id.clone()), _ => None }
}

/// The one system every recognisable file in the archive is for.
fn archive_system(path: &Path, platforms: &[Platform]) -> Result<Option<String>> {
    let mut systems = HashSet::new();
    let one = |s: HashSet<String>| if s.len() == 1 { s.into_iter().next() } else { None };
    if ext(path) != "zip" {
        // Only the first file can be read without unpacking all of it. An unreadable archive is for the user to decide.
        for (i, (name, _)) in archive::names(path).unwrap_or_default().iter().take(200).enumerate() {
            let c = candidates(platforms, name);
            if c.is_empty() { continue }
            let start = if i == 0 { archive::start(path, 4 << 20).unwrap_or_default() } else { vec![] };
            systems.extend(decide(signature(&mut Cursor::new(start), &ext(name)), &c, &ext(name)));
        }
        return Ok(one(systems));
    }
    let mut z = archive::open_zip(path)?;
    for i in 0..z.len().min(200) {
        let e = z.by_index(i)?;
        let name = PathBuf::from(e.name());
        let c = candidates(platforms, &name);
        if e.is_dir() || c.is_empty() { continue }
        let mut start = vec![];
        e.take(4 << 20).read_to_end(&mut start)?;
        systems.extend(decide(signature(&mut Cursor::new(start), &ext(&name)), &c, &ext(&name)));
    }
    Ok(one(systems))
}

fn inspect(path: &Path, platforms: &[Platform]) -> Option<Item> {
    let c = candidates(platforms, path);
    if c.is_empty() && !archive::is_archive(path) { return None }
    let (mut system, mut unpack, mut problem) = (None, false, None);
    let mut choices: Vec<String> = c.iter().map(|p| p.id.clone()).collect();
    if archive::is_archive(path) {
        match archive_system(path, platforms) {
            Ok(Some(id)) => {
                unpack = !choices.contains(&id);
                if unpack { choices = vec![id.clone()] }
                system = Some(id);
            }
            Ok(None) if c.is_empty() => return None,
            Ok(None) => {}
            Err(e) => problem = Some(format!("This zip cannot be read: {e}")),
        }
    } else {
        problem = parts(path).err().map(|e| format!("{e:#}"));
        if problem.is_none() { system = decide(signature_of(path, 0), &c, &ext(path)) }
    }
    // Arcade sets and the like have no header, but people keep them in a folder named after the system.
    if system.is_none() && let Some(dir) = path.parent().and_then(Path::file_name) {
        system = watched::by_folder(platforms, &dir.to_string_lossy()).map(|p| p.id.clone()).filter(|id| choices.contains(id));
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    Some(Item { main: path.to_path_buf(), title: watched::clean_title(&stem, true), system, choices, unpack, problem })
}

/// `from` is one file or a folder. `known` holds the source keys of ROMs already in the library.
pub fn plan(from: &Path, platforms: &[Platform], known: &[String]) -> Result<Plan> {
    let known: HashSet<String> = known.iter().map(|k| norm(Path::new(k))).collect();
    let files = if from.is_dir() { watched::files_in(from)? } else {
        // Someone who picks track 1 means the whole disc.
        let sheet = from.parent().and_then(|d| fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| matches!(ext(p).as_str(), "cue" | "gdi"))
            .find(|p| parts(p).unwrap_or_default().iter().any(|r| norm(&p.with_file_name(r)) == norm(from)));
        vec![sheet.unwrap_or_else(|| from.to_path_buf())]
    };
    Ok(plan_files(files, platforms, &known))
}

/// `known` in `norm` form.
pub(super) fn plan_files(mut files: Vec<PathBuf>, platforms: &[Platform], known: &HashSet<String>) -> Plan {
    // An unpacked PS3 disc is thousands of loose files, none of them a ROM on its own.
    files.retain(|f| !f.components().any(|c| c.as_os_str().eq_ignore_ascii_case("PS3_GAME")));
    let listed: HashSet<String> = files.iter().filter(|f| matches!(ext(f).as_str(), "cue" | "gdi" | "m3u" | "ccd" | "mds"))
        .flat_map(|f| parts(f).unwrap_or_default().into_iter().map(|r| norm(&f.with_file_name(r)))).collect();
    let mut out = Plan::default();
    for f in files {
        if listed.contains(&norm(&f)) { continue }
        if known.contains(&norm(&f)) { out.known += 1; continue }
        if let Some(t) = wiiu::of(&f) {
            // The whole folder is the game, so one item stands for it.
            if t.rpx == f { out.items.push(Item { main: f, title: t.name, system: Some(t.system.into()), choices: vec![t.system.into()], unpack: false,
                problem: t.extra.map(|x| format!("This is {}. Install it in Cemu: File > Install game title, update or DLC", if x == "DLC" { "DLC" } else { "an update" })) }) }
            continue;
        }
        out.items.extend(inspect(&f, platforms));
    }
    out
}

/// The system's folder in the ROM folder: one that already exists under any accepted name, or a new one.
pub fn system_dir(root: &Path, p: &Platform) -> PathBuf {
    let existing = fs::read_dir(root).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| p.id.eq_ignore_ascii_case(n) || p.folders.iter().any(|f| f.eq_ignore_ascii_case(n)));
    root.join(existing.unwrap_or_else(|| p.id.clone()))
}

/// Undoes a half-finished import when dropped, unless `done`.
#[derive(Default)]
struct Undo { moved: Vec<(PathBuf, PathBuf)>, made: Vec<PathBuf>, dirs: Vec<PathBuf>, done: bool }
impl Drop for Undo {
    fn drop(&mut self) {
        if self.done { return }
        for (from, to) in self.moved.iter().rev() { if let Err(e) = fs::rename(to, from) { log::error!("could not move {} back: {e}", to.display()) } }
        for f in &self.made { let _ = fs::remove_file(f); }
        // Only empty folders can be removed this way.
        for d in self.dirs.iter().rev() { let _ = fs::remove_dir(d); }
    }
}
impl Undo {
    fn dir(&mut self, d: &Path) -> Result<()> {
        let missing: Vec<PathBuf> = d.ancestors().take_while(|a| !a.exists()).map(Path::to_path_buf).collect();
        fs::create_dir_all(d).with_context(|| format!("create {}", d.display()))?;
        self.dirs.extend(missing.into_iter().rev());
        Ok(())
    }
    /// Writes under a temporary name, so a broken copy never looks like a game.
    fn write(&mut self, to: &Path, size: u64, copy: impl FnOnce(&Path) -> std::io::Result<u64>) -> Result<()> {
        ensure!(!to.exists(), "{} is already there", to.display());
        let part = to.with_file_name(format!("{}.part", to.file_name().unwrap_or_default().to_string_lossy()));
        self.made.push(part.clone());
        let n = copy(&part).with_context(|| format!("copy to {}", to.display()))?;
        ensure!(n == size, "{} was not copied completely", to.display());
        fs::rename(&part, to)?;
        self.made.push(to.to_path_buf());
        Ok(())
    }
}

/// Files one item. Nothing is overwritten, and a failure puts everything back. Originals are deleted only after every copy is complete.
pub fn import(item: &Item, root: &Path, p: &Platform, keep: bool) -> Result<()> {
    let dir = system_dir(root, p);
    let mut undo = Undo::default();
    let stem = item.main.file_stem().context("no file name")?;
    if let Some(t) = wiiu::of(&item.main) { return import_folder(&t.dir, &dir, &folder_name(&t.name), keep) }
    if item.unpack { unpack(&item.main, &dir, stem.as_ref(), &mut undo)?; undo.done = true; return Ok(()) }

    let listed = parts(&item.main)?;
    // Track names repeat between games, so a game with several files gets its own folder.
    let target = if listed.is_empty() { dir } else { dir.join(stem) };
    let mut files: Vec<PathBuf> = listed;
    // Emulators keep saves beside the ROM; leaving them behind would lose progress.
    files.extend(["srm", "sav", "rtc"].iter().filter_map(|x| item.main.with_extension(x).file_name().map(PathBuf::from))
        .filter(|n| item.main.with_file_name(n).is_file()));
    files.push(item.main.file_name().context("no file name")?.into());
    let mut seen = HashSet::new();
    files.retain(|f| seen.insert(norm(f)));
    for f in &files { ensure!(!target.join(f).exists(), "{} is already in {}", f.display(), target.display()) }

    let mut copied = vec![];
    for f in &files {
        let (from, to) = (item.main.with_file_name(f), target.join(f));
        undo.dir(to.parent().unwrap_or(&target))?;
        // A move inside one drive is instant. Anything else is a copy.
        if !keep && fs::rename(&from, &to).is_ok() { undo.moved.push((from, to)); continue }
        let size = fs::metadata(&from)?.len();
        undo.write(&to, size, |part| {
            fs::copy(&from, part)?;
            let f = File::options().write(true).open(part)?;
            f.sync_all()?;
            Ok(f.metadata()?.len())
        })?;
        copied.push(from);
    }
    undo.done = true;
    if !keep {
        for f in copied { if let Err(e) = fs::remove_file(&f) { bail!("Imported, but the original {} could not be removed: {e}", f.display()) } }
    }
    Ok(())
}

/// Moves or copies a game that is a whole folder.
fn import_folder(from: &Path, dir: &Path, name: &str, keep: bool) -> Result<()> {
    let to = dir.join(name);
    ensure!(!name.is_empty() && !to.exists(), "{} is already there", to.display());
    fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    if !keep && fs::rename(from, &to).is_ok() { return Ok(()) }
    let part = archive::Staging::new(dir, name)?;
    copy_dir(from, &part.0)?;
    fs::rename(&part.0, &to)?;
    if !keep { fs::remove_dir_all(from).with_context(|| format!("Imported, but the original {} could not be removed", from.display()))? }
    Ok(())
}

fn unpack(zip: &Path, dir: &Path, stem: &Path, undo: &mut Undo) -> Result<()> {
    if ext(zip) != "zip" { return unpack_whole(zip, dir, stem, undo) }
    let mut z = archive::open_zip(zip)?;
    let files: Vec<usize> = (0..z.len()).filter(|i| z.by_index(*i).is_ok_and(|e| !e.is_dir())).collect();
    ensure!(!files.is_empty(), "the zip is empty or cannot be read");
    let target = if files.len() == 1 { dir.to_path_buf() } else { dir.join(stem) };
    ensure!(files.len() == 1 || !target.exists(), "{} is already there", target.display());
    for i in files {
        let mut e = z.by_index(i)?;
        let rel = e.enclosed_name().with_context(|| format!("unsafe path in the zip: {}", e.name()))?;
        let to = if target == dir { dir.join(rel.file_name().context("no file name")?) } else { target.join(rel) };
        undo.dir(to.parent().unwrap_or(&target))?;
        let size = e.size();
        undo.write(&to, size, |part| {
            let mut out = File::create_new(part)?;
            // One byte more than promised is enough to notice a lying zip.
            let n = std::io::copy(&mut (&mut e).take(size + 1), &mut out)?;
            out.sync_all()?;
            Ok(n)
        })?;
    }
    Ok(())
}

/// 7z and rar come out all at once, so they are unpacked beside the target first.
fn unpack_whole(from: &Path, dir: &Path, stem: &Path, undo: &mut Undo) -> Result<()> {
    undo.dir(dir)?;
    let part = archive::Staging::new(dir, &stem.to_string_lossy())?;
    archive::extract(from, &part.0)?;
    let files = watched::files_in(&part.0)?;
    ensure!(!files.is_empty(), "the archive is empty");
    let target = if files.len() == 1 { dir.to_path_buf() } else { dir.join(stem) };
    ensure!(files.len() == 1 || !target.exists(), "{} is already there", target.display());
    let [only] = files.as_slice() else { return Ok(fs::rename(&part.0, &target)?) };
    let to = dir.join(only.file_name().context("no file name")?);
    ensure!(!to.exists(), "{} is already there", to.display());
    fs::rename(only, &to)?;
    undo.made.push(to);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn all() -> Vec<Platform> { super::super::platforms::load(Path::new("/nonexistent")).0 }
    fn put(p: &Path, b: &[u8]) { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, b).unwrap() }
    fn bytes(len: usize, parts: &[(usize, &[u8])]) -> Vec<u8> {
        let mut v = vec![0; len];
        for (o, b) in parts { v[*o..o + b.len()].copy_from_slice(b) }
        v
    }
    /// A minimal ISO 9660 image with these files in its root folder, in any sector layout.
    fn iso(system: &[u8], files: &[(&str, &[u8])], (pitch, skip): (usize, usize)) -> Vec<u8> {
        let mut sectors = vec![vec![0u8; SECTOR]; 18 + files.len()];
        sectors[16][1..6].copy_from_slice(b"CD001");
        sectors[16][8..8 + system.len()].copy_from_slice(system);
        sectors[16][158..162].copy_from_slice(&17u32.to_le_bytes());
        sectors[16][166..170].copy_from_slice(&2048u32.to_le_bytes());
        let mut o = 0;
        for (i, (name, data)) in files.iter().enumerate() {
            let name = format!("{name};1");
            let len = 34 + name.len();
            sectors[17][o] = len as u8;
            sectors[17][o + 2..o + 6].copy_from_slice(&(18 + i as u32).to_le_bytes());
            sectors[17][o + 10..o + 14].copy_from_slice(&(data.len() as u32).to_le_bytes());
            sectors[17][o + 32] = name.len() as u8;
            sectors[17][o + 33..o + 33 + name.len()].copy_from_slice(name.as_bytes());
            sectors[18 + i][..data.len()].copy_from_slice(data);
            o += len;
        }
        sectors.iter().flat_map(|s| { let mut raw = vec![0; pitch]; raw[skip..skip + SECTOR].copy_from_slice(s); raw }).collect()
    }
    fn zipped(p: &Path, files: &[(&str, &[u8])]) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let mut z = zip::ZipWriter::new(File::create(p).unwrap());
        for (n, b) in files { z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap(); z.write_all(b).unwrap() }
        z.finish().unwrap();
    }
    const PS1: &[(&str, &[u8])] = &[("SYSTEM.CNF", b"BOOT = cdrom:\\SLUS_000.01;1")];
    const PS2: &[(&str, &[u8])] = &[("SYSTEM.CNF", b"BOOT2 = cdrom0:\\SLUS_200.01;1")];

    #[test]
    fn headers_name_the_system() {
        let gb = |flag: u8| bytes(0x200, &[(0x104, &[0xCE, 0xED, 0x66, 0x66]), (0x143, &[flag])]);
        let tmr = |region: u8| bytes(0x8000, &[(0x7FF0, b"TMR SEGA"), (0x7FFF, &[region])]);
        let dvd = |boot: &[u8]| bytes(0x12000, &[(0x10000, b"MICROSOFT*XBOX*MEDIA"), (0x10014, &34u32.to_le_bytes()), (0x10018, &2048u32.to_le_bytes()), (0x11010, boot)]);
        for (want, ext, data) in [
            ("nes", "nes", b"NES\x1A".to_vec()), ("n64", "z64", vec![0x80, 0x37, 0x12, 0x40]), ("n64", "bin", vec![0x37, 0x80, 0x40, 0x12]),
            ("gb", "gb", gb(0x80)), ("gbc", "gbc", gb(0x80)), ("gbc", "gb", gb(0xC0)), ("gb", "gb", gb(0)),
            ("gba", "gba", bytes(0x200, &[(4, &[0x24, 0xFF, 0xAE, 0x51]), (0xB2, &[0x96])])),
            ("nds", "nds", bytes(0x200, &[(0xC0, &[0x24, 0xFF, 0xAE, 0x51])])),
            ("genesis", "bin", bytes(0x200, &[(0x100, b"SEGA MEGA DRIVE ")])), ("sega32x", "bin", bytes(0x200, &[(0x100, b"SEGA 32X        ")])),
            ("mastersystem", "bin", tmr(0x40)), ("gamegear", "bin", tmr(0x70)),
            ("saturn", "iso", b"SEGA SEGASATURN ".to_vec()), ("dreamcast", "bin", bytes(64, &[(16, b"SEGA SEGAKATANA ")])), ("segacd", "iso", b"SEGADISCSYSTEM  ".to_vec()),
            ("gc", "iso", bytes(64, &[(0x1C, &[0xC2, 0x33, 0x9F, 0x3D])])), ("wii", "iso", bytes(64, &[(0x18, &[0x5D, 0x1C, 0x9E, 0xA3])])),
            ("wii", "rvz", bytes(0x80, &[(0, b"RVZ\x01"), (0x48, &[0, 0, 0, 2])])), ("gc", "rvz", bytes(0x80, &[(0, b"RVZ\x01"), (0x48, &[0, 0, 0, 1])])),
            ("psx", "pbp", bytes(0x80, &[(0, b"\0PBP"), (0x24, &[0x40]), (0x40, b"PSISOIMG0000")])), ("psp", "pbp", bytes(0x80, &[(0, b"\0PBP"), (0x24, &[0x40])])),
            ("psp", "iso", iso(b"PSP GAME", &[], (2048, 0))), ("ps2", "iso", iso(b"PLAYSTATION", PS2, (2048, 0))), ("psx", "bin", iso(b"PLAYSTATION", PS1, (2352, 24))),
            ("ps2", "bin", iso(b"PLAYSTATION", PS2, (2352, 24))), ("psx", "chd", iso(b"PLAYSTATION", PS1, (2448, 24))), ("ps3", "iso", iso(b"", &[("PS3_DISC.SFB", b"")], (2048, 0))),
            ("xbox", "iso", dvd(b"default.xbe")), ("xbox360", "iso", dvd(b"Default.xex")),
            ("tg-cd", "bin", bytes(1 << 20, &[(700_000, b"PC Engine CD-ROM SYSTEM")])),
        ] { assert_eq!(signature(&mut Cursor::new(data), ext), Some(want), "{want} .{ext}") }
        assert_eq!(signature(&mut Cursor::new(vec![7; 100_000]), "bin"), None);
        assert_eq!(signature(&mut Cursor::new(vec![]), "iso"), None);
    }

    #[test]
    fn compressed_isos() {
        for (want, name) in [("psp", &b"PSP GAME"[..]), ("ps2", b"PLAYSTATION")] {
            let plain = iso(name, &[], (2048, 0));
            let mut body = vec![];
            let mut index = vec![];
            let start = 24 + 4 * (plain.len() / SECTOR + 1);
            for s in plain.chunks(SECTOR) {
                index.push((start + body.len()) as u32);
                let mut d = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::fast());
                d.write_all(s).unwrap();
                body.extend(d.finish().unwrap());
            }
            index.push((start + body.len()) as u32);
            let mut f = bytes(24, &[(0, b"CISO"), (4, &[24]), (8, &(plain.len() as u64).to_le_bytes()), (16, &2048u32.to_le_bytes()), (20, &[1])]);
            f.extend(index.iter().flat_map(|i| i.to_le_bytes()));
            f.extend(body);
            assert_eq!(signature(&mut Cursor::new(f), "cso"), Some(want));
        }
    }

    #[test]
    fn real_chd_files() {
        let t = tempfile::tempdir().unwrap();
        for (want, tag, disc) in [("psx", b"CHT2", iso(b"PLAYSTATION", PS1, (2448, 24))), ("ps2", b"CHT2", iso(b"PLAYSTATION", PS2, (2448, 0))), ("dreamcast", b"CHGD", vec![0; 2448 * 8])] {
            let f = t.path().join(format!("{want}.chd"));
            let mut disc = disc;
            disc.resize(disc.len().next_multiple_of(2448 * 8), 0);
            let mut w = chd::write::ChdWriter::new(File::options().read(true).write(true).create_new(true).open(&f).unwrap(), chd::write::ChdWriteOptions::cd()).unwrap();
            w.write_all(&disc).unwrap();
            w.add_metadata(u32::from_be_bytes(*tag), &b"TRACK:1"[..], true).unwrap();
            w.finish().unwrap();
            assert_eq!(signature_of(&f, 0), Some(want));
        }
    }

    #[test]
    fn a_messy_folder_is_sorted() {
        let t = tempfile::tempdir().unwrap();
        let (from, root, p) = (t.path().join("Downloads"), t.path().join("ROMs"), all());
        put(&from.join("Quest (USA).sfc"), b"snes");
        put(&from.join("Quest (USA).srm"), b"save");
        put(&from.join("disc/Racer.cue"), b"FILE \"Racer (Track 1).bin\" BINARY\nFILE \"Racer (Track 2).bin\" BINARY\n");
        put(&from.join("disc/Racer (Track 1).bin"), &iso(b"PLAYSTATION", PS1, (2352, 24)));
        put(&from.join("disc/Racer (Track 2).bin"), b"audio");
        put(&from.join("readme.txt"), b"hello");
        put(&from.join("mystery.bin"), &[9; 3000]);
        put(&from.join("broken.cue"), b"FILE \"gone.bin\" BINARY\n");
        put(&from.join("known.gba"), b"x");
        put(&from.join("mame/fighter.zip"), b"");
        zipped(&from.join("mame/fighter.zip"), &[("a.03", b"x"), ("a.04", b"y")]);
        zipped(&from.join("Hero.zip"), &[("Hero.gba", b"g")]);
        zipped(&from.join("Epic.zip"), &[("Epic.iso", &iso(b"PLAYSTATION", PS2, (2048, 0)))]);
        // The existing folder has another name for the same system.
        fs::create_dir_all(root.join("SFC")).unwrap();

        let plan = plan(&from, &p, &[from.join("known.gba").to_string_lossy().into_owned()]).unwrap();
        assert_eq!(plan.known, 1);
        let got = |n: &str| plan.items.iter().find(|i| i.main.ends_with(n)).unwrap_or_else(|| panic!("{n}"));
        let sys = |n: &str| got(n).system.clone();
        assert_eq!((sys("Quest (USA).sfc").as_deref(), sys("disc/Racer.cue").as_deref(), sys("mame/fighter.zip").as_deref()), (Some("snes"), Some("psx"), Some("mame")));
        assert_eq!((sys("Hero.zip").as_deref(), got("Hero.zip").unpack), (Some("gba"), false));
        assert_eq!((sys("Epic.zip").as_deref(), got("Epic.zip").unpack), (Some("ps2"), true));
        assert_eq!((sys("mystery.bin"), got("mystery.bin").choices.contains(&"genesis".into())), (None, true));
        assert!(sys("broken.cue").is_none() && got("broken.cue").problem.as_ref().unwrap().contains("gone.bin"));
        assert_eq!(plan.items.len(), 7);
        assert_eq!(got("Quest (USA).sfc").title, "Quest");

        for i in plan.items.iter().filter(|i| i.system.is_some()) {
            import(i, &root, p.iter().find(|p| Some(&p.id) == i.system.as_ref()).unwrap(), false).unwrap();
        }
        for f in ["SFC/Quest (USA).sfc", "SFC/Quest (USA).srm", "psx/Racer/Racer.cue", "psx/Racer/Racer (Track 2).bin", "gba/Hero.zip", "ps2/Epic.iso", "mame/fighter.zip"] { assert!(root.join(f).is_file(), "{f}") }
        assert!(!from.join("Quest (USA).sfc").exists() && !from.join("disc/Racer (Track 1).bin").exists());
        assert!(from.join("Epic.zip").exists() && from.join("mystery.bin").exists() && from.join("readme.txt").exists());
        // The library scan finds every one of them.
        let rule = crate::model::WatchRule { mode: crate::model::ScanMode::RomPlatform, platform: None, ignore: vec![], exe_override: Default::default() };
        let found = watched::scan(&crate::model::WatchedRoot { id: 1, path: root, rule }, &[], &p, &Default::default()).unwrap();
        let mut titles: Vec<_> = found.iter().map(|f| (f.platform.as_str(), f.title.as_str())).collect();
        titles.sort();
        assert_eq!(titles, [("gba", "Hero"), ("mame", "fighter"), ("ps2", "Epic"), ("psx", "Racer"), ("snes", "Quest")]);
    }

    #[test]
    fn nothing_is_overwritten_and_failures_are_undone() {
        let t = tempfile::tempdir().unwrap();
        let (from, root, p) = (t.path().join("in"), t.path().join("roms"), all());
        let psx = p.iter().find(|p| p.id == "psx").unwrap();
        put(&from.join("G.cue"), b"FILE \"G1.bin\" BINARY\nFILE \"sub/G2.bin\" BINARY\n");
        put(&from.join("G1.bin"), &iso(b"PLAYSTATION", PS1, (2352, 24)));
        put(&from.join("sub/G2.bin"), b"two");
        let item = plan(&from.join("G1.bin"), &p, &[]).unwrap().items.remove(0);
        assert!(item.main.ends_with("G.cue"), "picking a track picks the disc");

        put(&root.join("psx/G/sub/G2.bin"), b"mine");
        assert!(import(&item, &root, psx, false).is_err());
        assert_eq!(fs::read(root.join("psx/G/sub/G2.bin")).unwrap(), b"mine");
        assert!(from.join("G1.bin").exists() && !root.join("psx/G/G1.bin").exists());
        fs::remove_dir_all(&root).unwrap();

        // A file where the folder should go makes it fail after the first track has moved.
        put(&root.join("psx/G/sub"), b"in the way");
        assert!(import(&item, &root, psx, false).is_err());
        assert!(from.join("G1.bin").exists() && !root.join("psx/G/G1.bin").exists(), "moved back");
        fs::remove_dir_all(&root).unwrap();

        import(&item, &root, psx, true).unwrap();
        assert!(from.join("G1.bin").exists() && root.join("psx/G/sub/G2.bin").exists());

        put(&from.join("evil.cue"), b"FILE \"../../secret.bin\" BINARY\n");
        assert!(parts(&from.join("evil.cue")).is_err());
        zipped(&from.join("evil.zip"), &[("../../evil.iso", b"x"), ("ok.iso", b"y")]);
        assert!(unpack(&from.join("evil.zip"), &root.join("ps2"), Path::new("evil"), &mut Undo::default()).is_err());
        assert!(!root.join("ps2").exists() && !t.path().join("evil.iso").exists());
    }
}
