//! "Rice Windows for Handheld". Runs only when the user presses the button in Settings: nothing at
//! startup, in the setup wizard, or in a theme change may call `apply`.
//! `apply` writes the snapshot to disk before the first registry write; `restore` undoes exactly what the
//! snapshot lists, including deleting values that did not exist before.
//!
//! Current-user values only: no policies, no Winlogon shell, nothing that needs administrator rights.
//! Left out: the Widgets button (`TaskbarDa`), because current Windows 11 refuses other programs writing it, and the
//! Chat button (`TaskbarMn`), because Windows removed that button. A slideshow or Spotlight background comes back as a still picture.
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub autohide_taskbar: bool,
    pub minimal_taskbar: bool,
    pub dark_glass_theme: bool,
    pub large_targets: bool,
    pub hide_desktop_icons: bool,
    /// Accent RGB from the active theme.
    pub accent: Option<u32>,
    pub wallpaper: Option<PathBuf>,
}

const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const SEARCH: &str = r"Software\Microsoft\Windows\CurrentVersion\Search";
const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const ACCENT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent";
const TASKBAND: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband";
const DWM: &str = r"Software\Microsoft\Windows\DWM";
const DESKTOP: &str = r"Control Panel\Desktop";
const METRICS: &str = r"Control Panel\Desktop\WindowMetrics";
const CURSORS: &str = r"Control Panel\Cursors";

/// Windows' own extra large pointer set, in %SystemRoot%\cursors.
const LARGE_POINTERS: [(&str, &str); 13] = [
    ("Arrow", "aero_arrow_xl.cur"), ("Help", "aero_helpsel_xl.cur"), ("AppStarting", "aero_working_xl.ani"),
    ("Wait", "aero_busy_xl.ani"), ("NWPen", "aero_pen_xl.cur"), ("No", "aero_unavail_xl.cur"),
    ("SizeNS", "aero_ns_xl.cur"), ("SizeWE", "aero_ew_xl.cur"), ("SizeNWSE", "aero_nwse_xl.cur"),
    ("SizeNESW", "aero_nesw_xl.cur"), ("SizeAll", "aero_move_xl.cur"), ("UpArrow", "aero_up_xl.cur"), ("Hand", "aero_link_xl.cur"),
];

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Target { Registry { key: String, name: String }, Wallpaper, Taskbar, File { path: PathBuf } }

/// Registry type number and raw bytes, so a restore is exact even for types this program never writes.
/// The wallpaper path is stored as text and the taskbar's ABS_ flags as a number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Value { kind: u32, data: Vec<u8> }

