//! Unpacked Wii U games: a folder with `code` (the program), `content` and `meta`.
//! Virtual Console games come in the same package, but belong to the system they were made for.
use super::{read_text, watched::{clean_title, extension}, xbox::{element, unescape}};
use crate::model::{LaunchSpec, LaunchTarget};
use std::path::{Path, PathBuf};

pub struct Title {
    pub dir: PathBuf,
    /// The Wii U program. Stands for the game in the library.
    pub rpx: PathBuf,
    /// Platform id of the system the game was made for.
    pub system: &'static str,
    /// What the emulator opens.
    pub start: PathBuf,
    pub name: String,
    /// Title id in lower case, or empty.
    pub id: String,
    /// "update" or "DLC": nothing to play by itself.
    pub extra: Option<&'static str>,
}

fn text(xml: &str, tag: &str) -> Option<String> {
    let rest = element(xml, tag)?.1;
    let s = unescape(rest.split('<').next()?).split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

/// Dolphin finds the rest of the disc and its key from this name.
const WII_DISC: &str = "hif_000000.nfs";

/// The original system, from where Nintendo's emulator for it keeps the game.
fn system(content: &Path, rpx: &Path) -> &'static str {
    let has = |p: &str| content.join(p).exists();
    if has(WII_DISC) { return "wii" }
    if has("alldata.psb.m") { return "gba" }
    if has("pceemu/pce.pkg") { return "tg16" }
    if has("rom") && (has("config") || has("FrameLayout.arc")) { return "n64" }
    // Usually content/0010/rom.zip.
    if std::fs::read_dir(content).into_iter().flatten().flatten().any(|e| e.path().join("rom.zip").is_file()) { return "nds" }
    // NES and SNES games are inside the program, which has the product code as its name: WUP-FAME, WUP-JBBE.
    let name = rpx.file_stem().map(|n| n.to_string_lossy().to_uppercase()).unwrap_or_default();
    match name.strip_prefix("WUP-").filter(|c| c.len() == 4).and_then(|c| c.chars().next()) { Some('F') => "nes", Some('J') => "snes", _ => "wiiu" }
}

/// The platform whose emulators `launch` needs, for a game of `platform`. Cemu runs all of these packages except Wii discs.
pub fn runs_on<'a>(platform: &'a str, launch: &LaunchSpec) -> &'a str {
    let file = match &launch.target { LaunchTarget::Shell(s) => Some(s), LaunchTarget::Exe(_) => launch.args.last(), LaunchTarget::Aumid(_) => None };
    if file.is_some_and(|f| extension(Path::new(f)) == "rpx") { "wiiu" } else { platform }
}

pub fn read(dir: &Path) -> Option<Title> {
    let code = dir.join("code");
    if !dir.join("content").is_dir() && !dir.join("meta").is_dir() { return None }
    let mut all: Vec<PathBuf> = std::fs::read_dir(&code).ok()?.flatten().map(|e| e.path()).filter(|p| extension(p) == "rpx").collect();
    all.sort();
    // With several programs, cos.xml names the one the console starts.
    let main = read_text(&code.join("cos.xml"), 1 << 20).ok().and_then(|x| text(&x, "argstr"))
        .and_then(|a| all.iter().find(|p| p.file_name().is_some_and(|n| a.split(' ').next().is_some_and(|a| n.eq_ignore_ascii_case(a)))).cloned());
    let rpx = main.or_else(|| all.first().cloned())?;
    let meta = read_text(&dir.join("meta").join("meta.xml"), 1 << 20).unwrap_or_default();
    let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = ["longname_en", "shortname_en", "longname_ja"].iter().find_map(|t| text(&meta, t)).unwrap_or_else(|| clean_title(&folder, true));
    let id = text(&meta, "title_id").unwrap_or_default().to_lowercase();
    let extra = if id.starts_with("0005000e") { Some("update") } else if id.starts_with("0005000c") { Some("DLC") } else { None };
    let content = dir.join("content");
    let system = system(&content, &rpx);
    let start = if system == "wii" { content.join(WII_DISC) } else { rpx.clone() };
    Some(Title { dir: dir.into(), id, rpx, system, start, name, extra })
}

/// The game a file in a `code` folder belongs to.
pub fn of(rpx: &Path) -> Option<Title> {
    let code = rpx.parent().filter(|c| extension(rpx) == "rpx" && c.file_name().is_some_and(|n| n.eq_ignore_ascii_case("code")))?;
    read(code.parent()?)
}
