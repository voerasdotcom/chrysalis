//! Zip, 7z and rar files. Zips are read here; the others go through the `tar` program that ships with Windows 11.
use super::watched;
use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn is_archive(p: &Path) -> bool { matches!(watched::extension(p).as_str(), "zip" | "7z" | "rar") }
fn is_zip(p: &Path) -> bool { watched::extension(p) == "zip" }
pub fn open_zip(p: &Path) -> Result<zip::ZipArchive<BufReader<File>>> { Ok(zip::ZipArchive::new(BufReader::new(File::open(p)?))?) }

/// Runs without a console window.
pub(super) fn quiet(exe: &Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(exe);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    c
}

fn tar(args: &[&str], archive: &Path) -> Command {
    #[cfg(windows)]
    let mut c = quiet(&Path::new(&std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join(r"System32\tar.exe"));
    #[cfg(not(windows))]
    let mut c = Command::new("bsdtar");
    // A wrong password makes it fail on locked archives instead of waiting for someone to type one.
    c.args(["--passphrase", "-"]).args(args).arg("-f").arg(archive).stdin(Stdio::null()).stderr(Stdio::null());
    c
}

/// Path inside the archive and, for a zip, the size of every file.
pub fn names(p: &Path) -> Result<Vec<(PathBuf, Option<u64>)>> {
    if is_zip(p) {
        let mut z = open_zip(p)?;
        let mut out = vec![];
        for i in 0..z.len() {
            let e = z.by_index_raw(i)?;
            if !e.is_dir() { out.push((e.name().into(), Some(e.size()))) }
        }
        return Ok(out);
    }
    let r = tar(&["-t"], p).output()?;
    ensure!(r.status.success(), "{} cannot be read", p.display());
    Ok(String::from_utf8_lossy(&r.stdout).lines().filter(|l| !l.is_empty() && !l.ends_with('/')).map(|l| (l.into(), None)).collect())
}

/// The first bytes of the first file in a 7z or rar.
pub fn start(p: &Path, len: u64) -> Result<Vec<u8>> {
    let mut child = tar(&["-x", "-O"], p).stdout(Stdio::piped()).spawn()?;
    let mut v = vec![];
    let r = child.stdout.take().context("no output")?.take(len).read_to_end(&mut v);
    let _ = child.kill();
    let _ = child.wait();
    r?;
    Ok(v)
}

/// A folder that disappears again, whatever happens. The leading dot keeps scans out of it.
pub struct Staging(pub PathBuf);
impl Staging {
    pub fn new(parent: &Path, name: &str) -> Result<Self> {
        let dir = parent.join(format!(".{name}.part"));
        ensure!(!dir.exists(), "{} is in the way. Delete it if nothing else is being imported", dir.display());
        fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        Ok(Self(dir))
    }
}
impl Drop for Staging {
    fn drop(&mut self) { if self.0.exists() && let Err(e) = fs::remove_dir_all(&self.0) { log::warn!("{} not removed: {e}", self.0.display()) } }
}

/// Neither reader writes outside `dir`: `zip` checks every path, and `tar` refuses `..` and absolute ones by default.
pub fn extract(p: &Path, dir: &Path) -> Result<()> {
    if is_zip(p) { return open_zip(p)?.extract(dir).context("the zip could not be unpacked") }
    let ok = tar(&["-x"], p).arg("-C").arg(dir).stdout(Stdio::null()).status()?.success();
    if !ok { bail!("the archive could not be unpacked. It may be damaged or need a password") }
    Ok(())
}
