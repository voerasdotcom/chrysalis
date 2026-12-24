//! Shell-level actions: exit to desktop, focus restoration, startup entry.
use anyhow::{Result, ensure};

const SCHEMES: [&str; 9] = ["http", "https", "steam", "com.epicgames.launcher", "goggalaxy", "xbox", "ms-settings", "ms-gamebar", "ms-windows-store"];

fn allowed(uri: &str) -> bool {
    uri.split_once(':').is_some_and(|(s, _)| SCHEMES.iter().any(|a| a.eq_ignore_ascii_case(s))) && !uri.chars().any(char::is_control)
}

/// Things the user opens on top of a game without leaving it.
#[cfg(any(windows, test))]
pub(super) fn is_overlay(exe: &str) -> bool {
    let n = exe.to_ascii_lowercase();
    ["gamebar", "xboxgamebar", "armourycrate", "gameoverlayui"].iter().any(|p| n.starts_with(p)) || n == "textinputhost.exe" || n == "tabtip.exe"
}

/// DWM stores the accent as 0xAABBGGRR.
#[cfg(any(windows, test))]
fn abgr_to_rgb(v: u32) -> u32 { (v & 0xFF) << 16 | v & 0xFF00 | v >> 16 & 0xFF }

pub fn open_uri(uri: &str) -> Result<()> {
    ensure!(allowed(uri), "This kind of link is not allowed");
    open(uri)
}

/// The user's Downloads folder, wherever they moved it.
#[cfg(not(windows))]
pub fn downloads() -> Option<std::path::PathBuf> { std::env::home_dir().map(|h| h.join("Downloads")) }

