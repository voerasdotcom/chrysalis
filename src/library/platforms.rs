//! Platform YAML in Cocoon's schema (KansoMirai/CocoonFE, tools/platforms.py) with Windows players:
//! `exe:` + `args:` instead of `app:` + intents. Upstream files load too; their Android players are skipped.
//! A player may also be `retroarch: <core>`. `{file.name}` is the file name without its extension.
use crate::config::Config;
use crate::model::{LaunchSpec, LaunchTarget};
use anyhow::{Context, Result};
use serde_norway::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Player { pub id: String, pub name: String, /// Key into Config::emulators
    pub emulator: String, pub args: Vec<String>, pub files: Vec<String> }

#[derive(Clone, Debug, PartialEq)]
pub struct Platform {
    pub id: String, pub name: String, pub folders: Vec<String>, pub ignore: Vec<String>,
    pub icon: Option<String>, pub color: String,
    pub screenscraper: Option<u32>, pub igdb: Option<u32>,
    pub players: Vec<Player>,
}

macro_rules! builtin {
    ($($id:literal)*) => { &[$(($id, include_str!(concat!("../../assets/platforms/", $id, ".yaml")))),*] };
}
const BUILTIN: &[(&str, &str)] = builtin!(
    "nes" "snes" "n64" "gc" "wii" "wiiu" "switch" "gb" "gbc" "gba" "nds" "n3ds"
    "psx" "ps2" "ps3" "psp" "psvita" "xbox" "xbox360"
    "genesis" "mastersystem" "gamegear" "segacd" "sega32x" "saturn" "dreamcast"
    "mame" "neogeo" "atari2600" "atari7800" "atarilynx" "tg16" "tg-cd" "ngpc" "wonderswancolor"
    "dos" "scummvm" "c64" "amiga"
);

fn text(v: &Value) -> Option<String> {
    match v { Value::String(s) => Some(s.clone()), Value::Number(n) => Some(n.to_string()), _ => None }
}
/// A single value counts as a list of one.
fn list(v: Option<&Value>) -> Vec<String> {
    match v { Some(Value::Sequence(s)) => s.iter().filter_map(text).collect(), Some(v) => text(v).into_iter().collect(), None => vec![] }
}
fn number(v: Option<&Value>) -> Option<u32> { v?.as_u64()?.try_into().ok() }

fn players(item: &Value, prefix: &str, core_settings: Option<&Value>, out: &mut Vec<Player>) {
    let field = |k: &str| item.get(k).and_then(text);
    if let Some(cores) = item.get("retroarch") {
        // `core`, `[core, ..]` or `{ core: settings }`.
        let cores: Vec<(String, Option<&Value>)> = match cores {
            Value::Mapping(m) => m.iter().filter_map(|(k, v)| Some((text(k)?, Some(v)))).collect(),
            Value::Sequence(s) => s.iter().filter_map(|v| match v {
                Value::Mapping(m) => m.iter().next().and_then(|(k, v)| Some((text(k)?, Some(v)))),
                v => Some((text(v)?, None)),
            }).collect(),
            v => text(v).map(|c| (c, None)).into_iter().collect(),
        };
        for (core, inline) in cores {
            // The name becomes part of a DLL path.
            if !core.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') { continue }
            let files = [Some(item), inline, core_settings.and_then(|c| c.get(core.as_str()))].into_iter().flatten()
                .map(|v| list(v.get("files"))).find(|f| !f.is_empty()).unwrap_or_default();
            out.push(Player {
                id: field("id").unwrap_or_else(|| format!("{prefix}.retroarch.{core}")),
                name: field("name").unwrap_or_else(|| format!("RetroArch ({core})")),
                emulator: "retroarch".into(),
                args: vec!["-L".into(), format!("cores/{core}_libretro.dll"), "-f".into(), "{file.path}".into()],
                files,
            });
        }
    } else if let (Some(exe), Some(name)) = (field("exe"), field("name")) {
        out.push(Player {
            id: field("id").unwrap_or_else(|| format!("{prefix}.{exe}")),
            name,
            args: match item.get("args") { Some(_) => list(item.get("args")), None => vec!["{file.path}".into()] },
            files: list(item.get("files")),
            emulator: exe,
        });
    }
    // Anything else is an Android player.
}

