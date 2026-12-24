//! "Sort Downloads": finds emulators, PC ports and ROMs in one folder and works out where each belongs.
//! Installers are never run, and nothing already in the library or under a watched folder is touched.
use super::{archive, import::{self, Item}, norm, platforms::{self, Platform}, recomp, watched};
use crate::model::*;
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places { pub from: PathBuf, pub roms: PathBuf, pub emulators: PathBuf, pub ports: PathBuf }

/// Folders the user chose. None = automatic.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picks { pub from: Option<PathBuf>, pub roms: Option<PathBuf>, pub emulators: Option<PathBuf>, pub ports: Option<PathBuf> }

#[derive(Clone, Debug, PartialEq)]
pub enum Kind { /// Key into Config::emulators
    Emulator(String), Port }

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    /// A folder, an archive or a single exe.
    pub from: PathBuf,
    /// Name of the folder it gets.
    pub name: String,
    pub kind: Kind, pub take: bool,
    /// Why it is off by default.
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub places: Places, pub programs: Vec<Program>, pub roms: Vec<Item>,
    /// Archives whose contents seem to be in the ROM folder already. `same_contents` decides.
    pub leftovers: Vec<PathBuf>,
    /// Possible ROMs of an unknown system. They stay where they are.
    pub unknown: usize,
}

/// Watched folders first, then folders in the user's own.
pub fn places(picks: &Picks, downloads: Option<PathBuf>, home: &Path, roots: &[WatchedRoot]) -> Result<Places> {
    let root = |f: &dyn Fn(&WatchRule) -> bool| roots.iter().find(|r| f(&r.rule)).map(|r| r.path.clone());
    let p = Places {
        from: picks.from.clone().or(downloads).context("The Downloads folder was not found. Choose it yourself")?,
        roms: picks.roms.clone().or_else(|| root(&|r| r.mode == ScanMode::RomPlatform && r.platform.is_none())).unwrap_or_else(|| home.join("Games").join("ROMs")),
        emulators: picks.emulators.clone().unwrap_or_else(|| home.join("Emulators")),
        ports: picks.ports.clone().or_else(|| root(&|r| r.mode == ScanMode::OneGamePerSubfolder)).unwrap_or_else(|| home.join("Games").join("Ports")),
    };
    ensure!(p.from.is_dir(), "{} was not found", p.from.display());
    for d in [&p.roms, &p.emulators, &p.ports] { ensure!(!within(&p.from, d), "{} can't be sorted into {}", p.from.display(), d.display()) }
    Ok(p)
}

fn within(p: &Path, dir: &Path) -> bool {
    let (p, dir) = (norm(p), norm(dir));
    p == dir || p.starts_with(&format!("{dir}/"))
}

fn file_name(p: &Path) -> String { p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }

/// The emulator nearest the top: key, folder name and exe.
fn emulator_in<'a>(files: impl IntoIterator<Item = &'a PathBuf>) -> Option<(&'static str, &'static str, &'a PathBuf)> {
    files.into_iter().filter_map(|f| platforms::emulator_exe(&file_name(f)).map(|(k, d)| (k, d, f))).min_by_key(|(.., f)| f.components().count())
}

/// Names that lead a double life. Outside a ROM folder they need a header to count as a ROM.
pub(super) fn ambiguous(ext: &str) -> bool {
    matches!(ext, "md" | "conf" | "gz" | "app" | "prg" | "tap" | "crt" | "lha" | "hdf" | "mdf" | "nrg" | "wad" | "gen" | "zar" | "ws" | "gg" | "sms" | "bin" | "elf")
}