impl Value {
    fn number(n: u32) -> Self { Self { kind: 4, data: n.to_le_bytes().into() } }
    fn text(s: &str) -> Self { Self { kind: 1, data: s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect() } }
    fn expand(s: &str) -> Self { Self { kind: 2, ..Self::text(s) } }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    target: Target,
    /// null in the file means the value did not exist.
    before: Option<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Snapshot { entries: Vec<Entry> }

trait Store {
    fn read(&self, t: &Target) -> Result<Option<Value>>;
    /// None deletes the value.
    fn write(&mut self, t: &Target, v: Option<&Value>) -> Result<()>;
    /// What to keep for a later restore.
    fn keep(&self, t: &Target) -> Result<Option<Value>> { self.read(t) }
}

fn plan(o: &Options) -> Vec<(Target, Value)> {
    let mut p = vec![];
    let mut add = |key: &str, name: &str, v: Value| p.push((Target::Registry { key: key.into(), name: name.into() }, v));
    if o.minimal_taskbar {
        add(ADVANCED, "TaskbarAl", Value::number(1));
        add(ADVANCED, "ShowTaskViewButton", Value::number(0));
        add(SEARCH, "SearchboxTaskbarMode", Value::number(0));
    }
    if o.dark_glass_theme {
        add(PERSONALIZE, "AppsUseLightTheme", Value::number(0));
        add(PERSONALIZE, "SystemUsesLightTheme", Value::number(0));
        add(PERSONALIZE, "EnableTransparency", Value::number(1));
    }
    if let Some(rgb) = o.accent {
        let (palette, accent, start) = accent_values(rgb);
        add(DESKTOP, "AutoColorization", Value::number(0)); // or the wallpaper would replace the accent
        add(ACCENT, "AccentPalette", Value { kind: 3, data: palette });
        add(ACCENT, "AccentColorMenu", Value::number(accent));
        add(ACCENT, "StartColorMenu", Value::number(start));
        add(DWM, "AccentColor", Value::number(accent));
        add(DWM, "ColorizationColor", Value::number(0xC400_0000 | rgb & 0xFF_FFFF));
        add(DWM, "ColorizationAfterglow", Value::number(0xC400_0000 | rgb & 0xFF_FFFF));
    }
    if o.large_targets {
        for (name, file) in LARGE_POINTERS {
            if !cfg!(windows) || std::env::var_os("SystemRoot").is_some_and(|r| Path::new(&r).join("cursors").join(file).exists()) {
                add(CURSORS, name, Value::expand(&format!(r"%SystemRoot%\cursors\{file}")));
            }
        }
        // Twentieths of a point, negative: 25 pixels instead of 17. Windows reads these at sign-in.
        add(METRICS, "ScrollWidth", Value::text("-375"));
        add(METRICS, "ScrollHeight", Value::text("-375"));
        add(ADVANCED, "UseCompactMode", Value::number(0));
    }
    if o.hide_desktop_icons { add(ADVANCED, "HideIcons", Value::number(1)); }
    if let Some(path) = &o.wallpaper {
        add(DESKTOP, "WallpaperStyle", Value::text("10")); // fill
        add(DESKTOP, "TileWallpaper", Value::text("0"));
        p.push((Target::Wallpaper, Value::text(&path.to_string_lossy())));
    }
    if o.autohide_taskbar { p.push((Target::Taskbar, Value::number(1))); } // ABS_AUTOHIDE
    p
}

/// Explorer's eight-shade palette (light to dark, RGB plus a zero byte), and the accent and Start colours as 0xFFBBGGRR.
fn accent_values(rgb: u32) -> (Vec<u8>, u32, u32) {
    let [_, r, g, b] = rgb.to_be_bytes();
    let mix = |to: u8, pct: u32| [r, g, b].map(|c| ((u32::from(c) * (100 - pct) + u32::from(to) * pct) / 100) as u8);
    let dark = mix(0, 25);
    let shades = [mix(255, 65), mix(255, 45), mix(255, 25), [r, g, b], dark, mix(0, 45), mix(0, 65), [r, g, b]];
    let abgr = |[r, g, b]: [u8; 3]| u32::from_be_bytes([0xFF, b, g, r]);
    (shades.iter().flat_map(|[r, g, b]| [*r, *g, *b, 0]).collect(), abgr([r, g, b]), abgr(dark))
}

/// One line per change, for the confirmation page.
pub fn preview(o: &Options) -> Vec<String> {
    let mut lines = vec![];
    let mut add = |on: bool, text: &str| if on { lines.push(text.to_owned()) };
    add(o.autohide_taskbar, "The taskbar hides until you swipe up or move the pointer to the bottom edge.");
    add(o.minimal_taskbar, "Taskbar icons are centred, and the Search and Task View buttons are hidden.");
    add(o.dark_glass_theme, "Windows and apps switch to dark mode, with transparency effects on.");
    if let Some(rgb) = o.accent { add(true, &format!("The Windows accent colour becomes #{:06X}.", rgb & 0xFF_FFFF)); }
    add(o.large_targets, "The mouse pointer becomes extra large and File Explorer rows are spaced for touch.");
    add(o.large_targets, "Scroll bars become wider the next time you sign in.");
    add(o.hide_desktop_icons, "Desktop icons are hidden. Your files stay in place, and the taskbar restarts once.");
    if let Some(p) = &o.wallpaper {
        let name = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
        add(true, &format!("The desktop background becomes {name}."));
        add(true, "If you use a slideshow or Spotlight now, restoring brings back a still picture.");
    }
    lines
}

fn snapshot_path(dir: &Path) -> PathBuf { dir.join("rice-snapshot.json") }

pub fn is_applied(dir: &Path) -> bool { snapshot_path(dir).exists() }

pub fn apply(dir: &Path, o: &Options) -> Result<()> {
    if let Some(p) = &o.wallpaper { ensure!(p.is_absolute() && p.is_file(), "The background picture {} was not found", p.display()); }
    std::fs::create_dir_all(dir)?;
    with_desktop(dir, |store| apply_to(store, &snapshot_path(dir), &plan(o)))
}

pub fn restore(dir: &Path) -> Result<()> { with_desktop(dir, |store| restore_from(store, &snapshot_path(dir))) }

/// Saves the taskbar's buttons before something else changes them, so `restore` brings them back.
/// Explorer keeps them in these values plus one shortcut file for each desktop program.
pub fn remember_pins(dir: &Path) -> Result<()> {
    let mut targets: Vec<Target> = ["Favorites", "FavoritesResolve", "FavoritesChanges", "FavoritesVersion"].map(|n| Target::Registry { key: TASKBAND.into(), name: n.into() }).into();
    let folder = std::env::var_os("APPDATA").map(|a| Path::new(&a).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"));
    if let Some(files) = folder.and_then(|f| std::fs::read_dir(f).ok()) {
        targets.extend(files.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))).map(|path| Target::File { path }));
    }
    std::fs::create_dir_all(dir)?;
    with_desktop(dir, |store| remember(store, &snapshot_path(dir), &targets).map(drop))
}