#[cfg(windows)]
pub use win::*;
#[cfg(windows)]
mod win {
    use super::*;
    use anyhow::{Context, bail};
    use std::{ffi::OsStr, path::{Path, PathBuf}, time::Duration};
    use windows::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, HWND},
        System::{Com::*, Registry::*, SystemInformation::GetWindowsDirectoryW, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    };
    use windows::core::{HSTRING, Owned, PCWSTR, PWSTR, w};

    /// Make sure explorer.exe and the taskbar are running and in front. The caller minimises or closes its window afterwards.
    pub fn ensure_shell() -> Result<()> {
        let shell = unsafe { GetShellWindow() };
        if shell.is_invalid() {
            // Only when there is no shell window: otherwise explorer.exe would just open a folder.
            std::process::Command::new(windows_dir().join("explorer.exe")).spawn().context("Could not start explorer.exe")?;
        } else if !window_exe(shell).eq_ignore_ascii_case("explorer.exe") {
            bail!("The Windows shell is not explorer.exe");
        }
        for _ in 0..40 {
            let shell = unsafe { GetShellWindow() };
            if let Ok(tray) = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) } && !shell.is_invalid() {
                unsafe {
                    if !IsWindowVisible(tray).as_bool() { let _ = ShowWindowAsync(tray, SW_SHOW); }
                    let _ = SetForegroundWindow(shell);
                }
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        bail!("The Windows taskbar did not appear")
    }

    /// Blocking message box, for failures that leave no window to show a message in.
    pub fn alert(text: &str) {
        unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Chrysalis"), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
    }

    /// A second copy was started: show the running one instead. The new process was just launched by the
    /// user, so Windows lets it hand over the foreground.
    pub fn activate_existing() -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow};
        unsafe {
            let hwnd = FindWindowW(PCWSTR::null(), w!("Chrysalis")).context("Chrysalis is already running, but its window was not found")?;
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
        Ok(())
    }

    /// Bring our own window back after a game, without fighting overlays.
    pub fn restore_focus(hwnd: isize) -> Result<()> {
        let hwnd = HWND(hwnd as *mut _);
        unsafe {
            ensure!(IsWindow(Some(hwnd)).as_bool(), "The window no longer exists");
            let front = GetForegroundWindow();
            if front == hwnd || !front.is_invalid() && is_overlay(&file_name(&image_path(foreground_pid()).unwrap_or_default())) { return Ok(()) }
            if IsIconic(hwnd).as_bool() { let _ = ShowWindowAsync(hwnd, SW_RESTORE); }
            // One attempt. When Windows refuses it flashes our taskbar button, which is the right outcome.
            if !SetForegroundWindow(hwnd).as_bool() { log::info!("Windows kept another window in front") }
        }
        Ok(())
    }

    /// The window in front, as a number that threads can share.
    pub fn foreground() -> isize { unsafe { GetForegroundWindow() }.0 as isize }

    /// Brings a window to the front because the user pressed a button for it. Windows only allows that to the program
    /// that got the last input, and it cannot see controllers, so an empty mouse event stands in for the press.
    pub fn take_focus(hwnd: isize) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
        let hwnd = HWND(hwnd as *mut _);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() { return }
            SendInput(&[INPUT { r#type: INPUT_MOUSE, ..Default::default() }], size_of::<INPUT>() as i32);
            if IsIconic(hwnd).as_bool() { let _ = ShowWindowAsync(hwnd, SW_RESTORE); }
            if !SetForegroundWindow(hwnd).as_bool() { log::info!("Windows kept another window in front") }
        }
    }

    /// HKCU Run entry. Never replaces the Winlogon shell.
    pub fn set_start_with_windows(on: bool) -> Result<()> {
        let (key, name) = (w!(r"Software\Microsoft\Windows\CurrentVersion\Run"), w!("Chrysalis"));
        let r = if on {
            let cmd = HSTRING::from(format!("\"{}\" --autostart", std::env::current_exe()?.display()));
            // Documented limit of a Run entry.
            ensure!(cmd.len() <= 260, "The install path is too long for a startup entry");
            unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_SZ.0, Some(cmd.as_ptr().cast()), (cmd.len() as u32 + 1) * 2) }
        } else {
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, name) }
        };
        if !on && r == ERROR_FILE_NOT_FOUND { return Ok(()) }
        Ok(r.ok()?)
    }

    /// Windows accent and light/dark preference: (accent RGB, is_dark).
    pub fn system_theme() -> Option<(u32, bool)> {
        let accent = dword(w!(r"Software\Microsoft\Windows\DWM"), w!("AccentColor"))?;
        let light = dword(w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), w!("AppsUseLightTheme")).unwrap_or(1);
        Some((abgr_to_rgb(accent), light == 0))
    }

    fn dword(key: PCWSTR, name: PCWSTR) -> Option<u32> {
        let (mut v, mut len) = (0u32, 4u32);
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, Some((&raw mut v).cast()), Some(&mut len)) };
        (r == ERROR_SUCCESS).then_some(v)
    }

    pub(super) fn open(uri: &str) -> Result<()> {
        shell_execute(PCWSTR::null(), uri, "", None)?;
        Ok(())
    }

    /// Returns the new process when the shell started one itself.
    pub(in crate::sys) fn shell_execute(verb: PCWSTR, file: &str, params: &str, dir: Option<&Path>) -> windows::core::Result<Option<Owned<HANDLE>>> {
        let (file, params, dir) = (HSTRING::from(file), HSTRING::from(params), HSTRING::from(dir.map(Path::as_os_str).unwrap_or(OsStr::new(""))));
        let mut i = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // NOASYNC: this thread has no message loop to finish the call later.
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: verb,
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: if params.is_empty() { PCWSTR::null() } else { PCWSTR(params.as_ptr()) },
            lpDirectory: if dir.is_empty() { PCWSTR::null() } else { PCWSTR(dir.as_ptr()) },
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let _com = Sta::new();
        unsafe {
            ShellExecuteExW(&mut i)?;
            Ok((!i.hProcess.is_invalid()).then(|| Owned::new(i.hProcess)))
        }
    }

    pub fn downloads() -> Option<PathBuf> {
        use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
        let p = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }.ok()?;
        let path = unsafe { p.to_string() }.ok().map(PathBuf::from);
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(p.0.cast())) };
        path
    }

    /// Windows asks first if a drive has no Recycle Bin.
    pub fn recycle(path: &std::path::Path) -> Result<()> {
        use windows::Win32::UI::Shell::*;
        ensure!(path.is_absolute(), "not a full path");
        let _com = Sta::new();
        let from: Vec<u16> = path.to_string_lossy().encode_utf16().chain([0, 0]).collect(); // a list, so it ends twice
        let mut op = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE, pFrom: windows::core::PCWSTR(from.as_ptr()),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_NOERRORUI | FOF_SILENT).0 as u16, ..Default::default()
        };
        let r = unsafe { SHFileOperationW(&mut op) };
        ensure!(r == 0 && !op.fAnyOperationsAborted.as_bool() && !path.exists(), "Windows did not move {} to the Recycle Bin", path.display());
        Ok(())
    }

    /// COM for the length of one shell call. On a thread that already uses the MTA it changes nothing.
    pub(crate) struct Sta(bool);
    impl Sta {
        pub fn new() -> Self { Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok()) }
    }
    impl Drop for Sta {
        fn drop(&mut self) { if self.0 { unsafe { CoUninitialize() } } }
    }

    fn windows_dir() -> PathBuf {
        let mut b = [0u16; 260];
        let n = unsafe { GetWindowsDirectoryW(Some(&mut b)) } as usize;
        PathBuf::from(b.get(..n).filter(|_| n > 0).map(String::from_utf16_lossy).unwrap_or_else(|| r"C:\Windows".into()))
    }

    fn window_pid(w: HWND) -> u32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) };
        pid
    }
    fn window_exe(w: HWND) -> String { file_name(&image_path(window_pid(w)).unwrap_or_default()) }

    /// 0 when nothing is in front.
    pub(in crate::sys) fn foreground_pid() -> u32 {
        unsafe {
            let front = GetForegroundWindow();
            if front.is_invalid() { return 0 }
            // ApplicationFrameHost owns the frame of a UWP app; the window inside belongs to the app.
            window_pid(FindWindowExW(Some(front), None, w!("Windows.UI.Core.CoreWindow"), None).unwrap_or(front))
        }
    }

    pub(in crate::sys) fn image_path(pid: u32) -> Option<String> {
        unsafe {
            let h = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
            let mut b = vec![0u16; 1024];
            let mut n = b.len() as u32;
            QueryFullProcessImageNameW(*h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).ok()?;
            Some(String::from_utf16_lossy(b.get(..n as usize)?))
        }
    }

    fn file_name(path: &str) -> String { path.rsplit('\\').next().unwrap_or_default().into() }
}