fn parse(id: &str, yaml: &str) -> Result<Platform> {
    let doc: Value = serde_norway::from_str(yaml)?;
    let name = doc.get("name").and_then(text).filter(|n| !n.is_empty()).context("needs a name")?;
    let prefix = doc.get("idPrefix").and_then(text).unwrap_or_else(|| id.to_owned());
    let cocoon = doc.get("cocoon");
    let scrape = doc.get("scrape");
    let mut all = vec![];
    for item in doc.get("players").and_then(Value::as_sequence).into_iter().flatten() {
        players(item, &prefix, doc.get("retroarch"), &mut all);
    }
    let mut folders = list(doc.get("folders"));
    folders.extend(list(doc.get("was")));
    Ok(Platform {
        id: id.to_owned(),
        name,
        folders,
        ignore: list(doc.get("ignore")),
        icon: cocoon.and_then(|c| c.get("icon")).and_then(text),
        // Upstream may give a two-colour gradient, which we have no field for.
        color: cocoon.and_then(|c| c.get("folder")).and_then(text).unwrap_or_else(|| "slate".into()),
        screenscraper: number(scrape.and_then(|s| s.get("screenscraper"))),
        igdb: number(scrape.and_then(|s| s.get("igdb"))),
        players: all,
    })
}

/// Built-ins first, then every *.yaml in `user_dir`, which override by id. Bad files are reported, not fatal.
pub fn load(user_dir: &Path) -> (Vec<Platform>, Vec<String>) {
    let mut out: Vec<Platform> = vec![];
    let mut errors = vec![];
    for (id, yaml) in BUILTIN {
        match parse(id, yaml) {
            Ok(p) => out.push(p),
            Err(e) => errors.push(format!("{id}.yaml: {e:#}")),
        }
    }
    let mut files: Vec<PathBuf> = match std::fs::read_dir(user_dir) {
        Ok(d) => d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("yaml"))).collect(),
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound { errors.push(format!("{}: {e}", user_dir.display())) }
            vec![]
        }
    };
    files.sort();
    for path in files {
        let Some(id) = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()) else { continue };
        // Upstream's shared RetroArch table is not a platform.
        if id == "retroarch" { continue }
        match super::read_text(&path, 1 << 20).and_then(|y| parse(&id, &y)) {
            Ok(mut p) => match out.iter_mut().find(|o| o.id == p.id) {
                Some(old) => {
                    // An unmodified upstream file has no Windows players; keep the ones we had.
                    if p.players.is_empty() { p.players = std::mem::take(&mut old.players) }
                    *old = p;
                }
                None => out.push(p),
            },
            Err(e) => errors.push(format!("{}: {e:#}", path.display()).replace('\n', " ")),
        }
    }
    (out, errors)
}

/// Single pass, so a file name containing a placeholder is not expanded again.
fn substitute(arg: &str, values: &[(&str, &str)]) -> String {
    let (mut out, mut rest) = (String::new(), arg);
    while let Some(c) = rest.chars().next() {
        match values.iter().find(|(k, _)| rest.starts_with(k)) {
            Some((k, v)) => { out.push_str(v); rest = rest.strip_prefix(k).unwrap_or_default() }
            None => { out.push(c); rest = rest.strip_prefix(c).unwrap_or_default() }
        }
    }
    out
}

/// Preferred player whose emulator path is configured and which accepts the file.
pub fn launch_for(p: &Platform, rom: &Path, cfg: &Config) -> Result<LaunchSpec> {
    let file = rom.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let preferred = cfg.players.get(&p.id);
    let (player, exe) = p.players.iter().filter(|x| Some(&x.id) == preferred)
        .chain(p.players.iter().filter(|x| Some(&x.id) != preferred))
        .filter_map(|x| {
            let exe = cfg.emulators.get(&x.emulator).filter(|e| !e.as_os_str().is_empty())?;
            // A path set for one emulator may point at another one, which needs its own arguments.
            let real = exe.file_name().and_then(|n| emulator_exe(&n.to_string_lossy())).filter(|(key, _)| *key != x.emulator)
                .and_then(|(key, _)| p.players.iter().find(|y| y.emulator == key));
            Some((real.unwrap_or(x), exe))
        })
        .find(|(x, _)| x.files.is_empty() || x.files.iter().any(|e| file.ends_with(&format!(".{}", e.to_lowercase()))))
        .with_context(|| format!("No emulator configured for {}", p.name))?;
    let home = exe.parent().filter(|d| !d.as_os_str().is_empty());
    let path = rom.to_string_lossy();
    let dir = rom.parent().map(|d| d.to_string_lossy()).unwrap_or_default();
    let stem = rom.file_stem().map(|s| s.to_string_lossy()).unwrap_or_default();
    let values = [("{file.path}", path.as_ref()), ("{file.dir}", dir.as_ref()), ("{file.name}", stem.as_ref())];
    let mut args: Vec<String> = vec![];
    for a in &player.args {
        // RetroArch cores are given relative to the RetroArch folder.
        let core = player.emulator == "retroarch" && args.last().is_some_and(|l| l == "-L") && !Path::new(a).is_absolute();
        args.push(match home.filter(|_| core) {
            Some(home) => a.split(['/', '\\']).fold(home.to_path_buf(), |p, part| p.join(part)).to_string_lossy().into_owned(),
            None => substitute(a, &values),
        });
    }
    Ok(LaunchSpec { target: LaunchTarget::Exe(exe.clone()), args, cwd: home.map(Path::to_path_buf), pre: None, post: None, track_dir: None, env: vec![] })
}