/// `known` holds the library's source keys, `emulators` the ones already set up.
pub fn plan(places: Places, platforms: &[Platform], known: &[String], roots: &[WatchedRoot], emulators: &BTreeMap<String, PathBuf>) -> Result<Plan> {
    let mut out = Plan { places, ..Default::default() };
    let Places { from, roms, emulators: tools, ports } = &out.places;
    let known: HashSet<String> = known.iter().map(|k| norm(Path::new(k))).collect();
    // A folder that holds a watched folder, or is in one, is already where the user wants it.
    let settled = |p: &Path| [roms, tools, ports].into_iter().chain(roots.iter().map(|r| &r.path)).any(|d| within(p, d) && !within(from, d) || within(d, p))
        || known.iter().any(|k| k == &norm(p) || k.starts_with(&format!("{}/", norm(p))));
    let mut top: Vec<(PathBuf, bool)> = fs::read_dir(from).with_context(|| format!("read {}", from.display()))?.flatten()
        .filter_map(|e| { let t = e.file_type().ok()?; (!t.is_symlink() && !e.file_name().to_string_lossy().starts_with('.')).then(|| (e.path(), t.is_dir())) }).collect();
    top.sort();
    let loose_dlls = top.iter().any(|(p, _)| watched::extension(p) == "dll");
    let emulator = |key: &str, dir: &str, from: PathBuf| {
        let set = emulators.get(key).filter(|e| e.is_file() && !within(e, &from));
        Program { from, name: dir.into(), kind: Kind::Emulator(key.into()), take: set.is_none(), note: set.map(|e| format!("You already use {}", e.display())) }
    };
    let mut files = vec![];
    for (p, is_dir) in top {
        if settled(&p) { continue }
        if is_dir {
            let inside = match watched::files_in(&p) { Ok(f) => f, Err(e) => { log::warn!("downloads: {e:#}"); continue } };
            if let Some((key, dir, exe)) = emulator_in(&inside) { out.programs.push(emulator(key, dir, exe.parent().unwrap_or(&p).into())); continue }
            if let Some(hit) = recomp::identify(&p) { out.programs.push(Program { from: p, name: folder_name(&hit.title), kind: Kind::Port, take: true, note: None }); continue }
            files.extend(inside);
        } else if let Some((key, dir)) = platforms::emulator_exe(&file_name(&p)) {
            // Beside loose libraries it was unpacked straight into this folder, and moving it alone would break it.
            if !loose_dlls { out.programs.push(emulator(key, dir, p)) }
        } else if archive::is_archive(&p) {
            let names: Vec<PathBuf> = archive::names(&p).unwrap_or_default().into_iter().map(|n| n.0).collect();
            if let Some((key, dir, _)) = emulator_in(&names) { out.programs.push(emulator(key, dir, p)) }
            else if let Some(title) = recomp::title_of_exe(names.iter().map(|n| file_name(n))) { out.programs.push(Program { from: p, name: folder_name(title), kind: Kind::Port, take: true, note: None }) }
            else { files.push(p) }
        } else { files.push(p) }
    }
    // Two downloads of one program: the second is left alone.
    let mut seen = HashSet::new();
    for p in &mut out.programs {
        if !seen.insert(p.name.clone()) { p.take = false; p.note = Some("Another copy is in this list".into()) }
        else if dir_for(&out.places, p).exists() { p.take = false; p.note = Some(format!("{} is already there", dir_for(&out.places, p).display())) }
    }
    let have = Index::new(&out.places.roms);
    files.retain(|f| { let left = archive::is_archive(f) && !known.contains(&norm(f)) && have.seems_extracted(f); if left { out.leftovers.push(f.clone()) } !left });
    let found = import::plan_files(files, platforms, &known);
    (out.roms, out.unknown) = { let (known, unknown): (Vec<_>, Vec<_>) = found.items.into_iter().partition(|i| i.system.is_some()); (known, unknown.len()) };
    Ok(out)
}

/// Titles hold characters Windows does not allow in folder names.
pub(super) fn folder_name(title: &str) -> String {
    let s: String = title.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches('.').to_owned()
}

pub fn dir_for(places: &Places, p: &Program) -> PathBuf { match p.kind { Kind::Emulator(_) => &places.emulators, Kind::Port => &places.ports }.join(&p.name) }

/// Moves a folder or exe, or unpacks an archive and leaves it. Returns the emulator's exe.
pub fn place(p: &Program, places: &Places) -> Result<Option<PathBuf>> {
    let to = dir_for(places, p);
    let base = to.parent().context("no folder")?;
    ensure!(!to.exists(), "{} is already there", to.display());
    fs::create_dir_all(base).with_context(|| format!("create {}", base.display()))?;
    if p.from.is_dir() {
        match fs::rename(&p.from, &to) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
                let part = archive::Staging::new(base, &p.name)?;
                copy_dir(&p.from, &part.0)?;
                fs::rename(&part.0, &to)?;
                if let Err(e) = fs::remove_dir_all(&p.from) { bail!("Copied, but {} could not be removed: {e}", p.from.display()) }
            }
            Err(e) => return Err(e).context("Close the program first, then try again"),
        }
    } else {
        let part = archive::Staging::new(base, &p.name)?;
        if archive::is_archive(&p.from) { archive::extract(&p.from, &part.0)?; } else { fs::copy(&p.from, part.0.join(p.from.file_name().context("no file name")?))?; }
        // Many archives wrap everything in one folder.
        let inside: Vec<_> = fs::read_dir(&part.0)?.flatten().collect();
        let root = match inside.as_slice() { [one] if one.file_type()?.is_dir() => one.path(), _ => part.0.clone() };
        fs::rename(root, &to)?;
        if !archive::is_archive(&p.from) { fs::remove_file(&p.from).context("Copied, but the original could not be removed")? }
    }
    Ok(match p.kind { Kind::Emulator(_) => emulator_in(&watched::files_in(&to)?).map(|e| e.2.clone()), Kind::Port => None })
}

