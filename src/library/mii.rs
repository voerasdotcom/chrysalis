//! Mii faces in Azahar. Games such as Tomodachi Life draw them with a system file of the 3DS. Azahar's own stand-in for it has no
//! face art, so every face is a crossed-out square. Only the user's console can supply the file, through Azahar's setup tool.
use crate::model::*;
use std::path::{Path, PathBuf};

pub const TOOL: &str = "https://github.com/azahar-emu/ArticSetupTool";

fn azahar(g: &Game) -> Option<&Path> {
    let LaunchTarget::Exe(exe) = &g.launch.target else { return None };
    (g.platform == "n3ds" && exe.file_stem()?.to_string_lossy().to_lowercase().starts_with("azahar")).then_some(exe)
}

/// The game runs in an emulator this is about.
pub fn concerns(g: &Game) -> bool { azahar(g).is_some() }

/// None if the game does not run in Azahar.
pub fn ready(g: &Game) -> Option<bool> {
    let data = if cfg!(windows) { std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Azahar")) }
        else { std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| Some(std::env::home_dir()?.join(".local/share"))).map(|d| d.join("azahar-emu")) };
    Some(has_faces(azahar(g)?, data.as_deref()))
}

/// Azahar keeps everything in a `user` folder beside it if there is one.
fn has_faces(exe: &Path, data: Option<&Path>) -> bool {
    let own = exe.with_file_name("user");
    let Some(base) = own.is_dir().then_some(own.as_path()).or(data) else { return false };
    let title = base.join("nand/00000000000000000000000000000000/title/0004009b/00010202/content");
    std::fs::read_dir(title).is_ok_and(|d| d.flatten().any(|e| super::watched::extension(&e.path()) == "app"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_the_system_file() {
        let t = tempfile::tempdir().unwrap();
        let (exe, data) = (t.path().join("emu/azahar.exe"), t.path().join("data"));
        let put = |base: &Path| { let d = base.join("nand/00000000000000000000000000000000/title/0004009b/00010202/content"); std::fs::create_dir_all(&d).unwrap(); d };
        assert!(!has_faces(&exe, None) && !has_faces(&exe, Some(&data)));
        let content = put(&data);
        assert!(!has_faces(&exe, Some(&data)), "an empty folder is not enough");
        std::fs::write(content.join("00000000.app"), "x").unwrap();
        assert!(has_faces(&exe, Some(&data)));
        // A portable copy does not look at the shared folder.
        let own = put(&t.path().join("emu/user"));
        assert!(!has_faces(&exe, Some(&data)));
        std::fs::write(own.join("00000000.app"), "x").unwrap();
        assert!(has_faces(&exe, None));
    }
}
