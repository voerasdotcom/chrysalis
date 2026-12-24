use super::read_text;
use crate::model::*;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// Ok(vec![]) when the store is not installed.
pub fn scan() -> Result<Vec<Found>> {
    match manifest_dir() {
        Some(dir) => scan_dir(&dir),
        None => Ok(vec![]),
    }
}

#[cfg(windows)]
fn manifest_dir() -> Option<PathBuf> {
    std::env::var_os("ProgramData").map(|p| PathBuf::from(p).join(r"Epic\EpicGamesLauncher\Data\Manifests"))
}
#[cfg(not(windows))]
fn manifest_dir() -> Option<PathBuf> { None }

#[derive(serde::Deserialize, Default)]
#[serde(default)]
#[allow(non_snake_case)]
struct Item {
    DisplayName: String,
    InstallLocation: String,
    AppName: String,
    CatalogNamespace: String,
    CatalogItemId: String,
    MainGameAppName: String,
    AppCategories: Vec<String>,
    bIsIncompleteInstall: bool,
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// None for DLC, unfinished installs and things that are not games.
fn parse(json: &str) -> Result<Option<Found>> {
    let i: Item = serde_json::from_str(json)?;
    let has = |c: &str| i.AppCategories.iter().any(|x| x.eq_ignore_ascii_case(c));
    let dlc = has("addons") || (!i.MainGameAppName.is_empty() && i.MainGameAppName != i.AppName);
    let complete = [&i.DisplayName, &i.InstallLocation, &i.AppName, &i.CatalogNamespace, &i.CatalogItemId].iter().all(|s| !s.is_empty());
    if i.bIsIncompleteInstall || dlc || !has("games") || !complete { return Ok(None) }
    let dir = PathBuf::from(&i.InstallLocation);
    let url = format!("com.epicgames.launcher://apps/{}%3A{}%3A{}?action=launch&silent=true",
        encode(&i.CatalogNamespace), encode(&i.CatalogItemId), encode(&i.AppName));
    Ok(Some(Found {
        source: Source::Epic,
        source_key: i.AppName,
        title: i.DisplayName,
        platform: "windows".into(),
        launch: LaunchSpec { target: LaunchTarget::Shell(url), args: vec![], cwd: None, pre: None, post: None, track_dir: Some(dir.clone()), env: vec![] },
        install_dir: Some(dir),
    }))
}

fn scan_dir(dir: &Path) -> Result<Vec<Found>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).with_context(|| format!("read {}", dir.display())),
    };
    let mut out: Vec<Found> = vec![];
    for path in entries.flatten().map(|e| e.path()) {
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("item")) { continue }
        match read_text(&path, 4 << 20).and_then(|t| parse(&t)) {
            Ok(Some(f)) if out.iter().all(|o| o.source_key != f.source_key) => out.push(f),
            Ok(_) => {}
            Err(e) => log::warn!("{}: {e:#}", path.display()),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_only() {
        let tmp = tempfile::tempdir().unwrap();
        let item = |name: &str, main: &str, cats: &str, incomplete: bool| format!(
            r#"{{"DisplayName":"{name}","InstallLocation":"D:\\Epic\\{name}","AppName":"{name}","CatalogNamespace":"ns","CatalogItemId":"it","MainGameAppName":"{main}","AppCategories":[{cats}],"bIsIncompleteInstall":{incomplete},"Extra":1}}"#);
        let put = |f: &str, body: String| std::fs::write(tmp.path().join(f), body).unwrap();
        put("a.item", format!("\u{feff}{}", item("Game", "Game", r#""public","games""#, false)));
        put("b.item", item("Dlc", "Game", r#""games","addons""#, false));
        put("c.item", item("Half", "Half", r#""games""#, true));
        put("d.item", item("Engine", "", r#""engines""#, false));
        put("e.item", "{ broken".into());
        let got = scan_dir(tmp.path()).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].launch.target, LaunchTarget::Shell("com.epicgames.launcher://apps/ns%3Ait%3AGame?action=launch&silent=true".into()));
        assert!(scan_dir(&tmp.path().join("nope")).unwrap().is_empty());
    }
}