/// Emulator key, program names, folder names.
const EMULATORS: &[(&str, &[&str], &[&str])] = &[
    ("retroarch", &["retroarch.exe"], &["RetroArch", "RetroArch-Win64", "retroarch"]),
    ("dolphin", &["Dolphin.exe"], &["Dolphin", "Dolphin-x64", "Dolphin Emulator", "dolphin", "dolphin-emu"]),
    ("pcsx2", &["pcsx2-qt.exe", "pcsx2-qtx64.exe", "pcsx2-qtx64-avx2.exe"], &["PCSX2", "pcsx2", "PCSX2-Qt"]),
    ("rpcs3", &["rpcs3.exe"], &["RPCS3", "rpcs3"]),
    ("ryujinx", &["Ryujinx.exe"], &["Ryujinx", "ryujinx", "Ryujinx/publish", "publish"]),
    ("suyu", &["suyu.exe"], &["suyu"]),
    ("duckstation", &["duckstation-qt-x64-ReleaseLTCG.exe", "duckstation-qt.exe"], &["DuckStation", "duckstation"]),
    ("ppsspp", &["PPSSPPWindows64.exe"], &["PPSSPP", "ppsspp"]),
    ("cemu", &["Cemu.exe"], &["Cemu", "cemu"]),
    ("xemu", &["xemu.exe"], &["xemu"]),
    ("xenia", &["xenia_canary.exe", "xenia.exe"], &["Xenia", "xenia", "Xenia Canary", "xenia-canary", "xenia_canary"]),
    ("melonds", &["melonDS.exe"], &["melonDS", "melonds"]),
    ("azahar", &["azahar.exe"], &["Azahar", "azahar"]),
    ("vita3k", &["Vita3K.exe"], &["Vita3K", "vita3k"]),
    ("scummvm", &["scummvm.exe"], &["ScummVM", "scummvm"]),
    ("mame", &["mame.exe"], &["MAME", "mame"]),
];

/// Key and folder name of the emulator this program file is.
pub(super) fn emulator_exe(name: &str) -> Option<(&'static str, &'static str)> {
    EMULATORS.iter().find(|e| e.1.iter().any(|x| x.eq_ignore_ascii_case(name))).map(|e| (e.0, e.2[0]))
}

/// Name of the folder an emulator is installed in.
pub(super) fn folder_of(key: &str) -> Option<&'static str> { EMULATORS.iter().find(|e| e.0 == key).map(|e| e.2[0]) }

/// Looks for `<base>/<folder>/<program>`, plus Scoop's `current` link.
fn find_in(bases: &[PathBuf]) -> BTreeMap<String, PathBuf> {
    EMULATORS.iter().filter_map(|(key, exes, folders)| {
        let found = bases.iter()
            .flat_map(|b| folders.iter().flat_map(move |f| [b.join(f), b.join(f).join("current")]))
            .flat_map(|d| exes.iter().map(move |e| d.join(e)))
            .find(|p| p.is_file())?;
        Some(((*key).to_owned(), found))
    }).collect()
}

/// Emulators installed in the usual places. Empty on other systems.
pub fn find_emulators() -> BTreeMap<String, PathBuf> { find_in(&install_dirs()) }

