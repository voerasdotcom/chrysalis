//! "Optimize Handheld": removes preinstalled apps and unpins taskbar buttons, only what the user confirmed.
//! Only packages in `APPS` can ever be removed, for the current user, without administrator rights.
//! Taskbar changes are saved through `rice` first and can be restored. A removed app cannot be: Windows deletes its local
//! data, and it has to be installed again from the Microsoft Store.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// `id` is a package name for an app, and Windows' own app id for a taskbar button.
#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub id: String, pub label: String, pub keep: bool }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Removed { pub label: String, pub family: String }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found { pub pins: Vec<Item>, pub apps: Vec<Item>, pub removed: Vec<Removed> }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice { pub unpin: Vec<String>, pub remove: Vec<String>, pub hide_buttons: bool }

/// Package name, label, and whether it stays unless the user says otherwise. Apps people sign in to, keep notes in or
/// may have installed themselves stay. Left out on purpose: the Store, the Xbox apps and Game Bar, Armoury Crate, App
/// Installer, codecs, Photos, Notepad, Calculator, Terminal and Windows Security.
const APPS: [(&str, &str, bool); 44] = [
    ("Clipchamp.Clipchamp", "Clipchamp", false),
    ("Microsoft.549981C3F5F10", "Cortana", false),
    ("Microsoft.BingNews", "Microsoft News", false),
    ("Microsoft.BingSearch", "Bing Search", false),
    ("Microsoft.BingWeather", "Weather", false),
    ("Microsoft.Copilot", "Copilot", false),
    ("Microsoft.GetHelp", "Get Help", false),
    ("Microsoft.Getstarted", "Tips", false),
    ("Microsoft.Microsoft3DViewer", "3D Viewer", false),
    ("Microsoft.MicrosoftOfficeHub", "Microsoft 365 Copilot", false),
    ("Microsoft.MicrosoftSolitaireCollection", "Solitaire", false),
    ("Microsoft.MixedReality.Portal", "Mixed Reality Portal", false),
    ("Microsoft.OutlookForWindows", "Outlook", false),
    ("Microsoft.People", "People", false),
    ("Microsoft.PowerAutomateDesktop", "Power Automate", false),
    ("Microsoft.SkypeApp", "Skype", false),
    ("Microsoft.Todos", "Microsoft To Do", false),
    ("Microsoft.Windows.DevHome", "Dev Home", false),
    ("Microsoft.WindowsFeedbackHub", "Feedback Hub", false),
    ("Microsoft.WindowsMaps", "Maps", false),
    ("Microsoft.windowscommunicationsapps", "Mail and Calendar", false),
    ("Microsoft.YourPhone", "Phone Link", false),
    ("Microsoft.ZuneVideo", "Movies & TV", false),
    ("MicrosoftCorporationII.MicrosoftFamily", "Microsoft Family", false),
    ("MicrosoftCorporationII.QuickAssist", "Quick Assist", false),
    ("MicrosoftTeams", "Teams (personal)", false),
    ("MSTeams", "Teams", false),
    ("MicrosoftWindows.Client.WebExperience", "Widgets", false),
    ("7EE7776C.LinkedInforWindows", "LinkedIn", false),
    ("king.com.CandyCrushSaga", "Candy Crush Saga", false),
    ("king.com.CandyCrushSodaSaga", "Candy Crush Soda Saga", false),
    ("4DF9E0F8.Netflix", "Netflix", true),
    ("5319275A.WhatsAppDesktop", "WhatsApp", true),
    ("5A894077.McAfeeSecurity", "McAfee", true),
    ("AmazonVideo.PrimeVideo", "Prime Video", true),
    ("BytedancePte.Ltd.TikTok", "TikTok", true),
    ("Disney.37853FC22B2CE", "Disney+", true),
    ("FACEBOOK.FACEBOOK", "Facebook", true),
    ("Facebook.InstagramBeta", "Instagram", true),
    ("Microsoft.MicrosoftStickyNotes", "Sticky Notes", true),
    ("Microsoft.WindowsAlarms", "Clock", true),
    ("Microsoft.WindowsCamera", "Camera", true),
    ("Microsoft.WindowsSoundRecorder", "Sound Recorder", true),
    ("SpotifyAB.SpotifyMusic", "Spotify", true),
];