/// Adds current values to the snapshot on disk, never replacing older ones. Returns it as it was before and as it is now.
fn remember(store: &dyn Store, path: &Path, targets: &[Target]) -> Result<(Option<Snapshot>, Snapshot)> {
    let old = load(path)?;
    let mut snap = old.clone().unwrap_or_default();
    let known = snap.entries.len();
    for t in targets {
        if !snap.entries.iter().any(|e| e.target == *t) { snap.entries.push(Entry { target: t.clone(), before: store.keep(t)? }); }
    }
    if snap.entries.len() > known { save(path, &snap).context("Could not save the current Windows settings. Nothing was changed")?; }
    Ok((old, snap))
}

fn load(path: &Path) -> Result<Option<Snapshot>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(serde_json::from_slice(&b).with_context(|| format!("The saved Windows settings in {} are damaged. Nothing was changed", path.display()))?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Could not read {}", path.display())),
    }
}

/// The old file survives until the new one is complete on disk.
fn save(path: &Path, s: &Snapshot) -> Result<()> {
    use std::io::Write;
    let temp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&temp)?;
    f.write_all(&serde_json::to_vec_pretty(s)?)?;
    f.sync_all()?;
    drop(f);
    Ok(std::fs::rename(&temp, path)?)
}

fn put(store: &mut dyn Store, t: &Target, v: Option<&Value>) -> Result<()> {
    // SystemParametersInfo already reports whether the wallpaper took, and Windows may rewrite its path.
    store.write(t, v).and_then(|()| Ok(ensure!(*t == Target::Wallpaper || store.read(t)?.as_ref() == v, "Windows did not keep the change")))
        .with_context(|| match t {
            Target::Registry { key, name } => format!(r"HKCU\{key}\{name}"),
            Target::Wallpaper => "Desktop background".into(),
            Target::Taskbar => "Taskbar".into(),
            Target::File { path } => path.display().to_string(),
        })
}

/// Writes every entry back and returns the failures.
fn replay<'a>(store: &mut dyn Store, entries: impl Iterator<Item = &'a Entry>) -> Vec<String> {
    entries.filter_map(|e| {
        if store.read(&e.target).is_ok_and(|now| now == e.before) { return None; }
        put(store, &e.target, e.before.as_ref()).err().map(|err| format!("{err:#}"))
    }).collect()
}

fn apply_to(store: &mut dyn Store, path: &Path, plan: &[(Target, Value)]) -> Result<()> {
    if plan.is_empty() { return Ok(()); }
    let (old, snap) = remember(store, path, &plan.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>())?;
    let known = old.as_ref().map_or(0, |s| s.entries.len());

    let mut done: Vec<Entry> = vec![];
    let mut run = || -> Result<()> {
        for (t, want) in plan {
            let now = store.read(t)?;
            if now.as_ref() == Some(want) { continue; }
            // `keep` may have moved the original wallpaper, so a first change is undone from the snapshot.
            let first = snap.entries.iter().skip(known).find(|e| e.target == *t);
            done.push(Entry { target: t.clone(), before: first.map_or(now, |e| e.before.clone()) });
            put(store, t, Some(want))?;
        }
        Ok(())
    };
    let Err(e) = run() else { return Ok(()) };

    let failed = replay(store, done.iter().rev());
    if !failed.is_empty() {
        bail!("{e:#}. These settings could not be put back, use Restore to try again: {}", failed.join("; "));
    }
    let tidy = match &old { Some(s) => save(path, s), None => std::fs::remove_file(path).map_err(Into::into) };
    if let Err(t) = tidy { log::warn!("rice: snapshot not tidied after rollback: {t}"); }
    Err(e.context("Nothing was changed"))
}

