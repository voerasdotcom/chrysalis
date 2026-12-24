//! Finding games. Scanners return `Found`; nothing here writes to the database.
use crate::{config::Config, model::*};
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

pub mod archive;
pub mod downloads;
pub mod emulators;
pub mod originals;
pub mod import;
pub mod epic;
pub mod gog;
pub mod noise;
pub mod mii;
pub mod platforms;
pub mod ports;
pub mod recomp;
pub mod shots;
pub mod smart;
pub mod steam;
pub mod watched;
pub mod wiiu;
pub mod xbox;

#[derive(Default, Debug)]
pub struct Scan {
    pub found: Vec<Found>,
    /// Sources that finished without error. See `Db::upsert_scan`.
    pub scanned: Vec<Source>,
    /// Watched roots that were reachable.
    pub under: Vec<PathBuf>,
    /// Shown to the user, one line each.
    pub errors: Vec<String>,
}

pub fn scan_all(cfg: &Config, roots: &[WatchedRoot], platforms: &[platforms::Platform], progress: &mut dyn FnMut(&str)) -> Scan {
    let mut out = Scan::default();
    type Store = fn() -> Result<Vec<Found>>;
    let stores: [(bool, Source, &str, Store); 4] = [
        (cfg.scan_steam, Source::Steam, "Steam", steam::scan),
        (cfg.scan_epic, Source::Epic, "Epic", epic::scan),
        (cfg.scan_gog, Source::Gog, "GOG", gog::scan),
        (cfg.scan_xbox, Source::Xbox, "Xbox", xbox::scan),
    ];
    for (enabled, source, name, scan) in stores {
        if !enabled { continue }
        progress(&format!("Scanning {name}"));
        match scan() {
            Ok(found) => { out.found.extend(found); out.scanned.push(source) }
            Err(e) => out.errors.push(one_line(name, &e)),
        }
    }
    let mut local = vec![];
    let mut all_finished = true;
    for root in roots {
        let shown = root.path.display().to_string();
        progress(&format!("Scanning {shown}"));
        if !root.path.is_dir() {
            out.errors.push(format!("{shown} is not available"));
            continue;
        }
        match watched::scan(root, &cfg.noise, platforms, cfg) {
            Ok(found) => { local.extend(found); out.under.push(root.path.clone()) }
            Err(e) => { all_finished = false; out.errors.push(one_line(&shown, &e)) }
        }
    }
    if all_finished && !out.under.is_empty() {
        out.scanned.extend([Source::Port, Source::Local, Source::Rom]);
    }
    merge(&mut out.found, local);
    out
}

fn one_line(what: &str, e: &anyhow::Error) -> String {
    format!("{what}: {e:#}").replace(['\r', '\n'], " ")
}

/// Adds watched-folder games, skipping those a store already found and repeats from overlapping roots.
fn merge(stores: &mut Vec<Found>, local: Vec<Found>) {
    let exe = |f: &Found| match &f.launch.target { LaunchTarget::Exe(p) => Some(norm(p)), _ => None };
    let dirs: Vec<String> = stores.iter().filter_map(|f| f.install_dir.as_deref().map(norm)).filter(|d| !d.is_empty()).collect();
    let exes: HashSet<String> = stores.iter().filter_map(exe).collect();
    let mut seen = HashSet::new();
    stores.extend(local.into_iter().filter(|f| {
        let inside = |p: &str| dirs.iter().any(|d| p == d || p.strip_prefix(d.as_str()).is_some_and(|r| r.starts_with('/')));
        let dup = f.install_dir.as_deref().is_some_and(|d| inside(&norm(d)))
            || exe(f).is_some_and(|e| exes.contains(&e) || inside(&e));
        !dup && seen.insert((f.source, f.source_key.clone()))
    }));
}

