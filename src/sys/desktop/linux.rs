use super::*;
use anyhow::Context;
use std::{os::unix::fs::MetadataExt, path::{Path, PathBuf}, process::{Command, Stdio}};

/// The desktop is always there. In SteamOS' Game Mode, Steam is behind this window.
pub fn ensure_shell() -> Result<()> { Ok(()) }
/// Wayland lets no program bring another one to the front, so the second copy only ends.
pub fn activate_existing() -> Result<()> { Ok(()) }
pub fn alert(text: &str) { dialog("--error", text); }

/// Shows a question ("--yesno") or an error with what the desktop has. None when there is neither KDE's nor GNOME's tool.
pub fn dialog(kind: &str, text: &str) -> Option<bool> {
    let show = |c: &mut Command| c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().ok().map(|s| s.success());
    show(Command::new("kdialog").args(["--title", "Chrysalis", kind, text]))
        .or_else(|| show(Command::new("zenity").args(["--title=Chrysalis", if kind == "--yesno" { "--question" } else { kind }, "--no-markup", &format!("--text={text}")])))
}
pub fn restore_focus(_hwnd: isize) -> Result<()> { Ok(()) }
pub fn foreground() -> isize { 0 }
pub fn take_focus(_hwnd: isize) {}
pub fn system_theme() -> Option<(u32, bool)> { None }

fn home() -> Result<PathBuf> { std::env::home_dir().context("Your home folder was not found") }
fn folder(var: &str, usual: &str) -> Result<PathBuf> { Ok(match std::env::var_os(var).filter(|v| Path::new(v).is_absolute()) { Some(d) => d.into(), None => home()?.join(usual) }) }
pub fn data_home() -> Result<PathBuf> { folder("XDG_DATA_HOME", ".local/share") }

/// A menu or autostart entry for this program.
pub fn entry(exe: &Path, args: &str) -> String {
    format!("[Desktop Entry]\nType=Application\nName=Chrysalis\nComment=Game frontend for handhelds\n{}\nIcon=chrysalis\nCategories=Game;\nTerminal=false\n", exec(exe, args))
}
pub fn exec(exe: &Path, args: &str) -> String {
    // Quoting rules of the Desktop Entry Specification.
    let exe: String = exe.to_string_lossy().chars().flat_map(|c| match c { '"' | '`' | '$' | '\\' => vec!['\\', '\\', c], '%' => vec!['%', '%'], c => vec![c] }).collect();
    format!("Exec=\"{exe}\"{args}")
}

pub fn set_start_with_windows(on: bool) -> Result<()> {
    let file = folder("XDG_CONFIG_HOME", ".config")?.join("autostart/chrysalis.desktop");
    if on {
        std::fs::create_dir_all(file.parent().context("no folder")?)?;
        return Ok(std::fs::write(file, entry(&std::env::current_exe()?, " --autostart"))?);
    }
    match std::fs::remove_file(file) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()), _ => Ok(()) }
}

pub fn recycle(path: &Path) -> Result<()> { trash(path, &data_home()?.join("Trash")) }

/// The Trash Specification's home trash. Other drives are refused, because moving there would copy everything.
fn trash(path: &Path, bin: &Path) -> Result<()> {
    let path = std::path::absolute(path)?;
    let (files, info) = (bin.join("files"), bin.join("info"));
    for d in [&files, &info] { std::fs::create_dir_all(d)? }
    ensure!(std::fs::symlink_metadata(&path)?.dev() == std::fs::metadata(&files)?.dev(), "{} is on another drive than the trash. Delete it yourself", path.display());
    let name = path.file_name().context("no file name")?.to_string_lossy().into_owned();
    let from: String = path.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
    let note = format!("[Trash Info]\nPath={from}\nDeletionDate={}\n", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S"));
    for i in 1..1000 {
        let name = if i == 1 { name.clone() } else { format!("{name}.{i}") };
        let info = info.join(format!("{name}.trashinfo"));
        // Creating the note claims the name.
        match std::fs::File::create_new(&info) {
            Ok(mut f) => std::io::Write::write_all(&mut f, note.as_bytes())?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
        let to = files.join(&name);
        let moved = if to.exists() { Err(anyhow::anyhow!("The trash is in disorder")) } else { std::fs::rename(&path, &to).map_err(Into::into) };
        if moved.is_err() { let _ = std::fs::remove_file(&info); }
        return moved;
    }
    anyhow::bail!("The trash is full of files with this name")
}

pub(super) fn open(uri: &str) -> Result<()> {
    let mut c = Command::new("xdg-open").arg(uri).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().context("xdg-open is not installed")?;
    // Someone has to collect it when it ends.
    std::thread::spawn(move || c.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trash_keeps_everything() {
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("Trash");
        for text in ["one", "two"] {
            let f = t.path().join("a b.zip");
            std::fs::write(&f, text).unwrap();
            trash(&f, &bin).unwrap();
            assert!(!f.exists());
        }
        let read = |p: &str| std::fs::read_to_string(bin.join(p)).unwrap();
        assert_eq!((read("files/a b.zip"), read("files/a b.zip.2")), ("one".into(), "two".into()));
        assert!(read("info/a b.zip.trashinfo").contains("/a%20b.zip\nDeletionDate="));
        assert!(trash(&t.path().join("gone"), &bin).is_err());
        assert_eq!(std::fs::read_dir(bin.join("info")).unwrap().count(), 2);
    }
    #[test]
    fn entries_quote_the_path() { assert!(entry(Path::new("/a b/$x/100%"), " --autostart").contains("Exec=\"/a b/\\\\$x/100%%\" --autostart\n")) }
}
