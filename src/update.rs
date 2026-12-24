//! Updates from this repository's GitHub releases. The installer is downloaded in the background, checked against the
//! SHA-256 that GitHub publishes for it, and run when Chrysalis closes or when the user chooses "Install now".
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// "owner/name", set by release.sh. A build made without it has no updater.
const REPO: Option<&str> = option_env!("GITHUB_REPOSITORY");
const INSTALLER: &str = "ChrysalisSetup.exe";
const MAX_SIZE: u64 = 200 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Update { pub version: String, pub installer: PathBuf }

#[derive(Deserialize)]
struct Release { tag_name: String, assets: Vec<Asset> }
#[derive(Deserialize)]
struct Asset { name: String, browser_download_url: String, size: u64, digest: Option<String> }

/// Only an installed copy can be updated.
pub fn available() -> bool { REPO.is_some() && crate::setup::is_installed() }

fn numbers(v: &str) -> Option<[u32; 3]> {
    let n: Vec<u32> = v.trim_start_matches('v').split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    n.try_into().ok()
}

/// Asset and SHA-256 when the release is newer than `current`.
fn newer(r: &Release, current: &str) -> Result<Option<(String, String)>> {
    let (Some(new), Some(now)) = (numbers(&r.tag_name), numbers(current)) else { bail!("The release has an unknown version number") };
    if new <= now { return Ok(None) }
    let a = r.assets.iter().find(|a| a.name == INSTALLER).context("The release has no installer yet")?;
    ensure!(a.size <= MAX_SIZE && a.browser_download_url.starts_with("https://github.com/"), "The release has an unexpected installer");
    let hash = a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).filter(|h| h.len() == 64).context("The release has no checksum")?;
    Ok(Some((a.browser_download_url.clone(), hash.to_lowercase())))
}

fn sha256(p: &Path) -> Result<String> {
    let (mut f, mut c, mut b) = (std::fs::File::open(p)?, ring::digest::Context::new(&ring::digest::SHA256), vec![0; 1 << 16]);
    loop { match f.read(&mut b)? { 0 => break, n => c.update(&b[..n]) } }
    Ok(c.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads a newer version if there is one. Returns None when this is the newest.
pub fn check(dir: &Path) -> Result<Option<Update>> {
    let repo = REPO.context("This build has no updater")?;
    let http = crate::scrape::agent();
    let mut r = http.get(format!("https://api.github.com/repos/{repo}/releases/latest")).header("Accept", "application/vnd.github+json").call().context("GitHub could not be reached")?;
    if r.status() == 404 { return Ok(None) }
    ensure!(r.status().is_success(), "GitHub answered {}", r.status());
    let release: Release = r.body_mut().with_config().limit(1 << 20).read_json()?;
    let Some((url, hash)) = newer(&release, env!("CARGO_PKG_VERSION"))? else { return Ok(None) };
    let version = release.tag_name.trim_start_matches('v').to_owned();
    let dir = dir.join("update");
    let installer = dir.join(format!("ChrysalisSetup-{version}.exe"));
    if sha256(&installer).is_ok_and(|h| h == hash) { return Ok(Some(Update { version, installer })) }
    // Only this module writes here: earlier installers and broken downloads.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let part = installer.with_extension("part");
    let mut r = http.get(&url).config().timeout_global(Some(Duration::from_secs(1800))).build().call().context("The update could not be downloaded")?;
    ensure!(r.status().is_success(), "GitHub answered {}", r.status());
    let mut f = std::fs::File::create(&part)?;
    std::io::copy(&mut r.body_mut().with_config().limit(MAX_SIZE).reader(), &mut f)?;
    f.flush()?;
    f.sync_all()?;
    drop(f);
    ensure!(sha256(&part)? == hash, "The downloaded update is damaged");
    std::fs::rename(&part, &installer)?;
    Ok(Some(Update { version, installer }))
}

/// Starts the installer, which waits for this program to close.
pub fn install(u: &Update, relaunch: bool) -> Result<()> {
    let mut c = std::process::Command::new(&u.installer);
    c.arg("--silent");
    if relaunch { c.arg("--relaunch"); }
    c.spawn().context("The update could not be started")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_checked_releases_count() {
        let release = |tag: &str, digest: Option<&str>, url: &str| Release { tag_name: tag.into(), assets: vec![Asset { name: INSTALLER.into(), browser_download_url: url.into(), size: 9, digest: digest.map(Into::into) }] };
        let (hash, url) = (format!("sha256:{}", "aB".repeat(32)), "https://github.com/a/b/releases/download/v0.10.0/ChrysalisSetup.exe");
        assert_eq!(newer(&release("v0.10.0", Some(&hash), url), "0.9.1").unwrap(), Some((url.into(), "ab".repeat(32))));
        for old in ["v0.9.1", "v0.8.9"] { assert_eq!(newer(&release(old, Some(&hash), url), "0.9.1").unwrap(), None) }
        assert!(newer(&release("v1.0.0", None, url), "0.9.1").is_err(), "no checksum");
        assert!(newer(&release("v1.0.0", Some(&hash), "https://example.com/x.exe"), "0.9.1").is_err());
        assert!(newer(&release("nightly", Some(&hash), url), "0.9.1").is_err());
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
