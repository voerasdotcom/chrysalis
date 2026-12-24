//! Status bar readings and Quick Settings.
use anyhow::Result;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Radio { #[default] Absent, Off, On, Connected }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub battery_pct: Option<u8>,
    pub charging: bool,
    pub wifi: Radio,
    /// Never `Connected`: only the radio state is read.
    pub bluetooth: Radio,
    pub volume: Option<f32>,
    pub muted: bool,
    pub brightness: Option<u8>,
    pub refresh_hz: Option<u32>,
    pub refresh_options: Vec<u32>,
    /// What any app on this PC is playing.
    pub media: Option<Media>,
    /// None when Windows gives no supported way to read it.
    pub dnd: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Media { pub title: String, pub artist: String, pub playing: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey { Toggle, Next, Previous }

#[derive(Clone, Debug, PartialEq)]
pub enum Set { Media(MediaKey), Wifi(bool), Bluetooth(bool), Volume(f32), Mute(bool), Brightness(u8), Refresh(u32), Dnd(bool) }

/// (percent, charging) from SYSTEM_POWER_STATUS. Flag 128 means no battery, 255 unknown.
#[cfg(any(windows, test))]
fn battery(percent: u8, flag: u8) -> (Option<u8>, bool) {
    let present = flag == 255 || flag & 128 == 0;
    ((present && percent <= 100).then_some(percent), flag != 255 && flag & (128 | 8) == 8)
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Mode { w: u32, h: u32, bpp: u32, interlaced: bool, hz: u32 }

/// Refresh rates listed for the current resolution. 0 and 1 mean "hardware default".
#[cfg(any(windows, test))]
fn rates(cur: Mode, all: &[Mode]) -> Vec<u32> {
    let mut v: Vec<u32> = all.iter().filter(|m| m.hz > 1 && Mode { hz: cur.hz, ..**m } == cur).map(|m| m.hz).collect();
    v.sort_unstable();
    v.dedup();
    v
}

#[cfg(not(windows))]
pub fn read() -> Status { Status::default() }
#[cfg(not(windows))]
pub fn set(_s: Set) -> Result<()> { super::unsupported() }
#[cfg(windows)]
pub use win::{read, set};

#[cfg(windows)]
mod win {
    use super::*;
    use anyhow::{Context, bail, ensure};
    use std::cell::RefCell;
    use windows::{
        Devices::Radios::{self, RadioAccessStatus, RadioKind, RadioState},
        Media::Control::{GlobalSystemMediaTransportControlsSession as Player, GlobalSystemMediaTransportControlsSessionManager as Players, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback},
        Networking::Connectivity::{ConnectionProfile, NetworkConnectivityLevel, NetworkInformation},
        Win32::{
            Graphics::Gdi::*,
            Media::Audio::{Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender},
            System::{Com::*, Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS}, Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE}, Variant::VARIANT, Wmi::*},
        },
        core::{BSTR, w},
    };

    /// Objects kept between readings. One set per thread; the status thread lives as long as the app.
    struct Sys {
        reads: u32,
        devices: Option<IMMDeviceEnumerator>,
        volume: Option<(String, IAudioEndpointVolume)>,
        wmi: Option<IWbemServices>,
        radios: Vec<Radios::Radio>,
        modes: Vec<Mode>,
        players: Option<Players>,
    }
    thread_local!(static SYS: RefCell<Sys> = RefCell::new({
        // Never uninitialised: the thread and the objects last until the process ends.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Sys { reads: 0, devices: None, volume: None, wmi: None, radios: vec![], modes: vec![], players: None }
    }));

    pub fn read() -> Status { SYS.with_borrow_mut(Sys::read) }

    pub fn set(s: Set) -> Result<()> {
        SYS.with_borrow_mut(|sys| match s {
            Set::Media(k) => {
                let p = sys.player()?;
                let done = match k { MediaKey::Toggle => p.TryTogglePlayPauseAsync()?, MediaKey::Next => p.TrySkipNextAsync()?, MediaKey::Previous => p.TrySkipPreviousAsync()? }.join()?;
                ensure!(done, "The player did not accept that");
                Ok(())
            }
            Set::Wifi(on) => sys.set_radio(RadioKind::WiFi, on),
            Set::Bluetooth(on) => sys.set_radio(RadioKind::Bluetooth, on),
            Set::Volume(v) => {
                ensure!(v.is_finite(), "Invalid volume");
                Ok(unsafe { sys.volume()?.SetMasterVolumeLevelScalar(v.clamp(0., 1.), std::ptr::null()) }?)
            }
            Set::Mute(on) => Ok(unsafe { sys.volume()?.SetMute(on, std::ptr::null()) }?),
            Set::Brightness(v) => sys.set_brightness(v.min(100)),
            Set::Refresh(hz) => set_refresh(hz),
            // Windows has no public API for Do Not Disturb. FocusSessionManager covers only focus sessions, and changing them needs a Microsoft token.
            Set::Dnd(_) => crate::sys::desktop::open_uri("ms-settings:notifications"),
        })
    }

    impl Sys {
        fn read(&mut self) -> Status {
            // The radio and mode lists change only when hardware comes or goes.
            if self.reads.is_multiple_of(15) { (self.radios, self.modes) = (radios().unwrap_or_default(), modes()) }
            self.reads = self.reads.wrapping_add(1);

            let mut p = SYSTEM_POWER_STATUS::default();
            let (battery_pct, charging) = if unsafe { GetSystemPowerStatus(&mut p) }.is_ok() { battery(p.BatteryLifePercent, p.BatteryFlag) } else { (None, false) };
            let (volume, muted) = match self.volume() {
                Ok(v) => unsafe { (v.GetMasterVolumeLevelScalar().ok(), v.GetMute().is_ok_and(|m| m.as_bool())) },
                Err(_) => (None, false),
            };
            if volume.is_none() { self.volume = None }
            let brightness = self.brightness();
            if brightness.is_err() { self.wmi = None }
            let mut wifi = self.radio(RadioKind::WiFi);
            if wifi == Radio::On && wlan_up() { wifi = Radio::Connected }
            let cur = current_mode().map(|m| m.1);
            Status {
                battery_pct, charging, wifi, bluetooth: self.radio(RadioKind::Bluetooth), volume, muted,
                brightness: brightness.ok().flatten(),
                refresh_hz: cur.map(|m| m.hz).filter(|hz| *hz > 1),
                refresh_options: cur.map(|m| rates(m, &self.modes)).unwrap_or_default(),
                media: self.media().ok(),
                dnd: None,
            }
        }

        /// The app Windows itself would control with the media keys. An error means nothing is playing.
        fn player(&mut self) -> windows::core::Result<Player> {
            if self.players.is_none() { self.players = Some(Players::RequestAsync()?.join()?) }
            self.players.as_ref().ok_or_else(windows::core::Error::empty)?.GetCurrentSession()
        }
        fn media(&mut self) -> windows::core::Result<Media> {
            let p = self.player()?;
            let about = p.TryGetMediaPropertiesAsync()?.join()?;
            Ok(Media { title: about.Title()?.to_string_lossy(), artist: about.Artist()?.to_string_lossy(), playing: p.GetPlaybackInfo()?.PlaybackStatus()? == Playback::Playing })
        }

        /// The default output can change at any time, so its id is checked on every use.
        fn volume(&mut self) -> Result<IAudioEndpointVolume> {
            unsafe {
                if self.devices.is_none() { self.devices = Some(CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?) }
                let device = self.devices.as_ref().context("No audio service")?.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let raw = device.GetId()?;
                let id = raw.to_string();
                CoTaskMemFree(Some(raw.0.cast()));
                let id = id?;
                if let Some((known, v)) = &self.volume && *known == id { return Ok(v.clone()) }
                let v: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                self.volume = Some((id, v.clone()));
                Ok(v)
            }
        }

        fn wmi(&mut self) -> Result<IWbemServices> {
            if let Some(s) = &self.wmi { return Ok(s.clone()) }
            unsafe {
                let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
                let e = BSTR::new();
                let s = locator.ConnectServer(&BSTR::from(r"ROOT\WMI"), &e, &e, &e, WBEM_FLAG_CONNECT_USE_MAX_WAIT.0, &e, None)?;
                CoSetProxyBlanket(&s, RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, None, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?;
                self.wmi = Some(s.clone());
                Ok(s)
            }
        }

        /// First object of a query. Ok(None) when there is none, as on a desktop monitor.
        fn first(&mut self, query: &str) -> Result<Option<IWbemClassObject>> {
            unsafe {
                let rows = self.wmi()?.ExecQuery(&BSTR::from("WQL"), &BSTR::from(query), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None)?;
                let (mut row, mut n) = ([None], 0);
                match rows.Next(1000, &mut row, &mut n).ok() {
                    // Machines without a controllable panel report this instead of an empty list.
                    Err(e) if e.code().0 == WBEM_E_NOT_SUPPORTED.0 => return Ok(None),
                    r => r?,
                }
                let [row] = row;
                Ok(row)
            }
        }

        fn brightness(&mut self) -> Result<Option<u8>> {
            let Some(row) = self.first("SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active = TRUE")? else { return Ok(None) };
            Ok(Some(u32::try_from(&property(&row, w!("CurrentBrightness"))?)?.min(100) as u8))
        }

        fn set_brightness(&mut self, v: u8) -> Result<()> {
            let class = BSTR::from("WmiMonitorBrightnessMethods");
            let row = self.first("SELECT * FROM WmiMonitorBrightnessMethods WHERE Active = TRUE")?.context("This display has no brightness control")?;
            let path = BSTR::try_from(&property(&row, w!("__PATH"))?)?;
            let wmi = self.wmi()?;
            unsafe {
                let (mut def, mut input) = (None, None);
                wmi.GetObject(&class, WBEM_GENERIC_FLAG_TYPE(0), None, Some(&mut def), None)?;
                def.context("No brightness class")?.GetMethod(w!("WmiSetBrightness"), 0, &mut input, &mut None)?;
                let args = input.context("No brightness method")?.SpawnInstance(0)?;
                args.Put(w!("Timeout"), 0, &VARIANT::from(0i32), 0)?;
                args.Put(w!("Brightness"), 0, &VARIANT::from(v), 0)?;
                Ok(wmi.ExecMethod(&path, &BSTR::from("WmiSetBrightness"), WBEM_GENERIC_FLAG_TYPE(0), None, &args, None, None)?)
            }
        }

        fn radio(&self, kind: RadioKind) -> Radio {
            let mut states = self.radios.iter().filter(|r| r.Kind() == Ok(kind)).filter_map(|r| r.State().ok()).peekable();
            if states.peek().is_none() { Radio::Absent } else if states.any(|s| s == RadioState::On) { Radio::On } else { Radio::Off }
        }

        fn set_radio(&mut self, kind: RadioKind, on: bool) -> Result<()> {
            self.radios = radios()?;
            ensure!(Radios::Radio::RequestAccessAsync()?.join()? == RadioAccessStatus::Allowed, "Windows does not allow this app to control radios");
            let mut found = false;
            for r in &self.radios {
                if r.Kind()? != kind { continue }
                found = true;
                let s = r.SetStateAsync(if on { RadioState::On } else { RadioState::Off })?.join()?;
                ensure!(s == RadioAccessStatus::Allowed, "Windows refused to switch the radio");
            }
            ensure!(found, "This device has no such radio");
            Ok(())
        }
    }

    fn radios() -> windows::core::Result<Vec<Radios::Radio>> { Ok(Radios::Radio::GetRadiosAsync()?.join()?.into_iter().collect()) }

    fn wlan_up() -> bool {
        let up = |p: &ConnectionProfile| p.IsWlanConnectionProfile().unwrap_or(false)
            && p.GetNetworkConnectivityLevel().is_ok_and(|l| l != NetworkConnectivityLevel::None);
        // The second check is for Wi-Fi without internet, or with a cable also connected.
        NetworkInformation::GetInternetConnectionProfile().is_ok_and(|p| up(&p))
            || NetworkInformation::GetConnectionProfiles().is_ok_and(|v| v.into_iter().any(|p| up(&p)))
    }

    fn property(o: &IWbemClassObject, name: windows::core::PCWSTR) -> windows::core::Result<VARIANT> {
        let mut v = VARIANT::default();
        unsafe { o.Get(name, 0, &mut v, None, None)? };
        Ok(v)
    }

    fn mode(d: &DEVMODEW) -> Mode {
        let flags = unsafe { d.Anonymous2.dmDisplayFlags };
        Mode { w: d.dmPelsWidth, h: d.dmPelsHeight, bpp: d.dmBitsPerPel, interlaced: flags & DM_INTERLACED.0 != 0, hz: d.dmDisplayFrequency }
    }
    /// Of the primary display.
    fn mode_at(i: ENUM_DISPLAY_SETTINGS_MODE) -> Option<(DEVMODEW, Mode)> {
        let mut d = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        unsafe { EnumDisplaySettingsW(None, i, &mut d) }.as_bool().then(|| (d, mode(&d)))
    }
    fn current_mode() -> Option<(DEVMODEW, Mode)> { mode_at(ENUM_CURRENT_SETTINGS) }
    fn modes() -> Vec<Mode> { (0..).map_while(|i| mode_at(ENUM_DISPLAY_SETTINGS_MODE(i))).map(|m| m.1).collect() }

    fn set_refresh(hz: u32) -> Result<()> {
        let (mut d, cur) = current_mode().context("No display")?;
        ensure!(rates(cur, &modes()).contains(&hz), "This display does not offer {hz} Hz");
        d.dmDisplayFrequency = hz;
        d.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
        let change = |flags| unsafe { ChangeDisplaySettingsExW(None, Some(&d), None, flags, None) };
        ensure!(change(CDS_TEST) == DISP_CHANGE_SUCCESSFUL, "Windows rejected {hz} Hz");
        // First for this session only; saved once the display really runs at the new rate.
        let applied = change(CDS_TYPE(0));
        if applied != DISP_CHANGE_SUCCESSFUL || current_mode().is_none_or(|m| m.1.hz != hz) {
            unsafe { ChangeDisplaySettingsExW(None, None, None, CDS_TYPE(0), None) };
            bail!("The display did not switch to {hz} Hz");
        }
        ensure!(change(CDS_UPDATEREGISTRY) == DISP_CHANGE_SUCCESSFUL, "{hz} Hz is active but could not be saved");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn battery_flags() {
        assert_eq!(battery(80, 0), (Some(80), false));
        assert_eq!(battery(80, 8 | 1), (Some(80), true));
        assert_eq!(battery(255, 128), (None, false));
        assert_eq!(battery(255, 255), (None, false));
    }
    #[test]
    fn rates_match_the_current_resolution_only() {
        let m = |w, hz| Mode { w, h: 1080, bpp: 32, interlaced: false, hz };
        let all = [m(1920, 120), m(1920, 60), m(1920, 60), m(1280, 90), m(1920, 1), Mode { interlaced: true, ..m(1920, 30) }];
        assert_eq!(rates(m(1920, 120), &all), [60, 120]);
    }
}
