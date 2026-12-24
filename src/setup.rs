//! The installer is this program under another name: `ChrysalisSetup*` copies itself to the user's Programs folder,
//! adds shortcuts and an entry in "Installed apps", and starts the copy. Nothing here needs administrator rights.
//! `--silent` asks nothing (updates), `--relaunch` starts the new version afterwards, `--uninstall` removes it again.
use crate::app::Paths;
use anyhow::{Result, bail};
use std::{fs, path::{Path, PathBuf}, time::{Duration, Instant}};

fn is_setup(exe: &Path) -> bool { exe.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase().starts_with("chrysalissetup")) }

pub fn install_dir() -> Option<PathBuf> {
    if cfg!(windows) { return std::env::var_os("LOCALAPPDATA").map(|d| Path::new(&d).join("Programs").join("Chrysalis")) }
    // Some systems have /home as a link, and a running program only knows its real path.
    let dir = std::env::home_dir()?.join(".local/bin");
    Some(dir.canonicalize().unwrap_or(dir))
}

/// This copy was installed, so updates know what to replace.
pub fn is_installed() -> bool { std::env::current_exe().ok().zip(install_dir()).is_some_and(|(e, d)| e.parent() == Some(d.as_path())) }

/// True when this run was setup's and the app must not start.
pub fn run() -> Result<bool> {
    let has = |flag: &str| std::env::args().any(|a| a == flag);
    if has("--uninstall") { os::uninstall(has("--silent"))?; return Ok(true) }
    if !is_setup(&std::env::current_exe()?) { return Ok(false) }
    os::install(has("--silent"), has("--relaunch"))?;
    Ok(true)
}

