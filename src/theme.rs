//! Theme: Cocoon `theme.json` packages plus the two built-in palettes.
use crate::gfx::draw::{Color, Fill};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{collections::HashMap, io::Read, path::{Component, Path, PathBuf}};

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
    pub dark: bool,
    pub background: Fill, pub card: Fill,
    pub text: Color, pub text2: Color, pub icon: Color,
    pub tile: Color, pub tile_border: Color,
    pub divider: Color, pub success: Color, pub warning: Color,
    pub accent: Fill, pub selection: Fill, pub glow: Color, pub shadow: Color,
    pub wallpaper: Option<PathBuf>,
    /// Base name (navigate, select, ...) -> file.
    pub sounds: HashMap<String, PathBuf>,
    pub music: Vec<PathBuf>,
    /// Smart folder type or `by_platform/<id>` -> directory holding icon.png, hero.png, logo.png.
    pub smart_folders: HashMap<String, PathBuf>,
    /// Platform id -> (mask.png, overlay.png).
    pub icon_overlays: HashMap<String, (Option<PathBuf>, Option<PathBuf>)>,
}

impl Theme {
    pub fn builtin(dark: bool) -> Self {
        let accent = Fill(Color::rgb(0x72DA8A), Color::rgb(0x00CFB9));
        let c = Color::rgb;
        let (background, card, text, text2, tile, tile_border, divider) = if dark {
            (Fill(c(0x3A3A3C), c(0x161617)), Fill(c(0x323234), c(0x262628)), c(0xF4F4F6), c(0xA9A9B2), c(0x3A3A3E), c(0x2A2A2C), c(0x4A4A50))
        } else {
            (Fill(c(0xF0F0F5), c(0xCDCDD8)), Fill(c(0xFFFFFF), c(0xF3F5FA)), c(0x3C3C44), c(0x7E7E8A), c(0xE4E4EC), c(0xFFFFFF), c(0xD3D3DA))
        };
        Self {
            name: "default".into(), dark, background, card, text, text2, icon: text, tile, tile_border, divider,
            success: c(0x35C98B), warning: c(0xFF9A4D), accent, selection: accent, glow: c(0x35D6A4).alpha(0.55),
            shadow: Color::BLACK.alpha(if dark { 0.45 } else { 0.18 }),
            wallpaper: None, sounds: HashMap::new(), music: vec![], smart_folders: HashMap::new(), icon_overlays: HashMap::new(),
        }
    }
    /// Mid accent as 0xRRGGBB, for LEDs and the Windows accent.
    pub fn accent_rgb(&self) -> u32 {
        let c = self.accent.0.lerp(self.accent.1, 0.5).0;
        c[..3].iter().fold(0, |v, x| v << 8 | (x * 255.).round() as u32)
    }
}

/// Upstream's ten folder colour names. The hex values are ours, matched by eye to the official previews.
pub fn folder_fill(name: &str) -> Fill {
    let (a, b) = match name {
        "coral" => (0xFF9FA8, 0xF4607A), "stormy" => (0x8FA3C4, 0x5A6E96), "dawn" => (0xFFB27A, 0xF98B45),
        "sunflower" => (0xFBD46B, 0xF5B62E), "mint" => (0x7FE0A0, 0x2CCB9B), "wisteria" => (0x9A8CFB, 0x6A5BE8),
        "orchid" => (0xE29BF0, 0xB45FD6), "slate" => (0xA9ADB8, 0x767B8A), "obsidian" => (0x5A5D68, 0x33353D),
        _ => (0x8CC4FF, 0x5B9DF5),
    };
    Fill(Color::rgb(a), Color::rgb(b))
}

/// Installed theme names (folder names under `themes/`), "default" first.
pub fn list(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = entries(dir).into_iter()
        .filter(|p| p.is_dir() && manifest(p).is_some())
        .filter_map(|p| p.file_name()?.to_str().map(String::from))
        .filter(|n| !n.starts_with('.') && !n.eq_ignore_ascii_case("default"))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.insert(0, "default".into());
    names
}

