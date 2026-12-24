//! Into the user's own folders, so it also works on SteamOS, where the system itself is read-only.
use super::*;
use crate::sys::desktop::{self, data_home, dialog};
use anyhow::{Context, ensure};
use std::{os::unix::fs::PermissionsExt, process::Command};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Adds a menu entry to Steam as a non-Steam game. SteamOS and systems built like it have it.
const TO_STEAM: &str = "steamos-add-to-steam";

struct Places { exe: PathBuf, menu: PathBuf, icon: PathBuf }

fn places() -> Result<Places> {
    let data = data_home()?;
    Ok(Places {
        exe: install_dir().context("Your home folder was not found")?.join("chrysalis"),
        menu: data.join("applications/chrysalis.desktop"), icon: data.join("icons/hicolor/256x256/apps/chrysalis.png"),
    })
}

fn put(p: &Path, data: &[u8]) -> Result<()> {
    fs::create_dir_all(p.parent().context("no folder")?)?;
    fs::write(p, data).with_context(|| format!("write {}", p.display()))
}

pub fn install(silent: bool, relaunch: bool) -> Result<()> {
    let p = places()?;
    let question = format!("Install Chrysalis {VERSION} for your user?\n\nProgram: {}\nIt also adds an entry to the application menu.", p.exe.display());
    // Without a dialog tool, starting setup is the answer.
    if !silent && dialog("--yesno", &question) == Some(false) { return Ok(()) }
    wait_closed()?;
    // The old version stays until the new one is complete.
    let (me, new) = (std::env::current_exe()?, p.exe.with_extension("new"));
    put(&new, &fs::read(&me)?)?;
    fs::File::open(&new)?.sync_all()?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    fs::rename(&new, &p.exe).context("The program could not be copied")?;
    put(&p.icon, include_bytes!("../../assets/chrysalis.png"))?;
    put(&p.menu, format!("{}Actions=uninstall;\n\n[Desktop Action uninstall]\nName=Uninstall Chrysalis\n{}\n", desktop::entry(&p.exe, ""), desktop::exec(&p.exe, " --uninstall")).as_bytes())?;
    if !silent && !added(&p) && dialog("--yesno", "Add Chrysalis to Steam, so you can start it in Game Mode?") == Some(true) {
        Command::new(TO_STEAM).arg(&p.menu).status().context("Chrysalis is installed, but could not be added to Steam")?;
    }
    if !silent || relaunch { Command::new(&p.exe).spawn().context("Chrysalis is installed but did not start")?; }
    Ok(())
}

/// Nothing to ask: Steam has no such tool here, or Chrysalis is in its list already.
fn added(p: &Places) -> bool {
    let tool = std::env::var_os("PATH").is_some_and(|v| std::env::split_paths(&v).any(|d| d.join(TO_STEAM).is_file()));
    let exe = p.exe.to_string_lossy().into_owned();
    let listed = || crate::library::steam::root().is_some_and(|r| fs::read_dir(r.join("userdata")).into_iter().flatten().flatten()
        .any(|u| fs::read(u.path().join("config/shortcuts.vdf")).is_ok_and(|b| String::from_utf8_lossy(&b).contains(&exe))));
    !tool || listed()
}

pub fn uninstall(silent: bool) -> Result<()> {
    ensure!(is_installed(), "This copy of Chrysalis was not installed, so there is nothing to remove");
    if !silent && dialog("--yesno", "Remove Chrysalis?\n\nYour games, library and settings stay. If you added it to Steam, remove it there yourself.") == Some(false) { return Ok(()) }
    wait_closed()?;
    desktop::set_start_with_windows(false)?;
    let p = places()?;
    for f in [&p.menu, &p.icon, &p.exe] { if let Err(e) = fs::remove_file(f) && e.kind() != std::io::ErrorKind::NotFound { return Err(e).with_context(|| format!("remove {}", f.display())) } }
    Ok(())
}
