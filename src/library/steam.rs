use super::{norm, read_text};
use crate::model::*;
use anyhow::{Context, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Ok(vec![]) when the store is not installed.
pub fn scan() -> Result<Vec<Found>> {
    match root() {
        Some(root) => scan_dir(&root),
        None => Ok(vec![]),
    }
}

#[cfg(windows)]
pub(crate) fn root() -> Option<PathBuf> {
    use super::registry::*;
    [(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath")]
        .into_iter()
        .filter_map(|(h, k, v)| string(h, k, v))
        .map(|s| PathBuf::from(s.replace('/', "\\")))
        .find(|p| p.is_dir())
}
#[cfg(not(windows))]
pub(crate) fn root() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    [".local/share/Steam", ".steam/steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam"].iter().map(|d| home.join(d)).find(|d| d.join("steamapps").is_dir())
}

#[derive(Debug, PartialEq)]
enum Vdf { Str(String), Obj(Vec<(String, Vdf)>) }

impl Vdf {
    fn entries(&self) -> &[(String, Vdf)] { match self { Vdf::Obj(v) => v, Vdf::Str(_) => &[] } }
    /// Keys are case-insensitive in Steam's files.
    fn get(&self, key: &str) -> Option<&Vdf> { self.entries().iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v) }
    fn str(&self, key: &str) -> Option<&str> { match self.get(key)? { Vdf::Str(s) => Some(s), Vdf::Obj(_) => None } }
}

#[derive(PartialEq)]
enum Token { Str(String), Open, Close }

fn tokens(text: &str) -> Vec<Token> {
    let mut out = vec![];
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '{' => out.push(Token::Open),
            '}' => out.push(Token::Close),
            '/' if it.peek() == Some(&'/') => { it.by_ref().find(|&c| c == '\n'); }
            // Platform conditionals such as [$WIN32].
            '[' => { it.by_ref().find(|&c| c == ']'); }
            '"' => {
                let mut s = String::new();
                let mut closed = false;
                while let Some(c) = it.next() {
                    match c {
                        '"' => { closed = true; break }
                        '\\' => match it.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(e @ ('\\' | '"')) => s.push(e),
                            Some(e) => s.extend(['\\', e]),
                            None => break,
                        },
                        c => s.push(c),
                    }
                }
                // A string cut off by truncation is not trustworthy.
                if closed { out.push(Token::Str(s)) }
            }
            c if c.is_whitespace() => {}
            c => {
                let mut s = String::from(c);
                while let Some(c) = it.next_if(|&c| !c.is_whitespace() && !matches!(c, '{' | '}' | '"')) { s.push(c) }
                out.push(Token::Str(s));
            }
        }
    }
    out
}

/// Keeps whatever was complete before a truncation or a syntax error.
fn parse(text: &str) -> Vdf {
    fn object(it: &mut std::vec::IntoIter<Token>, depth: u32) -> Vdf {
        let mut out = vec![];
        let mut key = None;
        while let Some(t) = it.next() {
            match t {
                Token::Close => break,
                Token::Str(s) => match key.take() { Some(k) => out.push((k, Vdf::Str(s))), None => key = Some(s) },
                // Real files nest about five deep; the limit keeps hostile input off the end of the stack.
                Token::Open if depth < 32 => { let v = object(it, depth + 1); if let Some(k) = key.take() { out.push((k, v)) } }
                Token::Open => break,
            }
        }
        Vdf::Obj(out)
    }
    object(&mut tokens(text).into_iter(), 0)
}

/// Library paths from libraryfolders.vdf, current (`"0" { "path" .. }`) or legacy (`"1" "D:\\Lib"`).
fn library_paths(text: &str) -> Vec<String> {
    let doc = parse(text);
    let Some(folders) = doc.get("libraryfolders") else { return vec![] };
    folders.entries().iter()
        .filter(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|(_, v)| match v { Vdf::Str(s) => Some(s.as_str()), Vdf::Obj(_) => v.str("path") })
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
}

struct App { id: u32, name: String, install_dir: String }

/// None unless the manifest describes a fully installed game.
fn manifest(text: &str) -> Option<App> {
    let doc = parse(text);
    let app = doc.get("AppState")?;
    let id: u32 = app.str("appid")?.parse().ok()?;
    let flags: u64 = app.str("StateFlags")?.parse().ok()?;
    let name = app.str("name")?.trim().to_owned();
    let install_dir = app.str("installdir")?.to_owned();
    // One plain folder name, so it cannot leave steamapps/common.
    let safe = !matches!(install_dir.as_str(), "" | "." | "..") && !install_dir.contains(['/', '\\', ':', '\0']);
    (flags & 4 != 0 && safe && !name.is_empty() && !is_tool(id, &name)).then_some(App { id, name, install_dir })
}

fn is_tool(id: u32, name: &str) -> bool {
    // Redistributables, SteamVR, Linux runtimes and Proton builds.
    const IDS: &[u32] = &[228980, 250820, 1070560, 1391110, 1628350, 4183110, 1493710, 2180100, 1826330, 1161040];
    let proton = name.strip_prefix("Proton ").is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit())
        || ["Experimental", "Hotfix", "Next", "EasyAntiCheat", "BattlEye"].iter().any(|w| rest.starts_with(w)));
    IDS.contains(&id) || proton || name.starts_with("Steam Linux Runtime") || name.starts_with("Steamworks Common")
}

