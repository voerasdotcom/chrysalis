//! Updates from this repository's GitHub releases. The installer is downloaded in the background, checked against the
//! SHA-256 that release.sh uploads next to it, and run when Chrysalis closes or when the user chooses "Install now".
//!
//! GitHub's API is not used: it allows 60 requests an hour for a whole home network, and other programs use them up too.
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;
use ureq::ResponseExt;

/// "owner/name", set by release.sh. A build made without it has no updater.
const REPO: Option<&str> = option_env!("GITHUB_REPOSITORY");
/// The Linux one is packed, because a downloaded file is not allowed to run there.
const INSTALLER: &str = if cfg!(windows) { "ChrysalisSetup.exe" } else { "ChrysalisSetup-linux-x86_64.tar.gz" };
const MAX_SIZE: u64 = 200 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Update { pub version: String, pub installer: PathBuf }

/// A file of a release. GitHub has no checksum for files uploaded before mid-2025.
#[derive(Debug, PartialEq)]
pub(crate) struct Asset { pub name: String, pub url: String, pub sha256: Option<String> }

/// Only an installed copy can be updated.
pub fn available() -> bool { REPO.is_some() && crate::setup::is_installed() }

fn numbers(v: &str) -> Option<[u32; 3]> {
    let n: Vec<u32> = v.trim_start_matches('v').split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    n.try_into().ok()
}

fn is_newer(tag: &str, current: &str) -> Result<bool> {
    let (Some(new), Some(now)) = (numbers(tag), numbers(current)) else { bail!("The release has an unknown version number") };
    Ok(new > now)
}

/// First word of a `sha256sum` file.
fn checksum_in(text: &str) -> Option<String> {
    text.split_whitespace().next().filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())).map(str::to_lowercase)
}

fn sha256(p: &Path) -> Result<String> {
    let (mut f, mut c, mut b) = (std::fs::File::open(p)?, ring::digest::Context::new(&ring::digest::SHA256), vec![0; 1 << 16]);
    loop { match f.read(&mut b)? { 0 => break, n => c.update(&b[..n]) } }
    Ok(c.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

fn page(url: &str) -> Result<ureq::http::Response<ureq::Body>> {
    let r = crate::scrape::agent().get(url).call().context("GitHub could not be reached")?;
    ensure!(r.status().is_success(), "GitHub answered {}", r.status());
    Ok(r)
}

/// Tag of a repository's newest release, from where GitHub's "latest" link leads. None when it has none.
pub(crate) fn latest(repo: &str) -> Result<Option<String>> {
    let r = page(&format!("https://github.com/{repo}/releases/latest"))?;
    Ok(r.get_uri().path().split_once("/releases/tag/").map(|(_, tag)| tag.to_owned()))
}

/// Files of a release, from the list that GitHub's release page loads.
pub(crate) fn assets(repo: &str, tag: &str) -> Result<Vec<Asset>> {
    Ok(assets_in(repo, &page(&format!("https://github.com/{repo}/releases/expanded_assets/{tag}"))?.body_mut().with_config().limit(4 << 20).read_to_string()?))
}

fn assets_in(repo: &str, html: &str) -> Vec<Asset> {
    static HASH: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"sha256:([0-9a-f]{64})").ok());
    let start = format!("href=\"/{repo}/releases/download/").to_lowercase();
    html.split("<li").filter_map(|li| {
        // GitHub ignores case in repository names.
        let at = li.to_ascii_lowercase().find(&start)? + "href=\"".len();
        let path = li.get(at..)?.split('"').next()?;
        let sha256 = HASH.as_ref()?.captures(li).map(|c| c[1].to_owned());
        Some(Asset { name: path.rsplit('/').next()?.to_owned(), url: format!("https://github.com{path}"), sha256 })
    }).collect()
}

/// Over HTTPS only. `hash` is the expected SHA-256 in lower case.
pub(crate) fn download(url: &str, to: &Path, hash: Option<&str>, max: u64) -> Result<()> {
    let mut r = crate::scrape::agent().get(url).config().timeout_global(Some(Duration::from_secs(1800))).build().call().context("The download could not be started")?;
    ensure!(r.status().is_success(), "The server answered {}", r.status());
    let mut f = std::fs::File::create(to)?;
    std::io::copy(&mut r.body_mut().with_config().limit(max).reader(), &mut f).context("The download stopped")?;
    f.flush()?;
    f.sync_all()?;
    drop(f);
    if let Some(h) = hash { ensure!(sha256(to)? == h, "The download is damaged") }
    Ok(())
}