/// Browsers other than Edge, and what a handheld needs.
fn pin_stays(id: &str, label: &str) -> bool {
    let text = format!("{id} {label}").to_lowercase();
    ["chrysalis", "firefox", "chrome", "brave", "opera", "vivaldi", "steam", "xbox", "gamingapp", "armoury", "windows.explorer"].iter().any(|k| text.contains(k))
}

fn removed_path(dir: &Path) -> std::path::PathBuf { dir.join("removed-apps.json") }

fn load_removed(dir: &Path) -> Vec<Removed> {
    std::fs::read(removed_path(dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

#[cfg_attr(not(windows), allow(dead_code))]
trait System {
    /// Name and family of every app installed for this user.
    fn installed(&self) -> Result<Vec<(String, String)>>;
    fn remove(&self, name: &str) -> Result<()>;
    /// App id and label of every taskbar button.
    fn pinned(&self) -> Result<Vec<(String, String)>>;
    fn unpin(&self, ids: &[String]) -> Result<()>;
}

#[cfg_attr(not(windows), allow(dead_code))]
fn look(sys: &dyn System, dir: &Path) -> Result<Found> {
    let installed = sys.installed()?;
    let is = |name: &str| installed.iter().any(|(n, _)| n.eq_ignore_ascii_case(name));
    Ok(Found {
        // Apps can still be cleaned up when the taskbar can't be read.
        pins: sys.pinned().inspect_err(|e| log::warn!("optimize: taskbar not read: {e:#}")).unwrap_or_default().into_iter()
            .map(|(id, label)| Item { keep: pin_stays(&id, &label), id, label }).collect(),
        apps: APPS.iter().filter(|a| is(a.0)).map(|a| Item { id: a.0.into(), label: a.1.into(), keep: a.2 }).collect(),
        removed: load_removed(dir).into_iter().filter(|r| !installed.iter().any(|(_, f)| *f == r.family)).collect(),
    })
}

#[cfg_attr(not(windows), allow(dead_code))]
/// Returns what did not work. One failure does not stop the rest.
fn run(sys: &dyn System, dir: &Path, c: &Choice, progress: &dyn Fn(&str, f32)) -> Vec<String> {
    let mut errors = vec![];
    if !c.unpin.is_empty() {
        progress("Cleaning the taskbar", 0.);
        let r = super::rice::remember_pins(dir).context("The taskbar could not be saved, so it was not changed").and_then(|()| sys.unpin(&c.unpin))
            .and_then(|()| sys.pinned());
        match r {
            Ok(left) => errors.extend(left.iter().filter(|(id, _)| c.unpin.contains(id)).map(|(_, l)| format!("{l} is still on the taskbar"))),
            Err(e) => errors.push(format!("{e:#}")),
        }
    }
    let wanted: Vec<_> = APPS.iter().filter(|a| c.remove.iter().any(|n| n == a.0)).collect();
    let installed = if wanted.is_empty() { Ok(vec![]) } else { sys.installed() };
    let installed = installed.unwrap_or_else(|e| { errors.push(format!("Installed apps could not be read: {e}")); vec![] });
    let mut removed = load_removed(dir);
    for (i, (name, label, _)) in wanted.iter().enumerate() {
        let Some((_, family)) = installed.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) else { continue };
        progress(&format!("Removing {label}"), i as f32 / wanted.len() as f32);
        match sys.remove(name) {
            Ok(()) => {
                removed.retain(|r| r.family != *family);
                removed.push(Removed { label: (*label).into(), family: family.clone() });
                let saved = serde_json::to_vec_pretty(&removed).map_err(anyhow::Error::from).and_then(|b| Ok(std::fs::write(removed_path(dir), b)?));
                if let Err(e) = saved { log::warn!("optimize: list of removed apps not saved: {e}") }
            }
            Err(e) => { log::error!("optimize: {name}: {e:#}"); errors.push(format!("{label} was not removed: {e}")) }
        }
    }
    errors
}

#[cfg(not(windows))]
pub fn scan(_dir: &Path) -> Result<Found> { super::unsupported() }
#[cfg(not(windows))]
pub fn apply(_dir: &Path, _c: &Choice, _progress: &dyn Fn(&str, f32)) -> Vec<String> { vec!["Not available on this system".into()] }

#[cfg(windows)]
pub fn scan(dir: &Path) -> Result<Found> { look(&win::Windows, dir) }
#[cfg(windows)]
pub fn apply(dir: &Path, c: &Choice, progress: &dyn Fn(&str, f32)) -> Vec<String> {
    let mut errors = run(&win::Windows, dir, c, progress);
    if c.hide_buttons {
        let o = super::rice::Options { minimal_taskbar: true, ..Default::default() };
        if let Err(e) = super::rice::apply(dir, &o) { errors.push(format!("The Search and Task View buttons were not hidden: {e}")) }
    }
    errors
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::sys::desktop::Sta;
    use windows::ApplicationModel::Package;
    use windows::Management::Deployment::PackageManager;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
    use windows::Win32::UI::Shell::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{HSTRING, PCSTR, PSTR, PWSTR, w};

    pub struct Windows;

    /// An empty user id means the current user, which needs no elevation.
    fn packages() -> Result<Vec<(String, Package)>> {
        let mut out = vec![];
        for p in PackageManager::new()?.FindPackagesByUserSecurityId(&HSTRING::new())? {
            let name = || -> windows::core::Result<Option<String>> { Ok(if p.IsFramework()? || p.IsResourcePackage()? { None } else { Some(p.Id()?.Name()?.to_string_lossy()) }) };
            if let Ok(Some(n)) = name() { out.push((n, p)) }
        }
        Ok(out)
    }

    /// Shell32's own "Unpin from taskbar" text, in the language of Windows.
    fn unpin_text() -> String {
        let mut b = [0u16; 128];
        let n = unsafe { GetModuleHandleW(w!("shell32.dll")).or_else(|_| LoadLibraryW(w!("shell32.dll"))).map_or(0, |m| LoadStringW(Some(m.into()), 5387, PWSTR(b.as_mut_ptr()), b.len() as i32)) };
        String::from_utf16_lossy(&b[..n.max(0) as usize]).replace('&', "")
    }

    /// Calls `f` for each app whose menu offers "Unpin from taskbar", with that menu and the command's offset in it.
    fn each_pinned(mut f: impl FnMut(String, String, &IContextMenu, u32)) -> Result<()> {
        let _com = Sta::new();
        let text = unpin_text();
        unsafe {
            let apps: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
            let items: IEnumShellItems = apps.BindToHandler(None, &BHID_EnumItems)?;
            loop {
                let mut next = [None];
                if items.Next(&mut next, None).is_err() { break }
                let [Some(item)] = next else { break };
                // One broken entry must not hide the rest.
                let mut one = || -> windows::core::Result<()> {
                    let read = |kind| -> windows::core::Result<String> {
                        let p = item.GetDisplayName(kind)?;
                        let s = p.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(p.0.cast()));
                        Ok(s)
                    };
                    let menu: IContextMenu = item.BindToHandler(None, &BHID_SFUIObject)?;
                    let popup = CreatePopupMenu()?;
                    if menu.QueryContextMenu(popup, 0, 1, 0x7FFF, CMF_NORMAL).is_ok() {
                        let command = (0..GetMenuItemCount(Some(popup))).find_map(|i| {
                            let id = GetMenuItemID(popup, i);
                            if !(1..=0x7FFF).contains(&id) { return None }
                            let (mut verb, mut label) = ([0u16; 64], [0u16; 128]);
                            let _ = menu.GetCommandString((id - 1) as usize, GCS_VERBW, None, PSTR(verb.as_mut_ptr().cast()), 63);
                            let n = GetMenuStringW(popup, i as u32, Some(&mut label), MF_BYPOSITION);
                            let read = |b: &[u16]| String::from_utf16_lossy(b.split(|c| *c == 0).next().unwrap_or_default());
                            let label = read(&label[..n.max(0) as usize]).replace('&', "");
                            (read(&verb).eq_ignore_ascii_case("taskbarunpin") || !text.is_empty() && label == text).then_some(id - 1)
                        });
                        if let Some(c) = command { f(read(SIGDN_PARENTRELATIVEPARSING)?, read(SIGDN_NORMALDISPLAY)?, &menu, c) }
                    }
                    DestroyMenu(popup)
                };
                if let Err(e) = one() { log::debug!("optimize: skipping an app: {e}") }
            }
        }
        Ok(())
    }

    impl System for Windows {
        fn installed(&self) -> Result<Vec<(String, String)>> {
            Ok(packages()?.into_iter().filter_map(|(n, p)| Some((n, p.Id().ok()?.FamilyName().ok()?.to_string_lossy()))).collect())
        }
        fn remove(&self, name: &str) -> Result<()> {
            let manager = PackageManager::new()?;
            for (_, p) in packages()?.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name)) {
                let r = manager.RemovePackageAsync(&p.Id()?.FullName()?)?.join()?;
                if let Err(e) = r.ExtendedErrorCode()?.ok() {
                    log::error!("optimize: {}", r.ErrorText().map(|t| t.to_string_lossy()).unwrap_or_default());
                    return Err(e.into());
                }
            }
            Ok(())
        }
        fn pinned(&self) -> Result<Vec<(String, String)>> {
            let mut out = vec![];
            each_pinned(|id, label, _, _| out.push((id, label)))?;
            Ok(out)
        }
        fn unpin(&self, ids: &[String]) -> Result<()> {
            each_pinned(|id, label, menu, command| if ids.contains(&id) {
                let call = CMINVOKECOMMANDINFO {
                    cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32, fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                    lpVerb: PCSTR(command as usize as *const u8), nShow: SW_SHOWNORMAL.0, ..Default::default()
                };
                if let Err(e) = unsafe { menu.InvokeCommand(&call) } { log::warn!("optimize: {label} not unpinned: {e}") }
            })?;
            std::thread::sleep(std::time::Duration::from_millis(500)); // the taskbar updates on its own thread
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake { apps: RefCell<Vec<&'static str>>, stuck: &'static str }
    impl System for Fake {
        fn installed(&self) -> Result<Vec<(String, String)>> { Ok(self.apps.borrow().iter().map(|n| (n.to_string(), format!("{n}_x"))).collect()) }
        fn remove(&self, name: &str) -> Result<()> { anyhow::ensure!(name != self.stuck, "in use"); self.apps.borrow_mut().retain(|a| *a != name); Ok(()) }
        fn pinned(&self) -> Result<Vec<(String, String)>> { Ok([("308046B0AF4A39CB", "Firefox"), ("MSEdge", "Microsoft Edge"), ("Microsoft.Windows.Explorer", "File Explorer")].map(|(a, b)| (a.into(), b.into())).into()) }
        fn unpin(&self, _: &[String]) -> Result<()> { Ok(()) }
    }

    #[test]
    fn only_listed_apps_can_go() {
        let dir = tempfile::tempdir().unwrap();
        let all = vec!["Microsoft.BingNews", "Microsoft.WindowsStore", "Microsoft.GamingApp", "Microsoft.People", "SpotifyAB.SpotifyMusic"];
        let sys = Fake { apps: RefCell::new(all), stuck: "Microsoft.People" };
        let found = look(&sys, dir.path()).unwrap();
        assert_eq!(found.apps.iter().map(|a| (a.label.as_str(), a.keep)).collect::<Vec<_>>(), [("Microsoft News", false), ("People", false), ("Spotify", true)]);
        assert_eq!(found.pins.iter().map(|p| p.keep).collect::<Vec<_>>(), [true, false, true]);
        let c = Choice { remove: ["Microsoft.BingNews", "Microsoft.WindowsStore", "Microsoft.People"].map(Into::into).into(), ..Default::default() };
        assert_eq!(run(&sys, dir.path(), &c, &|_, _| {}), ["People was not removed: in use"]);
        assert_eq!(*sys.apps.borrow(), ["Microsoft.WindowsStore", "Microsoft.GamingApp", "Microsoft.People", "SpotifyAB.SpotifyMusic"]);
        assert_eq!(look(&sys, dir.path()).unwrap().removed, [Removed { label: "Microsoft News".into(), family: "Microsoft.BingNews_x".into() }]);
        sys.apps.borrow_mut().push("Microsoft.BingNews");
        assert!(look(&sys, dir.path()).unwrap().removed.is_empty(), "installed again");
    }

    /// Reads only. It must survive whatever this PC answers.
    #[test]
    #[cfg(windows)]
    fn reading_the_real_system_is_safe() { let _ = scan(tempfile::tempdir().unwrap().path()).map(|f| assert!(f.apps.len() <= APPS.len())); }

    #[test]
    fn needed_apps_are_not_in_the_list() {
        for needed in ["store", "xbox", "gaming", "asus", "armoury", "installer", "security", "sechealth", "webview", "vclibs", "extension", "calculator", "notepad", "photos", "terminal"] {
            assert!(APPS.iter().all(|a| !a.0.to_lowercase().contains(needed) || a.0 == "5A894077.McAfeeSecurity"), "{needed}");
        }
    }
}