/// Load by folder name. Falls back to the built-in palette for anything absent or invalid.
pub fn load(dir: &Path, name: &str, dark: bool) -> Theme {
    if name.eq_ignore_ascii_case("default") || !is_plain_name(name) { return Theme::builtin(dark) }
    let root = dir.join(name);
    let Some(json) = manifest(&root) else {
        log::warn!("theme {name}: no readable theme.json with a name");
        return Theme::builtin(dark);
    };
    let mode = json.get("theme_mode").and_then(Value::as_str).unwrap_or("").to_ascii_uppercase();
    let (dark, oled) = match mode.as_str() {
        "LIGHT" => (false, false),
        "DARK" => (true, false),
        "OLED" => (true, true),
        _ => (dark, false),
    };
    let mut t = Theme::builtin(dark);
    if oled { t.background = Color::BLACK.into() }
    if let Some(n) = json.get("name").and_then(Value::as_str) { t.name = n.to_owned() }
    colors(&mut t, &json["color_scheme"]);
    t.wallpaper = wallpaper(&root, json.get("wallpaper_main").and_then(Value::as_str));
    for p in entries(&root.join("sounds")) {
        if has_ext(&p, AUDIO) && let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
            t.sounds.insert(stem.to_ascii_lowercase(), p);
        }
    }
    t.music = entries(&root.join("music")).into_iter().filter(|p| has_ext(p, AUDIO)).collect();
    t.music.sort();
    for p in entries(&root.join("smart_folders")) {
        let Some(n) = p.file_name().and_then(|s| s.to_str()).filter(|_| p.is_dir()) else { continue };
        if n == "by_platform" {
            for q in entries(&p) {
                if let Some(id) = q.file_name().and_then(|s| s.to_str()).filter(|_| q.is_dir()) {
                    t.smart_folders.insert(format!("by_platform/{id}"), q.clone());
                }
            }
        } else {
            t.smart_folders.insert(n.to_owned(), p.clone());
        }
    }
    for p in entries(&root.join("icon_overlays")) {
        let Some(id) = p.file_name().and_then(|s| s.to_str()).filter(|_| p.is_dir()) else { continue };
        let files = entries(&p);
        let find = |n: &str| files.iter().find(|f| f.file_name().is_some_and(|x| x.eq_ignore_ascii_case(n))).cloned();
        let pair = (find("mask.png"), find("overlay.png"));
        if pair.0.is_some() || pair.1.is_some() { t.icon_overlays.insert(id.to_owned(), pair); }
    }
    t
}

const AUDIO: &[&str] = &["wav", "mp3", "ogg", "m4a", "flac"];
const IMAGES: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];
const MAX_MANIFEST: u64 = 1 << 20;
const MAX_ENTRIES: usize = 2000;
const MAX_UNPACKED: u64 = 512 << 20;

fn has_ext(p: &Path, exts: &[&str]) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Directory entries, links left out so a theme cannot point outside its folder.
fn entries(dir: &Path) -> Vec<PathBuf> {
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) { return vec![] }
    let Ok(read) = std::fs::read_dir(dir) else { return vec![] };
    read.flatten().filter(|e| e.file_type().is_ok_and(|t| !t.is_symlink())).map(|e| e.path()).collect()
}

/// theme.json, only if it is a JSON object with the one required field.
fn manifest(root: &Path) -> Option<Value> {
    let mut s = String::new();
    std::fs::File::open(root.join("theme.json")).ok()?.take(MAX_MANIFEST).read_to_string(&mut s).ok()?;
    parse_manifest(&s)
}

fn parse_manifest(s: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()?;
    v.get("name")?.as_str().filter(|n| !n.trim().is_empty())?;
    Some(v)
}