fn restore_from(store: &mut dyn Store, path: &Path) -> Result<()> {
    let snap = load(path)?.ok_or_else(|| anyhow!("There are no saved Windows settings to restore"))?;
    let failed = replay(store, snap.entries.iter().rev());
    ensure!(failed.is_empty(), "Some settings could not be restored. Try again later: {}", failed.join("; "));
    std::fs::remove_file(path).context("Everything was restored, but the saved settings file could not be removed")
}

#[cfg(not(windows))]
fn with_desktop(_dir: &Path, _f: impl FnOnce(&mut dyn Store) -> Result<()>) -> Result<()> { super::unsupported() }

#[cfg(windows)]
fn with_desktop(dir: &Path, f: impl FnOnce(&mut dyn Store) -> Result<()>) -> Result<()> {
    let mut d = win::Desktop::new(dir);
    let result = f(&mut d);
    result.and(d.settle()) // settle also runs after a rollback or a partial restore
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::*;
    use windows::Win32::System::Registry::*;
    use windows::Win32::System::RestartManager::*;
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::Shell::{ABM_GETSTATE, ABM_SETSTATE, APPBARDATA, SHAppBarMessage};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{HSTRING, Owned, PWSTR, w};

    pub struct Desktop { dir: PathBuf, changed: bool, pointers: bool, restart: bool }

    impl Desktop {
        pub fn new(dir: &Path) -> Self { Self { dir: dir.into(), changed: false, pointers: false, restart: false } }

        /// Makes the running shell notice what was written.
        pub fn settle(&self) -> Result<()> {
            if !self.changed { return Ok(()); }
            if self.pointers {
                if let Err(e) = unsafe { SystemParametersInfoW(SPI_SETCURSORS, 0, None, SPIF_SENDCHANGE) } { log::warn!("rice: pointers not reloaded: {e}"); }
            }
            for area in [w!("ImmersiveColorSet"), w!("TraySettings")] {
                unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(area.0 as isize), SMTO_ABORTIFHUNG, 1000, None) };
            }
            if self.restart { restart_explorer()?; } // Explorer reads HideIcons and its pins only when it starts
            Ok(())
        }
    }

    impl Store for Desktop {
        fn read(&self, t: &Target) -> Result<Option<Value>> {
            match t {
                Target::Registry { key, name } => read_value(key, name),
                Target::Wallpaper => {
                    let mut buf = [0u16; 1024];
                    unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, Some(buf.as_mut_ptr().cast()), Default::default())? };
                    Ok(Some(Value::text(&String::from_utf16_lossy(buf.split(|c| *c == 0).next().unwrap_or_default()))))
                }
                Target::Taskbar => Ok(Some(Value::number(taskbar_state()))),
                Target::File { path } => match std::fs::read(path) {
                    Ok(data) => Ok(Some(Value { kind: 3, data })),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e.into()),
                },
            }
        }

        fn write(&mut self, t: &Target, v: Option<&Value>) -> Result<()> {
            self.changed = true;
            match (t, v) {
                (Target::Registry { key, name }, v) => {
                    self.pointers |= key == CURSORS;
                    self.restart |= name == "HideIcons" || key == TASKBAND;
                    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
                    let r = match v {
                        Some(v) => unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, &name, v.kind, Some(v.data.as_ptr().cast()), v.data.len() as u32) },
                        None => unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key, &name) },
                    };
                    if v.is_none() && r == ERROR_FILE_NOT_FOUND { return Ok(()); }
                    Ok(r.ok()?)
                }
                (Target::Wallpaper, Some(v)) => {
                    let mut path: Vec<u16> = v.data.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).chain([0]).collect();
                    unsafe { SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, Some(path.as_mut_ptr().cast()), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE)? };
                    Ok(())
                }
                (Target::Taskbar, Some(v)) => {
                    let state = v.data.first_chunk().map_or(0, |b| u32::from_le_bytes(*b));
                    set_taskbar_state(state)
                }
                (Target::File { path }, Some(v)) => { self.restart = true; Ok(std::fs::write(path, &v.data)?) }
                (Target::File { path }, None) => { self.restart = true; Ok(std::fs::remove_file(path)?) }
                (Target::Wallpaper | Target::Taskbar, None) => bail!("The saved settings are incomplete"),
            }
        }

        fn keep(&self, t: &Target) -> Result<Option<Value>> {
            let now = self.read(t)?;
            let (Target::Wallpaper, Some(v)) = (t, &now) else { return Ok(now) };
            let text: Vec<u16> = v.data.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|c| *c != 0).collect();
            let path = String::from_utf16_lossy(&text);
            // Windows overwrites its own cached copy as soon as the wallpaper changes.
            if !path.to_lowercase().contains(r"\microsoft\windows\themes\") || !Path::new(&path).is_file() { return Ok(now); }
            let copy = self.dir.join("rice-original-wallpaper.jpg");
            std::fs::copy(&path, &copy).context("Could not keep a copy of the current background")?;
            Ok(Some(Value::text(&copy.to_string_lossy())))
        }
    }

    fn read_value(key: &str, name: &str) -> Result<Option<Value>> {
        let (key, name) = (HSTRING::from(key), HSTRING::from(name));
        let mut raw = HKEY::default();
        let r = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &key, None, KEY_QUERY_VALUE, &mut raw) };
        if r == ERROR_FILE_NOT_FOUND { return Ok(None); }
        r.ok()?;
        let open = unsafe { Owned::new(raw) };
        let mut data = vec![0u8; 256];
        loop {
            let (mut kind, mut size) = (REG_VALUE_TYPE::default(), data.len() as u32);
            let r = unsafe { RegQueryValueExW(*open, &name, None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut size)) };
            if r == ERROR_FILE_NOT_FOUND { return Ok(None); }
            if r == ERROR_MORE_DATA { data.resize(size as usize, 0); continue; }
            r.ok()?;
            data.truncate(size as usize);
            return Ok(Some(Value { kind: kind.0, data }));
        }
    }

    fn taskbar() -> Option<HWND> { unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok() }

    fn taskbar_state() -> u32 {
        let mut d = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
        unsafe { SHAppBarMessage(ABM_GETSTATE, &mut d) as u32 }
    }

    fn set_taskbar_state(state: u32) -> Result<()> {
        let hwnd = taskbar().context("The taskbar is not running")?;
        let mut d = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: hwnd, lParam: LPARAM(state as isize), ..Default::default() };
        unsafe { SHAppBarMessage(ABM_SETSTATE, &mut d) };
        wait(Duration::from_secs(2), || taskbar_state() == state);
        Ok(())
    }

    fn wait(limit: Duration, done: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while !done() {
            if start.elapsed() > limit { return false; }
            std::thread::sleep(Duration::from_millis(100));
        }
        true
    }

    /// Asks Explorer to close and start again through the Restart Manager, which closes it cleanly.
    fn restart_explorer() -> Result<()> {
        let state = taskbar_state();
        if let Err(e) = restart_shell_process() { log::warn!("rice: Explorer was not restarted: {e:#}"); }
        if !wait(Duration::from_secs(10), || taskbar().is_some()) {
            let root = std::env::var_os("SystemRoot").context("SystemRoot is not set")?;
            std::process::Command::new(Path::new(&root).join("explorer.exe")).spawn().context("Could not start Explorer")?;
            ensure!(wait(Duration::from_secs(15), || taskbar().is_some()), "Explorer did not come back. Press Ctrl+Shift+Esc and run explorer.exe");
        }
        if taskbar_state() != state { set_taskbar_state(state)?; }
        Ok(())
    }

    fn restart_shell_process() -> Result<()> {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid)) };
        ensure!(pid != 0, "the desktop is not running");
        let mut app = RM_UNIQUE_PROCESS { dwProcessId: pid, ..Default::default() };
        let (mut a, mut b, mut c) = <(FILETIME, FILETIME, FILETIME)>::default();
        unsafe {
            let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?);
            GetProcessTimes(*process, &mut app.ProcessStartTime, &mut a, &mut b, &mut c)?;
            let (mut session, mut key) = (0, [0u16; CCH_RM_SESSION_KEY as usize + 1]);
            RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())).ok()?;
            let stopped = RmRegisterResources(session, None, Some(&[app]), None).ok().and_then(|()| RmShutdown(session, 0, None).ok());
            let started = RmRestart(session, None, None).ok(); // also after a failed shutdown, which may have been partial
            let _ = RmEndSession(session);
            stopped?;
            Ok(started?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Memory { map: HashMap<Target, Value>, refuse: Vec<Target>, writes: usize }
    impl Store for Memory {
        fn read(&self, t: &Target) -> Result<Option<Value>> { Ok(self.map.get(t).cloned()) }
        fn write(&mut self, t: &Target, v: Option<&Value>) -> Result<()> {
            ensure!(!self.refuse.contains(t), "Access is denied");
            self.writes += 1;
            match v { Some(v) => self.map.insert(t.clone(), v.clone()), None => self.map.remove(t) };
            Ok(())
        }
    }

    fn reg(key: &str, name: &str) -> Target { Target::Registry { key: key.into(), name: name.into() } }

    fn all() -> Options {
        Options {
            autohide_taskbar: true, minimal_taskbar: true, dark_glass_theme: true, large_targets: true, hide_desktop_icons: true,
            accent: Some(0x3366CC), wallpaper: Some(r"C:\walls\night.jpg".into()),
        }
    }

    /// Stock machine: some values exist with odd types, most do not.
    fn stock() -> Memory {
        let map = [
            (Target::Wallpaper, Value::text(r"C:\Windows\web\img0.jpg")),
            (Target::Taskbar, Value::number(0)),
            (reg(PERSONALIZE, "AppsUseLightTheme"), Value::number(1)),
            (reg(CURSORS, "Arrow"), Value::expand(r"%SystemRoot%\cursors\aero_arrow.cur")),
            (reg(DESKTOP, "WallpaperStyle"), Value { kind: 1, data: vec![b'4', 0] }), // no terminator
            (reg(DWM, "AccentColor"), Value { kind: 11, data: vec![1, 2, 3, 4, 5, 6, 7, 8] }),
        ];
        Memory { map: map.into(), ..Default::default() }
    }

    #[test]
    fn apply_then_restore_is_exact() {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut m) = (snapshot_path(dir.path()), stock());
        apply_to(&mut m, &path, &plan(&all())).unwrap();
        assert!(is_applied(dir.path()));
        assert!(plan(&all()).iter().all(|(t, v)| m.map.get(t) == Some(v)));
        restore_from(&mut m, &path).unwrap();
        assert_eq!(m.map, stock().map);
        assert!(!is_applied(dir.path()));
        assert!(restore_from(&mut m, &path).is_err());
    }

    #[test]
    fn second_apply_keeps_stock_values_and_adds_new_ones() {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut m) = (snapshot_path(dir.path()), stock());
        let first = Options { wallpaper: None, hide_desktop_icons: false, ..all() };
        apply_to(&mut m, &path, &plan(&first)).unwrap();
        apply_to(&mut m, &path, &plan(&Options { accent: Some(0xFF0000), ..all() })).unwrap();
        let writes = m.writes;
        apply_to(&mut m, &path, &plan(&Options { accent: Some(0xFF0000), ..all() })).unwrap();
        assert_eq!(m.writes, writes, "nothing left to change");
        restore_from(&mut m, &path).unwrap();
        assert_eq!(m.map, stock().map);
    }

    #[test]
    fn remembered_pins_come_back_with_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut m) = (snapshot_path(dir.path()), stock());
        let (pins, link) = (reg(TASKBAND, "Favorites"), Target::File { path: r"C:\pins\Firefox.lnk".into() });
        m.map.insert(pins.clone(), Value { kind: 3, data: vec![1; 900] });
        m.map.insert(link.clone(), Value { kind: 3, data: vec![2; 90] });
        let before = m.map.clone();
        remember(&m, &path, &[pins.clone(), link.clone()]).unwrap();
        m.map.insert(pins.clone(), Value { kind: 3, data: vec![0xFF] });
        m.map.remove(&link);
        remember(&m, &path, &[pins, link]).unwrap(); // a second run must not save the cleaned taskbar
        apply_to(&mut m, &path, &plan(&all())).unwrap();
        restore_from(&mut m, &path).unwrap();
        assert_eq!(m.map, before);
    }

    #[test]
    fn failure_halfway_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut m) = (snapshot_path(dir.path()), stock());
        m.refuse = vec![reg(ADVANCED, "HideIcons")];
        let e = apply_to(&mut m, &path, &plan(&all())).unwrap_err();
        assert!(format!("{e:#}").contains("HideIcons") && format!("{e:#}").contains("denied"));
        assert!(m.writes > 0);
        assert_eq!(m.map, stock().map);
        assert!(!is_applied(dir.path()));

        // With an earlier apply in place, only the failed one is undone and its snapshot survives.
        let first = Options { hide_desktop_icons: false, wallpaper: None, ..all() };
        apply_to(&mut m, &path, &plan(&first)).unwrap();
        let (riced, saved) = (m.map.clone(), std::fs::read(&path).unwrap());
        assert!(apply_to(&mut m, &path, &plan(&Options { accent: Some(1), ..all() })).is_err());
        assert_eq!(m.map, riced);
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        restore_from(&mut m, &path).unwrap();
        assert_eq!(m.map, stock().map);
    }

    #[test]
    fn partial_restore_continues_and_keeps_the_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut m) = (snapshot_path(dir.path()), stock());
        apply_to(&mut m, &path, &plan(&all())).unwrap();
        m.refuse = vec![reg(PERSONALIZE, "AppsUseLightTheme")];
        assert!(format!("{:#}", restore_from(&mut m, &path).unwrap_err()).contains("AppsUseLightTheme"));
        assert!(is_applied(dir.path()));
        assert_eq!(m.map.get(&Target::Wallpaper), stock().map.get(&Target::Wallpaper));
        m.refuse.clear();
        restore_from(&mut m, &path).unwrap();
        assert_eq!(m.map, stock().map);
    }

    #[test]
    fn damaged_snapshot_blocks_everything() {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut m) = (snapshot_path(dir.path()), stock());
        std::fs::write(&path, b"{\"entries\": [").unwrap();
        assert!(apply_to(&mut m, &path, &plan(&all())).is_err());
        assert!(restore_from(&mut m, &path).is_err());
        assert_eq!(m.writes, 0);
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"entries\": [");
    }

    #[test]
    fn unwritable_snapshot_stops_before_the_first_change() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = stock();
        assert!(apply_to(&mut m, &dir.path().join("missing").join("s.json"), &plan(&all())).is_err());
        assert_eq!(m.writes, 0);
    }

    #[test]
    fn nothing_selected_changes_nothing() {
        let none = Options {
            autohide_taskbar: false, minimal_taskbar: false, dark_glass_theme: false, large_targets: false, hide_desktop_icons: false,
            accent: None, wallpaper: None,
        };
        let dir = tempfile::tempdir().unwrap();
        assert!(preview(&none).is_empty() && plan(&none).is_empty());
        apply_to(&mut stock(), &snapshot_path(dir.path()), &plan(&none)).unwrap();
        assert!(!is_applied(dir.path()));
        assert_eq!(preview(&all()).len(), 9);
    }

    #[test]
    fn only_harmless_user_keys() {
        for (t, _) in plan(&all()) {
            let Target::Registry { key, name } = t else { continue };
            let key = key.to_lowercase();
            assert!(!key.contains("policies") && !key.contains("winlogon") && name != "TaskbarDa", "{key}");
        }
    }

    #[test]
    fn accent_layout() {
        let (palette, accent, start) = accent_values(0x3366CC);
        assert_eq!(palette.len(), 32);
        assert_eq!(palette[12..16], [0x33, 0x66, 0xCC, 0]);
        assert_eq!(accent, 0xFFCC_6633);
        assert_eq!(start, 0xFF99_4C26);
    }
}