/// Downloads a newer version if there is one. Returns None when this is the newest.
pub fn check(dir: &Path) -> Result<Option<Update>> {
    let repo = REPO.context("This build has no updater")?;
    let Some(tag) = latest(repo)? else { return Ok(None) };
    if !is_newer(&tag, env!("CARGO_PKG_VERSION"))? { return Ok(None) }
    let version = tag.trim_start_matches('v').to_owned();
    let url = format!("https://github.com/{repo}/releases/download/{tag}/{INSTALLER}");
    let hash = checksum_in(&page(&format!("{url}.sha256"))?.body_mut().with_config().limit(1 << 10).read_to_string()?).context("The release has no checksum")?;
    let dir = dir.join("update");
    let installer = dir.join(format!("ChrysalisSetup-{version}.{}", if cfg!(windows) { "exe" } else { "tar.gz" }));
    if sha256(&installer).is_ok_and(|h| h == hash) { return Ok(Some(Update { version, installer })) }
    // Only this module writes here: earlier installers and broken downloads.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let part = installer.with_extension("part");
    download(&url, &part, Some(&hash), MAX_SIZE)?;
    std::fs::rename(&part, &installer)?;
    Ok(Some(Update { version, installer }))
}

/// Starts the installer, which waits for this program to close.
pub fn install(u: &Update, relaunch: bool) -> Result<()> {
    #[cfg(windows)]
    let mut c = std::process::Command::new(&u.installer);
    #[cfg(not(windows))]
    let mut c = std::process::Command::new(unpack(&u.installer)?);
    c.arg("--silent");
    if relaunch { c.arg("--relaunch"); }
    c.spawn().context("The update could not be started")?;
    Ok(())
}

#[cfg(not(windows))]
fn unpack(p: &Path) -> Result<PathBuf> {
    let dir = p.parent().context("no folder")?;
    let ok = std::process::Command::new("tar").arg("-xzf").arg(p).arg("-C").arg(dir).status().context("tar is not installed")?.success();
    ensure!(ok, "The update could not be unpacked");
    Ok(dir.join("ChrysalisSetup"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_versions_count() {
        assert!(is_newer("v0.10.0", "0.9.1").unwrap());
        for old in ["v0.9.1", "v0.8.9"] { assert!(!is_newer(old, "0.9.1").unwrap()) }
        assert!(is_newer("nightly", "0.9.1").is_err());
        assert_eq!(checksum_in(&format!("{}  ChrysalisSetup.exe\n", "aB".repeat(32))), Some("ab".repeat(32)));
        for bad in ["", "Not Found", "abc  ChrysalisSetup.exe"] { assert_eq!(checksum_in(bad), None) }
    }

    #[test]
    fn release_files() {
        let h = "ab".repeat(32);
        let html = format!(r#"<ul><li class="x"><a href="/A/b/releases/download/v1/one.zip" rel="nofollow">one</a><span>sha256:{h}</span><b value="sha256:{h}"></b></li>
            <li><a href="/A/b/releases/download/v1/two.7z">two</a></li><li><a href="/A/b/archive/refs/tags/v1.zip">Source</a></li><li><a href="https://evil.example/three.zip">x</a></li></ul>"#);
        let file = |name: &str, sha256| Asset { name: name.into(), url: format!("https://github.com/A/b/releases/download/v1/{name}"), sha256 };
        assert_eq!(assets_in("a/b", &html), [file("one.zip", Some(h)), file("two.7z", None)]);
    }

    #[test]
    fn checksum() {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), b"abc").unwrap();
        assert_eq!(sha256(f.path()).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    /// Needs a build made with GITHUB_REPOSITORY set and an older version than the latest release.
    #[test]
    #[ignore = "downloads the published release"]
    fn downloads_the_published_release() {
        let t = tempfile::tempdir().unwrap();
        let u = check(t.path()).unwrap().expect("a newer release");
        assert!(std::fs::metadata(&u.installer).unwrap().len() > 1 << 20);
        assert_eq!(check(t.path()).unwrap().unwrap().version, u.version, "the second check reuses the download");
    }
}