#[cfg(not(windows))]
pub use other::*;
#[cfg(not(windows))]
mod other {
    use super::*;
    use crate::sys::unsupported;
    /// Make sure explorer.exe and the taskbar are running and in front. The caller minimises or closes its window afterwards.
    pub fn ensure_shell() -> Result<()> { unsupported() }
    pub fn activate_existing() -> Result<()> { unsupported() }
    pub fn alert(_text: &str) {}
    /// Bring our own window back after a game, without fighting overlays.
    pub fn restore_focus(_hwnd: isize) -> Result<()> { unsupported() }
    /// HKCU Run entry. Never replaces the Winlogon shell.
    pub fn foreground() -> isize { 0 }
    pub fn take_focus(_hwnd: isize) {}
    pub fn set_start_with_windows(_on: bool) -> Result<()> { unsupported() }
    pub fn recycle(_path: &std::path::Path) -> Result<()> { unsupported() }
    /// Windows accent and light/dark preference: (accent RGB, is_dark).
    pub fn system_theme() -> Option<(u32, bool)> { None }
    pub(super) fn open(_uri: &str) -> Result<()> { unsupported() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_listed_schemes_open() {
        for ok in ["https://store.steampowered.com", "STEAM://open/main", "ms-settings:notifications", "com.epicgames.launcher://apps/x?action=launch"] {
            assert!(allowed(ok), "{ok}");
        }
        for bad in ["file:///C:/x.exe", r"C:\Windows\System32\cmd.exe", "cmd.exe", "ms-msdt:/id", "javascript:1", "", "https", " https://x", "http://a\r\nb"] {
            assert!(!allowed(bad), "{bad:?}");
            assert!(open_uri(bad).is_err());
        }
    }
    #[test]
    fn overlays_and_accent() {
        assert!(is_overlay("GameBar.exe") && is_overlay("ArmouryCrateSE.exe") && !is_overlay("explorer.exe") && !is_overlay("eldenring.exe"));
        assert_eq!(abgr_to_rgb(0xFF112233), 0x332211);
    }
}