#[cfg(windows)]
fn install_dirs() -> Vec<PathBuf> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut out: Vec<PathBuf> = [
        env("ProgramFiles"), env("ProgramFiles(x86)"),
        env("LOCALAPPDATA").map(|p| p.join("Programs")), env("LOCALAPPDATA"), env("APPDATA"),
        env("APPDATA").map(|p| p.join(r"EmuDeck\Emulators")),
        env("USERPROFILE").map(|p| p.join(r"scoop\apps")),
        env("USERPROFILE").map(|p| p.join("Emulators")),
        env("SystemDrive").map(|d| PathBuf::from(format!("{}\\Emulators", d.to_string_lossy()))),
        env("SystemDrive").map(|d| PathBuf::from(format!("{}\\", d.to_string_lossy()))),
    ].into_iter().flatten().collect();
    if let Some(steam) = super::steam::root() {
        out.extend(super::steam::libraries(&steam).unwrap_or_default().into_iter().map(|l| l.join(r"steamapps\common")));
    }
    out
}
#[cfg(not(windows))]
fn install_dirs() -> Vec<PathBuf> { vec![] }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_complete() {
        let (all, errors) = load(Path::new("/nonexistent"));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(all.len(), BUILTIN.len());
        let colors = ["breeze", "coral", "stormy", "dawn", "sunflower", "mint", "wisteria", "orchid", "slate", "obsidian"];
        let mut folders = std::collections::HashSet::new();
        for p in &all {
            assert!(!p.players.is_empty() && colors.contains(&p.color.as_str()) && (p.igdb.is_some() || p.id == "scummvm") && p.screenscraper.is_some(), "{}", p.id);
            assert!(p.players.iter().all(|x| !x.files.is_empty() && EMULATORS.iter().any(|e| e.0 == x.emulator)), "{}", p.id);
            for f in p.folders.iter().chain([&p.id]) { assert!(folders.insert(f.to_lowercase()), "duplicate folder {f}") }
        }
    }

    #[test]
    fn user_files_override_and_upstream_loads() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("ps2.yaml"), "name: PS2\ncocoon: { folder: ['#000000', '#111111'] }\nplayers:\n  - name: A\n    app: a.b/.C\n    files: [iso]\n").unwrap();
        std::fs::write(t.path().join("mine.yaml"), "name: Mine\nwas: [old]\nretroarch:\n  snes9x: { files: [sfc] }\nplayers:\n  - retroarch: [snes9x]\n  - name: B\n    app: x/y\n").unwrap();
        std::fs::write(t.path().join("bad.yaml"), "name: [").unwrap();
        let (all, errors) = load(t.path());
        assert_eq!(errors.len(), 1);
        let ps2 = all.iter().find(|p| p.id == "ps2").unwrap();
        assert!(ps2.name == "PS2" && ps2.color == "slate" && ps2.players.iter().any(|p| p.emulator == "pcsx2"));
        let mine = all.iter().find(|p| p.id == "mine").unwrap();
        assert_eq!((mine.players.len(), mine.players[0].files.clone(), mine.folders.clone()), (1, vec!["sfc".to_string()], vec!["old".to_string()]));
    }

    #[test]
    fn launching() {
        let (all, _) = load(Path::new("/nonexistent"));
        let snes = all.iter().find(|p| p.id == "snes").unwrap();
        let mut cfg = Config::default();
        let rom = Path::new("/roms/A {file.dir} & b.sfc");
        assert!(launch_for(snes, rom, &cfg).is_err());
        cfg.emulators.insert("retroarch".into(), "/ra/retroarch.exe".into());
        let spec = launch_for(snes, rom, &cfg).unwrap();
        let slashes = |s: &String| s.replace('\\', "/"); // Windows builds paths with backslashes
        assert_eq!(spec.args.iter().map(slashes).collect::<Vec<_>>(), ["-L", "/ra/cores/snes9x_libretro.dll", "-f", "/roms/A {file.dir} & b.sfc"]);
        assert_eq!(spec.cwd, Some("/ra".into()));
        cfg.players.insert("snes".into(), "snes.retroarch.bsnes".into());
        assert_eq!(slashes(&launch_for(snes, rom, &cfg).unwrap().args[1]), "/ra/cores/bsnes_libretro.dll");
        assert!(launch_for(snes, Path::new("/roms/x.iso"), &cfg).is_err());
        assert_eq!(substitute("--path={file.dir}", &[("{file.dir}", "a b")]), "--path=a b");
    }

    #[test]
    fn arguments_follow_the_program_not_the_slot() {
        let (all, _) = load(Path::new("/nonexistent"));
        let switch = all.iter().find(|p| p.id == "switch").unwrap();
        let args = |key: &str, exe: &str| {
            let mut cfg = Config::default();
            cfg.emulators.insert(key.into(), exe.into());
            launch_for(switch, Path::new("/roms/a.nsp"), &cfg).unwrap().args
        };
        for slot in ["ryujinx", "suyu"] { assert_eq!(args(slot, "/s/suyu.exe"), ["-f", "-g", "/roms/a.nsp"]) }
        for exe in ["/r/Ryujinx.exe", "/r/renamed.exe"] { assert_eq!(args("ryujinx", exe), ["--fullscreen", "/roms/a.nsp"]) }
    }

    #[test]
    fn finds_emulators() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("cemu/current")).unwrap();
        std::fs::write(t.path().join("cemu/current/Cemu.exe"), "").unwrap();
        assert_eq!(find_in(&[t.path().into()]).keys().collect::<Vec<_>>(), ["cemu"]);
    }
}