/// Steam's own folder first, then every other library it lists that is reachable.
pub(crate) fn libraries(root: &Path) -> Result<Vec<PathBuf>> {
    let mut out = vec![root.to_path_buf()];
    let list = [root.join("steamapps/libraryfolders.vdf"), root.join("config/libraryfolders.vdf")].into_iter().find(|p| p.is_file());
    if let Some(list) = list {
        let mut seen = HashSet::from([norm(root)]);
        out.extend(library_paths(&read_text(&list, 4 << 20)?).into_iter().map(PathBuf::from).filter(|p| seen.insert(norm(p))));
    }
    Ok(out)
}

fn scan_dir(root: &Path) -> Result<Vec<Found>> {
    let mut out = vec![];
    let mut seen = HashSet::new();
    for (i, lib) in libraries(root)?.iter().enumerate() {
        let apps = lib.join("steamapps");
        let entries = match std::fs::read_dir(&apps) {
            Ok(e) => e,
            // A removed card or an unused library is not a failure of the whole store.
            Err(e) if i > 0 || e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).with_context(|| format!("read {}", apps.display())),
        };
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().to_lowercase();
            if !file.starts_with("appmanifest_") || !file.ends_with(".acf") { continue }
            let text = match read_text(&entry.path(), 1 << 20) {
                Ok(t) => t,
                Err(e) => { log::warn!("{e:#}"); continue }
            };
            let Some(app) = manifest(&text) else { continue };
            if !seen.insert(app.id) { continue }
            let dir = apps.join("common").join(&app.install_dir);
            out.push(Found {
                source: Source::Steam,
                source_key: app.id.to_string(),
                title: app.name,
                platform: "windows".into(),
                launch: LaunchSpec { target: LaunchTarget::Shell(format!("steam://rungameid/{}", app.id)), args: vec![], cwd: None, pre: None, post: None, track_dir: Some(dir.clone()), env: vec![] },
                install_dir: Some(dir),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acf(id: u32, name: &str, flags: u32, dir: &str) -> String {
        format!("\"AppState\"\n{{\n\t\"appid\"\t\"{id}\"\n\t\"name\"\t\"{name}\"\n\t\"StateFlags\"\t\"{flags}\"\n\t\"installdir\"\t\"{dir}\"\n\t\"UserConfig\" {{ \"a\" \"b\" }}\n}}\n")
    }

    #[test]
    fn vdf_tolerates_escapes_comments_and_truncation() {
        let v = parse("// c\n\"a\" { b \"x\\\\y \\\"q\\\"\" [$WIN32] \"c\" { \"d\" \"1\" } \"e\" \"cut");
        let a = v.get("A").unwrap();
        assert_eq!(a.str("b"), Some(r#"x\y "q""#));
        assert_eq!(a.get("c").unwrap().str("d"), Some("1"));
        assert_eq!(a.str("e"), None);
        parse(&"a{".repeat(100_000));
    }

    #[test]
    fn both_library_formats() {
        let new = r#""libraryfolders" { "0" { "path" "C:\\Steam" "apps" { "1" "2" } } "1" { "path" "D:\\Lib" } }"#;
        assert_eq!(library_paths(new), [r"C:\Steam", r"D:\Lib"]);
        let old = r#""LibraryFolders" { "TimeNextStatsReport" "123" "1" "E:\\Games" }"#;
        assert_eq!(library_paths(old), [r"E:\Games"]);
    }

    #[test]
    fn scans_installed_games_only() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, lib) = (tmp.path().join("steam"), tmp.path().join("lib"));
        for p in [&root, &lib] { std::fs::create_dir_all(p.join("steamapps")).unwrap() }
        let lp = lib.to_str().unwrap().replace('\\', "\\\\");
        std::fs::write(root.join("steamapps/libraryfolders.vdf"), format!("\"libraryfolders\" {{ \"1\" {{ \"path\" \"{lp}\" }} \"2\" {{ \"path\" \"/gone\" }} }}")).unwrap();
        let put = |dir: &Path, id: u32, name: &str, flags: u32, inst: &str| std::fs::write(dir.join(format!("steamapps/appmanifest_{id}.acf")), acf(id, name, flags, inst)).unwrap();
        put(&root, 620, "Portal 2", 4, "Portal 2");
        put(&root, 228980, "Steamworks Common Redistributables", 4, "Steamworks Shared");
        put(&root, 9, "Proton 9.0", 4, "Proton 9.0");
        put(&root, 10, "Downloading", 1026, "d");
        put(&root, 11, "Escape", 4, r"..\\..\\Windows");
        put(&lib, 70, "Proton Pulse", 6, "pp");
        let mut got = scan_dir(&root).unwrap();
        got.sort_by(|a, b| a.title.cmp(&b.title));
        assert_eq!(got.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), ["Portal 2", "Proton Pulse"]);
        assert_eq!(got[0].launch.target, LaunchTarget::Shell("steam://rungameid/620".into()));
        assert_eq!(got[0].launch.track_dir, Some(root.join("steamapps/common/Portal 2")));
    }
}
