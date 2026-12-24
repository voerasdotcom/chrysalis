//! Unpacked Wii U games: a folder with `code` (the program), `content` and `meta`.
use super::{read_text, watched::{clean_title, extension}, xbox::{element, unescape}};
use std::path::{Path, PathBuf};

pub struct Title {
    pub dir: PathBuf,
    /// The program Cemu starts.
    pub rpx: PathBuf,
    pub name: String,
    /// "update" or "DLC": nothing to play by itself.
    pub extra: Option<&'static str>,
}

fn text(xml: &str, tag: &str) -> Option<String> {
    let rest = element(xml, tag)?.1;
    let s = unescape(rest.split('<').next()?).split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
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
    Some(Title { dir: dir.into(), rpx, name, extra })
}

/// The game a file in a `code` folder belongs to.
pub fn of(rpx: &Path) -> Option<Title> {
    let code = rpx.parent().filter(|c| extension(rpx) == "rpx" && c.file_name().is_some_and(|n| n.eq_ignore_ascii_case("code")))?;
    read(code.parent()?)
}