/// The running app holds this lock until it has closed.
fn wait_closed() -> Result<()> {
    let Some(lock) = Paths::new().ok().map(|p| p.dir).map(|d| d.join("instance.lock")).filter(|p| p.exists()) else { return Ok(()) };
    let start = Instant::now();
    while !fs::File::open(&lock).is_ok_and(|f| f.try_lock().is_ok()) {
        if start.elapsed() > Duration::from_secs(20) { bail!("Chrysalis is still running. Close it, then try again") }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

#[cfg(not(windows))]
#[path = "setup/linux.rs"]
mod os;

#[cfg(windows)]
mod os {
    use super::*;
    use crate::sys::desktop;
    use anyhow::{Context, ensure};
    use std::{os::windows::process::CommandExt, process::Command};
    use windows::Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::{Com::*, Registry::*, Threading::CREATE_NO_WINDOW}, UI::Shell::*, UI::WindowsAndMessaging::*};
    use windows::core::{GUID, HSTRING, Interface, w};

    const ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Chrysalis";
    const VERSION: &str = env!("CARGO_PKG_VERSION");

    fn ask(text: &str) -> bool { unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Chrysalis"), MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND) == IDYES } }

    fn data_dir() -> Option<PathBuf> { Paths::new().ok().map(|p| p.dir) }

    fn folder(id: &GUID) -> Result<PathBuf> {
        unsafe {
            let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
            let s = p.to_string();
            CoTaskMemFree(Some(p.0.cast()));
            Ok(s?.into())
        }
    }
    fn shortcuts() -> Result<[PathBuf; 2]> { Ok([folder(&FOLDERID_Programs)?.join("Chrysalis.lnk"), folder(&FOLDERID_Desktop)?.join("Chrysalis.lnk")]) }

    fn shortcut(at: &Path, exe: &Path, icon: &Path) -> Result<()> {
        let _com = desktop::Sta::new();
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(exe))?;
            link.SetIconLocation(&HSTRING::from(icon), 0)?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)?;
        }
        Ok(())
    }

    fn entry(name: &str, value: &str) -> Result<()> {
        let v: Vec<u16> = value.encode_utf16().chain([0]).collect();
        Ok(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(ENTRY), &HSTRING::from(name), REG_SZ.0, Some(v.as_ptr().cast()), v.len() as u32 * 2) }.ok()?)
    }
    fn number(name: &str, value: u32) -> Result<()> {
        Ok(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(ENTRY), &HSTRING::from(name), REG_DWORD.0, Some((&raw const value).cast()), 4) }.ok()?)
    }

    pub fn install(silent: bool, relaunch: bool) -> Result<()> {
        let dir = install_dir().context("Your user folder was not found")?;
        if !silent && !ask(&format!("Install Chrysalis {VERSION} for your Windows user?\n\nFolder: {}\nIt also adds shortcuts to the Start menu and the desktop.", dir.display())) { return Ok(()) }
        wait_closed()?;
        fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        let (me, exe, icon) = (std::env::current_exe()?, dir.join("chrysalis.exe"), dir.join("chrysalis.ico"));
        // The old version stays until the new one is complete.
        let new = dir.join("chrysalis.new");
        fs::copy(&me, &new).context("The program could not be copied")?;
        fs::File::options().write(true).open(&new)?.sync_all()?;
        ensure!(fs::metadata(&new)?.len() == fs::metadata(&me)?.len(), "The program was not copied completely");
        // Windows keeps the old exe busy a little longer than the lock, and virus scanners may hold it too.
        let start = Instant::now();
        while let Err(e) = fs::rename(&new, &exe) {
            if start.elapsed() > Duration::from_secs(20) {
                let _ = fs::remove_file(&new);
                return Err(e).context("The old version could not be replaced. Close Chrysalis, then try again");
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        fs::write(&icon, include_bytes!("../assets/chrysalis.ico"))?;
        let [start, desk] = shortcuts()?;
        shortcut(&start, &exe, &icon)?;
        // An update must not bring back a desktop shortcut the user deleted.
        if !silent { shortcut(&desk, &exe, &icon)? }
        for (n, v) in [("DisplayName", "Chrysalis".into()), ("DisplayVersion", VERSION.to_owned()), ("Publisher", "Chrysalis".into()), ("DisplayIcon", icon.display().to_string()),
            ("InstallLocation", dir.display().to_string()), ("UninstallString", format!("\"{}\" --uninstall", exe.display())), ("QuietUninstallString", format!("\"{}\" --uninstall --silent", exe.display()))] { entry(n, &v)? }
        for (n, v) in [("NoModify", 1), ("NoRepair", 1), ("EstimatedSize", (fs::metadata(&exe)?.len() / 1024) as u32)] { number(n, v)? }
        if !silent || relaunch { Command::new(&exe).current_dir(&dir).spawn().context("Chrysalis is installed but did not start")?; }
        Ok(())
    }

    pub fn uninstall(silent: bool) -> Result<()> {
        ensure!(is_installed(), "This copy of Chrysalis was not installed, so there is nothing to remove");
        let riced = data_dir().is_some_and(|d| crate::sys::rice::is_applied(&d));
        let note = if riced { "\n\nWindows still has desktop changes made by Chrysalis. To undo them, choose No and use Restore Stock Windows in Settings first." } else { "" };
        if !silent && !ask(&format!("Remove Chrysalis?\n\nYour games, library and settings stay on this PC.{note}")) { return Ok(()) }
        wait_closed()?;
        for s in shortcuts()? { let _ = fs::remove_file(s); }
        desktop::set_start_with_windows(false)?;
        let r = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(ENTRY)) };
        if r != ERROR_FILE_NOT_FOUND { r.ok()? }
        // A running program can't delete itself, so a command does it a moment later. Only installed files go.
        let dir = install_dir().context("Your user folder was not found")?;
        let d = dir.display();
        Command::new("cmd.exe").raw_arg(format!("/d /c ping -n 3 127.0.0.1 >nul & del /q \"{d}\\chrysalis.exe\" \"{d}\\chrysalis.ico\" \"{d}\\chrysalis.new\" & rmdir \"{d}\"")).current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW.0).spawn().context("The program folder could not be removed")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_setup_names_install() {
        for n in ["ChrysalisSetup.exe", "ChrysalisSetup (1).exe", "chrysalissetup-0.2.0.exe"] { assert!(is_setup(Path::new(n))) }
        for n in ["chrysalis.exe", "setup.exe"] { assert!(!is_setup(Path::new(n))) }
    }
}
