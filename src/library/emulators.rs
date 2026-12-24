//! Installs emulators for games that have none, from each project's own releases.
use super::{archive, downloads::{self, Kind, Places, Program}, platforms::{self, Platform}};
use crate::{config::Config, update};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Emulator key, repository, start and end of the file name, and what the user has to add.
const RELEASES: &[(&str, &str, &str, &str, &str)] = &[
    ("pcsx2", "PCSX2/pcsx2", "pcsx2-", "-windows-x64-Qt.7z", "Needs a BIOS from your own PS2"),
    ("rpcs3", "RPCS3/rpcs3-binaries-win", "rpcs3-", "_win64_msvc.7z", "Needs Sony's PS3 system software file, free from playstation.com"),
    ("duckstation", "stenzek/duckstation", "duckstation-windows-x64-release", ".zip", "Needs a BIOS from your own PlayStation"),
    ("ppsspp", "hrydgard/ppsspp", "PPSSPP-", "-Windows-x64.zip", ""),
    ("cemu", "cemu-project/Cemu", "cemu-", "-windows-x64.zip", ""),
    ("xemu", "xemu-project/xemu", "xemu-win-x86_64-release", ".zip", "Needs a BIOS from your own Xbox"),
    ("xenia", "xenia-canary/xenia-canary", "xenia_canary_windows", ".7z", ""),
    ("melonds", "melonDS-emu/melonDS", "melonDS-", "-windows-x86_64.zip", ""),
    ("azahar", "azahar-emu/azahar", "azahar-windows-msvc-", ".zip", ""),
    ("vita3k", "Vita3K/Vita3K", "windows-latest", ".zip", "Needs Sony's PS Vita firmware files, free from playstation.com"),
];
/// Projects whose site does not allow automatic downloads.
const PAGES: &[(&str, &str)] = &[("dolphin", "https://dolphin-emu.org/download/")];
const RETROARCH: &str = "https://buildbot.libretro.com";
const MAX_SIZE: u64 = 600 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Get {
    /// `program` is false when only RetroArch cores are missing.
    Install { program: bool, cores: Vec<String> },
    Page(&'static str),
    /// Nothing we could offer.
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Offer { pub key: String, pub name: String, pub systems: Vec<String>, pub get: Get, pub note: &'static str }

fn core(args: &[String]) -> Option<&str> { args.get(1)?.strip_prefix("cores/")?.strip_suffix("_libretro.dll") }

/// What the systems in `used` lack. `exists` looks for a file.
pub fn missing(platforms: &[Platform], used: &BTreeSet<String>, cfg: &Config, exists: impl Fn(&Path) -> bool) -> Vec<Offer> {
    let mut out: Vec<Offer> = vec![];
    for p in platforms.iter().filter(|p| used.contains(&p.id)) {
        let set = |key: &str| cfg.emulators.get(key).filter(|e| !e.as_os_str().is_empty());
        let preferred = cfg.players.get(&p.id);
        // The one a launch would use.
        let now = p.players.iter().filter(|x| Some(&x.id) == preferred).chain(&p.players).find(|x| set(&x.emulator).is_some());
        let (player, get) = match now {
            Some(x) => {
                let (Some(name), Some(exe)) = (core(&x.args).filter(|_| x.emulator == "retroarch"), set(&x.emulator)) else { continue };
                if !exists(exe) || exists(&exe.with_file_name("cores").join(format!("{name}_libretro.dll"))) { continue }
                (Some(x), Get::Install { program: false, cores: vec![name.into()] })
            }
            None => p.players.iter().find_map(|x| {
                if let Some(page) = PAGES.iter().find(|r| r.0 == x.emulator) { return Some((Some(x), Get::Page(page.1))) }
                if let Some(c) = core(&x.args).filter(|_| x.emulator == "retroarch") { return Some((Some(x), Get::Install { program: true, cores: vec![c.into()] })) }
                RELEASES.iter().any(|r| r.0 == x.emulator).then(|| (Some(x), Get::Install { program: true, cores: vec![] }))
            }).unwrap_or((None, Get::Nothing)),
        };
        let key = player.map(|x| x.emulator.clone()).unwrap_or_default();
        if let Some(o) = out.iter_mut().find(|o| o.key == key && !key.is_empty()) {
            o.systems.push(p.name.clone());
            if let (Get::Install { cores, .. }, Get::Install { cores: more, .. }) = (&mut o.get, get) { cores.extend(more.into_iter().filter(|c| !cores.contains(c)).collect::<Vec<_>>()) }
            continue;
        }
        let name = match player { Some(x) if x.emulator == "retroarch" => "RetroArch".into(), Some(x) => x.name.clone(), None => p.name.clone() };
        let note = RELEASES.iter().find(|r| r.0 == key).map_or("", |r| r.4);
        out.push(Offer { key, name, systems: vec![p.name.clone()], get, note });
    }
    out
}

/// Returns the program's exe when one was installed. `exe` is the RetroArch that is set up already, if any.
pub fn install(o: &Offer, emulators: &Path, exe: Option<&Path>, say: &dyn Fn(String)) -> Result<Option<PathBuf>> {
    let Get::Install { program, cores } = &o.get else { return Ok(None) };
    std::fs::create_dir_all(emulators).with_context(|| format!("create {}", emulators.display()))?;
    let part = archive::Staging::new(emulators, "download")?;
    let mut new = None;
    if *program {
        let folder = platforms::folder_of(&o.key).context("unknown emulator")?;
        ensure!(!emulators.join(folder).exists(), "{} is already there. Choose its program in Settings > Emulators, or delete that folder", emulators.join(folder).display());
        say(format!("Downloading {}", o.name));
        let from = fetch(&o.key, &part.0)?;
        say(format!("Unpacking {}", o.name));
        let places = Places { emulators: emulators.into(), ..Default::default() };
        let p = Program { from, name: folder.into(), kind: Kind::Emulator(o.key.clone()), take: true, note: None };
        new = Some(downloads::place(&p, &places)?.with_context(|| format!("{} holds no program that Chrysalis knows", o.name))?);
    }
    let dir = new.as_deref().or(exe).and_then(Path::parent).map(|d| d.join("cores"));
    for c in cores {
        let dir = dir.as_deref().context("RetroArch was not found")?;
        say(format!("Downloading the {c} core"));
        let zip = part.0.join(format!("{c}.zip"));
        update::download(&format!("{RETROARCH}/nightly/windows/x86_64/latest/{c}_libretro.dll.zip"), &zip, None, MAX_SIZE)?;
        std::fs::create_dir_all(dir)?;
        archive::extract(&zip, dir)?;
    }
    Ok(new)
}

fn fetch(key: &str, dir: &Path) -> Result<PathBuf> {
    if key == "retroarch" {
        let tag = update::latest("libretro/RetroArch")?.context("RetroArch has no release")?.tag_name;
        let version = tag.trim_start_matches('v');
        ensure!(!version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.'), "RetroArch's release has an unknown version");
        let to = dir.join("RetroArch.7z");
        update::download(&format!("{RETROARCH}/stable/{version}/windows/x86_64/RetroArch.7z"), &to, None, MAX_SIZE)?;
        return Ok(to);
    }
    let (_, repo, start, end, _) = RELEASES.iter().find(|r| r.0 == key).context("no known download")?;
    let release = update::latest(repo)?.with_context(|| format!("{repo} has no release"))?;
    let a = release.assets.iter().find(|a| a.name.starts_with(start) && a.name.ends_with(end)).with_context(|| format!("{repo} has no Windows download in its newest release"))?;
    ensure!(a.browser_download_url.starts_with(&format!("https://github.com/{repo}/")) && !a.name.contains(['/', '\\']), "{repo} has an unexpected download");
    let to = dir.join(&a.name);
    update::download(&a.browser_download_url, &to, a.sha256().as_deref(), MAX_SIZE)?;
    ensure!(std::fs::metadata(&to)?.len() == a.size, "The download is incomplete");
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Platform> { platforms::load(Path::new("/nonexistent")).0 }
    fn used(ids: &[&str]) -> BTreeSet<String> { ids.iter().map(|s| (*s).to_string()).collect() }

    #[test]
    fn offers_only_what_is_missing() {
        let all = all();
        let mut cfg = Config::default();
        let ask = |cfg: &Config, ids: &[&str], files: bool| missing(&all, &used(ids), cfg, |p| files || !p.to_string_lossy().contains("cores"));
        let got = ask(&cfg, &["snes", "nes", "wiiu", "gc", "wii", "switch"], false);
        let find = |k: &str| got.iter().find(|o| o.key == k).unwrap();
        assert!(matches!(&find("retroarch").get, Get::Install { program: true, cores } if cores.len() == 2));
        assert_eq!(find("cemu").get, Get::Install { program: true, cores: vec![] });
        assert!(find("dolphin").systems.len() == 2 && matches!(find("dolphin").get, Get::Page(_)));
        assert_eq!((find("").name.as_str(), &find("").get), ("Nintendo Switch", &Get::Nothing));
        cfg.emulators.insert("cemu".into(), "/c/Cemu.exe".into());
        cfg.emulators.insert("retroarch".into(), "/r/retroarch.exe".into());
        assert!(ask(&cfg, &["snes", "wiiu"], true).is_empty());
        assert!(matches!(&ask(&cfg, &["snes", "wiiu"], false)[..], [o] if o.get == Get::Install { program: false, cores: vec!["snes9x".into()] }));
    }

    /// Downloads all of them, so it needs the internet, `bsdtar` and about 1 GB.
    #[test]
    #[ignore = "downloads every emulator"]
    fn every_download_works() {
        let only = std::env::var("EMULATOR").ok();
        let t = tempfile::tempdir().unwrap();
        for key in RELEASES.iter().map(|r| r.0).chain(["retroarch"]).filter(|k| only.as_deref().is_none_or(|o| o == *k)) {
            let cores = if key == "retroarch" { vec!["snes9x".to_string()] } else { vec![] };
            let o = Offer { key: key.into(), name: key.into(), systems: vec![], get: Get::Install { program: true, cores }, note: "" };
            let exe = install(&o, t.path(), None, &|_| {}).unwrap_or_else(|e| panic!("{key}: {e:#}")).unwrap();
            println!("{key}: {}", exe.strip_prefix(t.path()).unwrap().display());
            assert!(key != "retroarch" || exe.with_file_name("cores").join("snes9x_libretro.dll").is_file());
        }
        assert!(!t.path().join(".download.part").exists());
    }
}