/// Comparison form of a Windows path: separators and case do not matter.
pub(crate) fn norm(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// Reads a whole file, refusing anything implausibly large. Handles UTF-8 and UTF-16 byte order marks.
pub(crate) fn read_text(path: &Path, max: u64) -> Result<String> {
    let mut bytes = vec![];
    std::fs::File::open(path).and_then(|f| f.take(max + 1).read_to_end(&mut bytes)).with_context(|| format!("read {}", path.display()))?;
    ensure!(bytes.len() as u64 <= max, "{} is too large", path.display());
    Ok(decode(&bytes))
}

pub(crate) fn decode(bytes: &[u8]) -> String {
    let utf16 = |b: &[u8], f: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b.chunks_exact(2).map(|c| f([c[0], c[1]])).collect::<Vec<_>>());
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Read-only registry access.
#[cfg(windows)]
pub(crate) mod registry {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::*;
    use windows::core::{HSTRING, PWSTR};
    pub use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    pub fn string(root: HKEY, key: &str, value: &str) -> Option<String> {
        let (key, value) = (HSTRING::from(key), HSTRING::from(value));
        let mut buf = vec![0u16; 4096];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: buf holds `size` bytes and both strings are NUL-terminated.
        let status = unsafe { RegGetValueW(root, &key, &value, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size)) };
        if status != ERROR_SUCCESS { return None }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(buf.get(..len)?))
    }

    /// Ok(vec![]) when the key does not exist.
    pub fn subkeys(root: HKEY, key: &str) -> anyhow::Result<Vec<String>> {
        let mut handle = HKEY::default();
        // SAFETY: handle is a valid out pointer; it is closed below.
        let status = unsafe { RegOpenKeyExW(root, &HSTRING::from(key), None, KEY_READ, &mut handle) };
        if status == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND { return Ok(vec![]) }
        anyhow::ensure!(status == ERROR_SUCCESS, "cannot open registry key {key} (error {})", status.0);
        let mut out = vec![];
        for i in 0..10_000 {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            // SAFETY: name holds `len` characters.
            let status = unsafe { RegEnumKeyExW(handle, i, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) };
            if status != ERROR_SUCCESS { break }
            out.push(String::from_utf16_lossy(name.get(..len as usize).unwrap_or_default()));
        }
        // SAFETY: opened above.
        let _ = unsafe { RegCloseKey(handle) };
        Ok(out)
    }
}

#[cfg(test)]
pub(crate) fn exe_found(source: Source, key: &str, exe: &str, dir: Option<&str>) -> Found {
    Found { source, source_key: key.into(), title: key.into(), platform: "windows".into(), install_dir: dir.map(Into::into),
        launch: LaunchSpec { target: LaunchTarget::Exe(exe.into()), args: vec![], cwd: None, pre: None, post: None, track_dir: None, env: vec![] } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watched_duplicates_of_store_games_are_dropped() {
        let mut found = vec![exe_found(Source::Gog, "1", r"D:\Games\A\a.exe", Some(r"D:\Games\A"))];
        merge(&mut found, vec![
            exe_found(Source::Local, "same-dir", "x.exe", Some("d:/games/a/")),
            exe_found(Source::Local, "same-exe", r"d:\games\a\A.EXE", None),
            exe_found(Source::Local, "sibling", r"D:\Games\AB\ab.exe", Some(r"D:\Games\AB")),
            exe_found(Source::Local, "sibling", r"D:\Games\AB\ab.exe", Some(r"D:\Games\AB")),
        ]);
        assert_eq!(found.iter().map(|f| f.source_key.as_str()).collect::<Vec<_>>(), ["1", "sibling"]);
    }

    #[test]
    fn unreachable_root_is_reported_and_marks_nothing() {
        let cfg = Config { scan_steam: false, scan_epic: false, scan_gog: false, scan_xbox: false, ..Default::default() };
        let root = WatchedRoot { id: 1, path: "/no/such/card".into(), rule: WatchRule { mode: ScanMode::Flat, platform: None, ignore: vec![], exe_override: Default::default() } };
        let s = scan_all(&cfg, &[root], &[], &mut |_| {});
        assert!(s.scanned.is_empty() && s.under.is_empty() && s.errors.len() == 1);
    }
}