pub(super) fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let (t, to) = (e.file_type()?, to.join(e.file_name()));
        ensure!(!t.is_symlink(), "{} is a link, so the folder was not moved to another drive", e.path().display());
        if t.is_dir() { copy_dir(&e.path(), &to)?; continue }
        fs::copy(e.path(), &to).with_context(|| format!("copy {}", e.path().display()))?;
        ensure!(fs::metadata(&to)?.len() == e.metadata()?.len(), "{} was not copied completely", e.path().display());
    }
    Ok(())
}

/// Files below the ROM folder by lowercase name.
struct Index(HashMap<String, Vec<PathBuf>>);
impl Index {
    fn new(roms: &Path) -> Self {
        let mut m: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for f in watched::files_in(roms).unwrap_or_default() { m.entry(file_name(&f).to_lowercase()).or_default().push(f) }
        Self(m)
    }
    fn named(&self, p: &Path) -> &[PathBuf] { self.0.get(&file_name(p).to_lowercase()).map_or(&[], Vec::as_slice) }
    /// Cheap look by name, plus size where the archive tells it.
    fn seems_extracted(&self, archive: &Path) -> bool {
        let size = |p: &Path| fs::metadata(p).map(|m| m.len()).ok();
        if self.named(archive).iter().any(|c| size(c) == size(archive)) { return true }
        let Ok(names) = archive::names(archive) else { return false };
        let games: Vec<_> = names.iter().filter(|(n, _)| !is_note(n)).collect();
        !games.is_empty() && games.iter().all(|(n, s)| self.named(n).iter().any(|c| s.is_none() || *s == size(c)))
    }
}

/// Text and links that download sites add.
fn is_note(p: &Path) -> bool { matches!(watched::extension(p).as_str(), "txt" | "nfo" | "url" | "htm" | "html" | "diz" | "sfv" | "md5") }

/// Folders inside the sorted one that held something that was moved away, and now hold nothing but notes. Topmost first of each.
pub fn spent_folders(plan: &Plan) -> Vec<PathBuf> {
    let mut out = std::collections::BTreeSet::new();
    for was in plan.roms.iter().filter(|r| r.system.is_some()).map(|r| &r.main).chain(plan.programs.iter().map(|p| &p.from)).filter(|p| !p.exists()) {
        let above = was.ancestors().skip(1).skip_while(|d| !d.exists()).take_while(|d| within(d, &plan.places.from) && !within(&plan.places.from, d));
        if let Some(d) = above.take_while(|d| only_notes(d)).last() { out.insert(d.to_path_buf()); }
    }
    out.into_iter().collect()
}

/// Anything unreadable, linked or unknown counts as something to keep.
fn only_notes(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else { return false };
    entries.into_iter().all(|e| e.is_ok_and(|e| e.file_type().is_ok_and(|t| {
        let name = e.file_name().to_string_lossy().to_lowercase();
        if t.is_dir() { only_notes(&e.path()) } else { t.is_file() && (is_note(&e.path()) || name == "thumbs.db" || name == "desktop.ini") }
    })))
}

/// True only when every game file in the archive, or the archive itself, exists byte for byte in the ROM folder.
pub fn same_contents(archive: &Path, roms: &Path) -> Result<bool> {
    let have = Index::new(roms);
    ensure!(!within(archive, roms), "it is in the ROM folder itself");
    for c in have.named(archive) { if same(&mut File::open(archive)?, c)? { return Ok(true) } }
    if !have.seems_extracted(archive) { return Ok(false) }
    let part = archive::Staging::new(roms, "check")?;
    archive::extract(archive, &part.0)?;
    let files = watched::files_in(&part.0)?;
    let games: Vec<_> = files.iter().filter(|f| !is_note(f)).collect();
    // A file that did not come out must not go unnoticed.
    if games.is_empty() || games.len() != archive::names(archive)?.iter().filter(|(n, _)| !is_note(n)).count() { return Ok(false) }
    for f in games {
        let mut found = false;
        for c in have.named(f) { if same(&mut File::open(f)?, c)? { found = true; break } }
        if !found { return Ok(false) }
    }
    Ok(true)
}

