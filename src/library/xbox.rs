use crate::model::*;
use anyhow::Result;
use regex::Regex;
use std::path::{Path, PathBuf};

/// Ok(vec![]) when the store is not installed.
#[cfg(windows)]
pub fn scan() -> Result<Vec<Found>> {
    use windows::Management::Deployment::PackageManager;
    use windows::core::HSTRING;
    // An empty user id means the current user, which needs no elevation.
    let packages = PackageManager::new()?.FindPackagesByUserSecurityId(&HSTRING::new())?;
    let mut out = vec![];
    for p in packages {
        // One broken package must not hide the rest.
        let one = || -> windows::core::Result<Option<Found>> {
            if p.IsFramework()? || p.IsResourcePackage()? { return Ok(None) }
            let dir = PathBuf::from(p.InstalledPath()?.to_os_string());
            let id = p.Id()?;
            let display = p.DisplayName().map(|s| s.to_string_lossy()).unwrap_or_default();
            Ok(read_package(&dir, &id.FamilyName()?.to_string_lossy(), &display, &id.Name()?.to_string_lossy()))
        };
        match one() {
            Ok(found) => out.extend(found),
            Err(e) => log::debug!("skipping a package: {e}"),
        }
    }
    Ok(out)
}
/// Ok(vec![]) when the store is not installed.
#[cfg(not(windows))]
pub fn scan() -> Result<Vec<Found>> { Ok(vec![]) }

/// Attributes of the first `<name ...>` element and the text that follows its opening tag.
pub(super) fn element<'a>(xml: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    let re = Regex::new(&format!(r#"<(?:\w+:)?{name}(?:\s(?:[^>"']|"[^"]*"|'[^']*')*)?/?>"#)).ok()?;
    let m = re.find(xml)?;
    Some((m.as_str(), xml.get(m.end()..)?))
}

pub(super) fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&").trim().to_owned()
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let re = Regex::new(&format!(r#"\s{name}\s*=\s*(?:"([^"]*)"|'([^']*)')"#)).ok()?;
    let c = re.captures(tag)?;
    Some(unescape(c.get(1).or_else(|| c.get(2))?.as_str()))
}

fn without_comments(xml: &str) -> String {
    Regex::new(r"(?s)<!--.*?-->").map(|re| re.replace_all(xml, "").into_owned()).unwrap_or_default()
}

/// Builds the entry from the two XML files. `display` is Windows' resolved package name.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse(manifest: &str, game_config: &str, family: &str, display: &str, name: &str, dir: &Path) -> Option<Found> {
    let (manifest, config) = (without_comments(manifest), without_comments(game_config));
    let app = attribute(element(&manifest, "Application")?.0, "Id").filter(|s| !s.is_empty())?;
    let shell = element(&config, "ShellVisuals").and_then(|(tag, _)| attribute(tag, "DefaultDisplayName"));
    let property = element(&manifest, "Properties")
        .and_then(|(_, rest)| element(rest, "DisplayName"))
        .and_then(|(_, rest)| rest.split('<').next())
        .map(unescape);
    // ms-resource: names only resolve inside Windows, which `display` has already done.
    let title = [Some(display.to_owned()), shell, property].into_iter().flatten()
        .find(|t| !t.trim().is_empty() && !t.starts_with("ms-resource:"))
        .unwrap_or_else(|| name.to_owned());
    Some(Found {
        source: Source::Xbox,
        source_key: family.to_owned(),
        title,
        platform: "windows".into(),
        launch: LaunchSpec { target: LaunchTarget::Aumid(format!("{family}!{app}")), args: vec![], cwd: None, pre: None, post: None, track_dir: Some(dir.to_path_buf()), env: vec![] },
        install_dir: Some(PathBuf::from(dir)),
    })
}

/// None for anything without MicrosoftGame.config, which is how games are told from apps.
#[cfg_attr(not(windows), allow(dead_code))]
fn read_package(dir: &Path, family: &str, display: &str, name: &str) -> Option<Found> {
    let read = |file: &str| super::read_text(&dir.join(file), 4 << 20).ok();
    parse(&read("AppxManifest.xml")?, &read("MicrosoftGame.config")?, family, display, name, dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_and_names() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = r#"<?xml version="1.0"?><Package><!-- <Application Id="Old"/> --><Properties><DisplayName>Ori &amp; Friends</DisplayName></Properties>
            <Applications><Application Id="Game" Executable="a>b.exe"><uap:VisualElements DisplayName="x"/></Application></Applications></Package>"#;
        std::fs::write(tmp.path().join("AppxManifest.xml"), manifest).unwrap();
        assert!(read_package(tmp.path(), "F_1", "", "pkg").is_none(), "no MicrosoftGame.config");
        let config: Vec<u8> = [0xFF, 0xFE].into_iter().chain(r#"<Game><ShellVisuals DefaultDisplayName="ms-resource:Name"/></Game>"#.encode_utf16().flat_map(u16::to_le_bytes)).collect();
        std::fs::write(tmp.path().join("MicrosoftGame.config"), config).unwrap();
        let f = read_package(tmp.path(), "F_1", "ms-resource:x", "pkg").unwrap();
        assert_eq!((f.title.as_str(), f.launch.target), ("Ori & Friends", LaunchTarget::Aumid("F_1!Game".into())));
        assert_eq!(read_package(tmp.path(), "F_1", "Shown", "pkg").unwrap().title, "Shown");
    }
}