fn colors(t: &mut Theme, scheme: &Value) {
    let get = |k: &str| scheme.get(k).and_then(Value::as_str).and_then(Color::parse);
    let set = |c: &mut Color, k: &str| if let Some(v) = get(k) { *c = v };
    let fill = |f: &mut Fill, k: &str| { set(&mut f.0, &format!("{k}_start")); set(&mut f.1, &format!("{k}_end")) };
    fill(&mut t.background, "background_gradient");
    fill(&mut t.card, "card_gradient");
    fill(&mut t.accent, "accent_gradient");
    t.selection = t.accent;
    fill(&mut t.selection, "selection_gradient");
    set(&mut t.text, "text_primary");
    set(&mut t.text2, "text_secondary");
    t.icon = t.text;
    set(&mut t.icon, "icon_tint");
    set(&mut t.tile, "tile_background");
    set(&mut t.tile_border, "tile_border");
    set(&mut t.shadow, "drop_shadow");
    set(&mut t.success, "success");
    set(&mut t.warning, "warning");
    set(&mut t.divider, "divider");
    set(&mut t.glow, "accent_glow");
}

fn is_plain_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains(['/', '\\', ':', '\0'])
}

/// A relative path from theme.json, or None if it could leave the theme folder.
fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.replace('\\', "/");
    if rel.is_empty() || rel.contains(':') { return None }
    let rel = Path::new(&rel);
    if !rel.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) { return None }
    Some(root.join(rel))
}

fn wallpaper(root: &Path, named: Option<&str>) -> Option<PathBuf> {
    let real_root = root.canonicalize().ok()?;
    let usable = |p: &Path| p.is_file() && has_ext(p, IMAGES) && p.canonicalize().is_ok_and(|c| c.starts_with(&real_root));
    let with_ext = |p: PathBuf| {
        if usable(&p) { return Some(p) }
        IMAGES.iter().map(|e| { let mut s = p.clone().into_os_string(); s.push("."); s.push(e); PathBuf::from(s) }).find(|p| usable(p))
    };
    named.and_then(|n| inside(root, n).and_then(with_ext).or_else(|| inside(&root.join("wallpapers"), n).and_then(with_ext)))
        .or_else(|| ["main", "bottom"].iter().find_map(|n| with_ext(root.join("wallpapers").join(n))))
}

/// Install a theme package. Returns the folder name to pass to `load`.
pub fn import_zip(zip: &Path, themes_dir: &Path) -> Result<String> {
    let mut ar = zip::ZipArchive::new(std::fs::File::open(zip).context("Could not open the theme file")?)
        .context("Not a zip file")?;
    ensure!(ar.len() <= MAX_ENTRIES, "Theme has too many files");
    let mut files: Vec<(usize, PathBuf)> = vec![];
    let mut total = 0u64;
    for i in 0..ar.len() {
        let f = ar.by_index(i).context("Damaged zip file")?;
        ensure!(!f.is_symlink(), "Theme contains a link");
        let name = f.name().replace('\\', "/");
        let path = inside(Path::new(""), &name).context("Theme contains an unsafe path")?;
        if f.is_dir() { continue }
        total = total.saturating_add(f.size());
        ensure!(total <= MAX_UNPACKED, "Theme is too large");
        // Anything else (video wallpapers, scripts) is left behind.
        if has_ext(&path, AUDIO) || has_ext(&path, IMAGES) || has_ext(&path, &["json", "txt", "md"]) {
            files.push((i, path));
        }
    }
    let top = if files.iter().any(|(_, p)| p == Path::new("theme.json")) {
        PathBuf::new()
    } else {
        files.iter().find_map(|(_, p)| {
            let dir = p.parent()?;
            (p.file_name()? == "theme.json" && dir.components().count() == 1).then(|| dir.to_owned())
        }).context("No theme.json in this zip")?
    };
    std::fs::create_dir_all(themes_dir)?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let tmp = themes_dir.join(format!(".import-{}-{nanos}", std::process::id()));
    let installed = unpack(&mut ar, &files, &top, &tmp).and_then(|()| {
        let json = manifest(&tmp).context("theme.json is invalid or has no name")?;
        let name = [json["name"].as_str(), top.to_str(), zip.file_stem().and_then(|s| s.to_str())]
            .into_iter().flatten().find_map(folder_name).context("Theme has no usable name")?;
        let dest = themes_dir.join(&name);
        ensure!(!dest.exists(), "A theme called {name} is already installed");
        std::fs::rename(&tmp, dest)?;
        Ok(name)
    });
    if installed.is_err() { let _ = std::fs::remove_dir_all(&tmp); }
    installed
}