fn same(a: &mut File, b: &Path) -> Result<bool> {
    let b = File::open(b)?;
    if a.metadata()?.len() != b.metadata()?.len() { return Ok(false) }
    let (mut a, mut b) = (BufReader::new(a), BufReader::new(b));
    let (mut x, mut y) = (vec![0; 1 << 20], vec![0; 1 << 20]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 { return Ok(true) }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] { return Ok(false) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn put(p: PathBuf, b: &[u8]) { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, b).unwrap() }
    fn zipped(p: &Path, files: &[(&str, &[u8])]) {
        let mut z = zip::ZipWriter::new(File::create(p).unwrap());
        for (n, b) in files { z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap(); z.write_all(b).unwrap() }
        z.finish().unwrap();
    }
    fn setup() -> (tempfile::TempDir, Places) {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir(t.path().join("dl")).unwrap();
        let p = places(&Picks::default(), Some(t.path().join("dl")), t.path(), &[]).unwrap();
        (t, p)
    }
    const NES: &[u8] = b"NES\x1A and the game";

    #[test]
    fn a_downloads_folder_is_sorted() {
        let (t, p) = setup();
        let dl = &p.from;
        put(dl.join("Dolphin-x64/Dolphin.exe"), b"exe");
        put(dl.join("Dolphin-x64/Sys/GC/font.bin"), b"font");
        zipped(&dl.join("RetroArch.zip"), &[("RetroArch-Win64/retroarch.exe", b"exe"), ("RetroArch-Win64/cores/a.dll", b"dll")]);
        zipped(&dl.join("duplicate-retroarch.zip"), &[("retroarch.exe", b"exe")]);
        put(dl.join("xemu.exe"), b"exe");
        put(dl.join("Mario.nes"), NES);
        put(dl.join("README.md"), b"# not a Genesis game");
        put(dl.join("ubuntu.iso"), &[0; 4096]);
        put(dl.join("invoice.pdf"), b"private");
        let all = platforms::load(Path::new("/nonexistent")).0;
        let set = BTreeMap::from([("dolphin".to_string(), dl.join("Dolphin-x64/Dolphin.exe"))]);
        let plan = plan(p.clone(), &all, &[], &[], &set).unwrap();
        assert_eq!(plan.programs.iter().map(|p| (p.name.as_str(), p.take)).collect::<Vec<_>>(), [("Dolphin", true), ("RetroArch", true), ("RetroArch", false), ("xemu", true)]);
        assert_eq!(plan.roms.iter().map(|r| r.system.as_deref().unwrap()).collect::<Vec<_>>(), ["nes"]);
        assert_eq!(plan.unknown, 2);
        let exes: Vec<_> = plan.programs.iter().filter(|p| p.take).map(|x| place(x, &p).unwrap().unwrap()).collect();
        assert_eq!(exes, ["Dolphin/Dolphin.exe", "RetroArch/retroarch.exe", "xemu/xemu.exe"].map(|e| t.path().join("Emulators").join(e)));
        assert!(!dl.join("Dolphin-x64").exists() && !dl.join("xemu.exe").exists() && dl.join("RetroArch.zip").exists() && dl.join("invoice.pdf").exists());
        assert!(place(&plan.programs[1], &p).is_err(), "never overwrites");
        assert_eq!(fs::read_dir(t.path().join("Emulators")).unwrap().count(), 3, "nothing half-finished is left");
    }

    #[test]
    fn only_emptied_folders_are_spent() {
        let (_t, p) = setup();
        let dl = &p.from;
        for f in ["Wii/Game/code/a.rpx", "Wii/Game/content/x/rom.nes", "Wii/Game/meta/meta.xml"] { put(dl.join(f), b"data") }
        for f in ["Pack/One/one.nes", "Pack/Two/two.nes", "Mixed/In/three.nes", "Failed/four.nes", "loose.nes"] { put(dl.join(f), NES) }
        put(dl.join("Pack/One/site.nfo"), b"visit us");
        put(dl.join("Mixed/holiday.jpg"), b"private");
        put(dl.join("Untouched/readme.txt"), b"mine");
        let plan = plan(p.clone(), &platforms::load(Path::new("/nonexistent")).0, &[], &[], &BTreeMap::new()).unwrap();
        assert_eq!(plan.roms.len(), 6, "a Wii U game is one item");
        let game = plan.roms.iter().find(|r| r.system.as_deref() == Some("wiiu")).unwrap();
        let all = platforms::load(Path::new("/nonexistent")).0;
        import::import(game, &p.roms, all.iter().find(|x| x.id == "wiiu").unwrap(), false).unwrap();
        for f in ["code/a.rpx", "content/x/rom.nes", "meta/meta.xml"] { assert!(p.roms.join("wiiu/Game").join(f).is_file(), "{f}") }
        assert_eq!(spent_folders(&plan), [dl.join("Wii")], "nothing else was moved yet");
        for r in plan.roms.iter().filter(|r| r.main.exists() && !r.main.ends_with("four.nes")) { fs::remove_file(&r.main).unwrap() }
        assert_eq!(spent_folders(&plan), [dl.join("Mixed/In"), dl.join("Pack"), dl.join("Wii")]);
    }

    #[test]
    fn watched_and_known_things_stay() {
        let (_t, p) = setup();
        put(p.from.join("Dolphin/Dolphin.exe"), b"exe");
        put(p.from.join("roms/a.nes"), NES);
        put(p.from.join("b.nes"), NES);
        let root = WatchedRoot { id: 1, path: p.from.join("roms"), rule: WatchRule { mode: ScanMode::RomPlatform, platform: None, ignore: vec![], exe_override: Default::default() } };
        let known = [p.from.join("b.nes").to_string_lossy().into_owned(), p.from.join("Dolphin/Dolphin.exe").to_string_lossy().into_owned()];
        let plan = plan(p, &platforms::load(Path::new("/nonexistent")).0, &known, &[root], &BTreeMap::new()).unwrap();
        assert!(plan.programs.is_empty() && plan.roms.is_empty(), "{plan:?}");
    }

    #[test]
    fn only_exact_copies_count_as_leftovers() {
        let (_t, p) = setup();
        put(p.roms.join("nes/Mario.nes"), NES);
        let good = p.from.join("Mario.zip");
        zipped(&good, &[("Mario.nes", NES), ("site.txt", b"visit us")]);
        let changed = p.from.join("Hack.zip");
        zipped(&changed, &[("Mario.nes", b"NES\x1A and the hack")]);
        let more = p.from.join("Set.zip");
        zipped(&more, &[("Mario.nes", NES), ("Zelda.nes", NES)]);
        let plan = plan(p.clone(), &platforms::load(Path::new("/nonexistent")).0, &[], &[], &BTreeMap::new()).unwrap();
        assert_eq!(plan.leftovers, [changed.clone(), good.clone()], "same names and sizes");
        assert!(same_contents(&good, &p.roms).unwrap());
        assert!(!same_contents(&changed, &p.roms).unwrap());
        assert!(!same_contents(&more, &p.roms).unwrap());
        assert_eq!(fs::read_dir(&p.roms).unwrap().count(), 1, "no staging folder left");
        fs::copy(&good, p.roms.join("nes/Mario.zip")).unwrap();
        assert!(same_contents(&good, &p.roms).unwrap(), "the archive itself was moved");
    }

    /// 7z goes through `tar`, as on Windows. Skipped where that program is missing.
    #[test]
    fn seven_zip_files_work() {
        let (_t, p) = setup();
        put(p.from.join("Zelda [!].nes"), NES);
        let z = p.from.join("Zelda.7z");
        let tar = if cfg!(windows) { "tar.exe" } else { "bsdtar" };
        if !std::process::Command::new(tar).args(["-a", "-c", "-f"]).arg(&z).arg("-C").arg(&p.from).arg("Zelda [!].nes").status().is_ok_and(|s| s.success()) { return eprintln!("skipped: no {tar} with 7z") }
        fs::remove_file(p.from.join("Zelda [!].nes")).unwrap();
        let all = platforms::load(Path::new("/nonexistent")).0;
        let plan = plan(p.clone(), &all, &[], &[], &BTreeMap::new()).unwrap();
        assert_eq!((plan.roms.len(), plan.roms[0].system.as_deref()), (1, Some("nes")), "{plan:?}");
        let nes = all.iter().find(|x| x.id == "nes").unwrap();
        // Unpack it whatever the emulator could read.
        import::import(&Item { unpack: true, ..plan.roms[0].clone() }, &p.roms, nes, false).unwrap();
        assert_eq!(fs::read(p.roms.join("nes/Zelda [!].nes")).unwrap(), NES);
        assert!(same_contents(&z, &p.roms).unwrap());
    }
}
