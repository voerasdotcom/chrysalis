//! Mii faces in Azahar. Games such as Tomodachi Life draw them with a system file of the 3DS. Azahar's own stand-in for it has no
//! face art, so every face is a crossed-out square. The file is Nintendo's, so it can only come from the user: from the folder of an
//! older emulator, or from their console, which runs Azahar's setup tool and sends it over the network.
use super::{archive::Staging, downloads::copy_dir};
use crate::model::*;
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

pub const TOOL: &str = "https://github.com/azahar-emu/ArticSetupTool";
const TITLE: &str = "nand/00000000000000000000000000000000/title/0004009b/00010202";
/// Data folders of Azahar and of the emulators it grew out of.
const FOLDERS: [&str; 3] = if cfg!(windows) { ["Azahar", "Lime3DS", "Citra"] } else { ["azahar-emu", "lime3ds-emu", "citra-emu"] };

#[derive(Clone, Debug, PartialEq)]
pub enum Faces { Ready, /// An older emulator's data folder has them.
    In(PathBuf), Missing }

fn azahar(g: &Game) -> Option<&Path> {
    let LaunchTarget::Exe(exe) = &g.launch.target else { return None };
    (g.platform == "n3ds" && exe.file_name()?.to_string_lossy().to_lowercase().contains("azahar")).then_some(exe)
}

/// The game runs in an emulator this is about.
pub fn concerns(g: &Game) -> bool { azahar(g).is_some() }

fn data() -> Option<PathBuf> {
    if cfg!(windows) { return std::env::var_os("APPDATA").map(PathBuf::from) }
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| Some(std::env::home_dir()?.join(".local/share")))
}

/// None if the game does not run in Azahar.
pub fn look(g: &Game) -> Option<Faces> { Some(faces(&own(azahar(g)?, &data()?), &data()?)) }

/// Azahar keeps everything in a `user` folder beside it if there is one. A Flatpak has a data folder of its own.
fn own(exe: &Path, data: &Path) -> PathBuf {
    if let Some((id, home)) = super::platforms::flatpak_app(exe).zip(std::env::home_dir()) { return home.join(".var/app").join(id).join("data").join(FOLDERS[0]) }
    Some(exe.with_file_name("user")).filter(|p| p.is_dir()).unwrap_or_else(|| data.join(FOLDERS[0]))
}

fn has(base: &Path) -> bool { std::fs::read_dir(base.join(TITLE).join("content")).is_ok_and(|d| d.flatten().any(|e| super::watched::extension(&e.path()) == "app")) }

fn faces(own: &Path, data: &Path) -> Faces {
    if has(own) { return Faces::Ready }
    FOLDERS.iter().map(|f| data.join(f)).find(|f| f != own && has(f)).map_or(Faces::Missing, Faces::In)
}

/// Copies the file from an older emulator. The original stays.
pub fn copy(g: &Game, from: &Path) -> Result<()> {
    let base = own(azahar(g).context("This game does not run in Azahar")?, &data().context("no data folder")?);
    copy_to(&base, from)
}

fn copy_to(base: &Path, from: &Path) -> Result<()> {
    let to = base.join(TITLE);
    ensure!(!has(base), "Azahar has the Mii faces already");
    let above = to.parent().context("no folder")?;
    std::fs::create_dir_all(above)?;
    let part = Staging::new(above, "mii")?;
    copy_dir(&from.join(TITLE), &part.0.join("new"))?;
    // Without a program file it is only a leftover, but it is not ours to delete.
    if to.exists() { std::fs::rename(&to, above.join("00010202.old")).context("An incomplete copy is in the way")? }
    Ok(std::fs::rename(part.0.join("new"), &to)?)
}

/// An IPv4 address, with or without a port, as the setup tool shows it.
fn address(s: &str) -> Option<String> {
    let s = s.trim();
    (s.parse::<std::net::Ipv4Addr>().is_ok() || s.parse::<std::net::SocketAddrV4>().is_ok()).then(|| s.to_owned())
}

/// Starts Azahar's own setup, which asks the 3DS at `at` for its system files.
pub fn connect(g: &Game, at: &str) -> Result<()> {
    let exe = azahar(g).context("This game does not run in Azahar")?;
    let at = address(at).context("That is not an address. It looks like 192.168.1.20")?;
    std::process::Command::new(exe).arg(format!("articinio://{at}")).current_dir(exe.parent().context("no folder")?).spawn().context("Azahar could not be started")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_and_copies_the_system_file() {
        let t = tempfile::tempdir().unwrap();
        let (exe, data) = (t.path().join("emu/azahar.exe"), t.path().join("data"));
        let put = |base: &Path, file: &str| { let d = base.join(TITLE).join("content"); fs::create_dir_all(&d).unwrap(); fs::write(d.join(file), file).unwrap() };
        let shared = own(&exe, &data);
        assert_eq!((shared.clone(), faces(&shared, &data)), (data.join(FOLDERS[0]), Faces::Missing));
        put(&shared, "00000000.tmd");
        assert_eq!(faces(&shared, &data), Faces::Missing, "a list of contents is not enough");
        let old = data.join(FOLDERS[2]);
        for f in ["00000000.tmd", "00000000.app"] { put(&old, f) }
        assert_eq!(faces(&shared, &data), Faces::In(old.clone()));
        copy_to(&shared, &old).unwrap();
        assert_eq!(faces(&shared, &data), Faces::Ready);
        assert!(has(&old) && shared.join(TITLE).with_file_name("00010202.old/content/00000000.tmd").is_file(), "nothing is lost");
        assert!(copy_to(&shared, &old).is_err(), "never over a complete one");
        // A portable copy has a folder of its own.
        fs::create_dir_all(t.path().join("emu/user")).unwrap();
        let portable = own(&exe, &data);
        assert_eq!(portable, t.path().join("emu/user"));
        assert_eq!(faces(&portable, &data), Faces::In(shared));
    }

    #[test]
    fn only_addresses_are_passed_on() {
        for ok in ["192.168.1.20", " 10.0.0.7 ", "192.168.1.20:5543"] { assert_eq!(address(ok).as_deref(), Some(ok.trim())) }
        for bad in ["", "192.168.1", "300.1.1.1", "192.168.1.20:99999", "--dump-video", "a.b.c.d", "1.2.3.4 -x"] { assert_eq!(address(bad), None, "{bad}") }
    }
}