fn unpack(ar: &mut zip::ZipArchive<std::fs::File>, files: &[(usize, PathBuf)], top: &Path, tmp: &Path) -> Result<()> {
    std::fs::create_dir(tmp)?;
    let mut left = MAX_UNPACKED;
    for (i, path) in files {
        let Ok(rel) = path.strip_prefix(top) else { continue };
        let out = tmp.join(rel);
        if let Some(parent) = out.parent() { std::fs::create_dir_all(parent)? }
        // Declared sizes can lie, so the cap is enforced on what actually comes out.
        let n = std::io::copy(&mut ar.by_index(*i)?.take(left + 1), &mut std::fs::File::create(out)?)?;
        left = left.checked_sub(n).context("Theme is too large")?;
    }
    Ok(())
}

fn folder_name(raw: &str) -> Option<String> {
    let s: String = raw.chars().map(|c| if c.is_alphanumeric() || " -_.'()".contains(c) { c } else { '_' }).take(64).collect();
    let s = s.trim_matches([' ', '.']);
    let stem = s.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    (!s.is_empty() && !device && !s.eq_ignore_ascii_case("default")).then(|| s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(path: &Path, files: &[(&str, &str)]) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (n, body) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn imports_and_loads_with_per_field_fallback() {
        let d = tempfile::tempdir().unwrap();
        let (zip, themes) = (d.path().join("a.zip"), d.path().join("themes"));
        let json = r##"{"name":"Neon","theme_mode":"oled","wallpaper_main":"../../secret","color_scheme":
            {"text_primary":"#80FF0000","text_secondary":"nope","accent_gradient_start":"#010203"}}"##;
        zip_of(&zip, &[("top/theme.json", json), ("top/wallpapers/main.png", "x"), ("top/sounds/Navigate.wav", "x"),
            ("top/music/b.ogg", "x"), ("top/evil.exe", "x"), ("top/smart_folders/by_platform/snes/icon.png", "x"),
            ("top/icon_overlays/snes/mask.png", "x")]);
        assert_eq!(import_zip(&zip, &themes).unwrap(), "Neon");
        assert!(import_zip(&zip, &themes).is_err(), "no overwrite");
        assert_eq!(list(&themes), ["default", "Neon"]);
        assert_eq!(std::fs::read_dir(&themes).unwrap().count(), 1, "temp folders cleaned up");
        assert!(!themes.join("Neon/evil.exe").exists());
        let t = load(&themes, "Neon", false);
        let base = Theme::builtin(true);
        assert!(t.dark);
        assert_eq!(t.background, Fill::from(Color::BLACK));
        assert_eq!(t.text, Color::rgb(0xFF0000).alpha(128. / 255.));
        assert_eq!((t.text2, t.accent.1), (base.text2, base.accent.1));
        assert_eq!(t.accent.0, Color::rgb(0x010203));
        assert_eq!(t.selection, t.accent);
        assert_eq!(t.wallpaper, Some(themes.join("Neon/wallpapers/main.png")));
        assert!(t.sounds.contains_key("navigate") && t.music.len() == 1);
        assert!(t.smart_folders.contains_key("by_platform/snes") && t.icon_overlays["snes"].0.is_some());
        assert_eq!(load(&themes, "../x", true).name, "default");
    }

    #[test]
    fn rejects_hostile_zips_and_names() {
        let d = tempfile::tempdir().unwrap();
        let (zip, themes) = (d.path().join("a.zip"), d.path().join("themes"));
        for bad in ["../out.png", "/abs.png", "a/../../out.png", "C:\\x.png"] {
            zip_of(&zip, &[("theme.json", r#"{"name":"x"}"#), (bad, "x")]);
            assert!(import_zip(&zip, &themes).is_err(), "{bad}");
        }
        zip_of(&zip, &[("theme.json", "{}")]);
        assert!(import_zip(&zip, &themes).is_err());
        assert_eq!(std::fs::read_dir(&themes).unwrap().count(), 0);
        assert_eq!(folder_name("..\\..\\CON"), Some("_.._CON".into()));
        assert_eq!((folder_name("nul.txt"), folder_name(" .. ")), (None, None));
    }
}
