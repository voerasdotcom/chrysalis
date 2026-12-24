//! The Windows calls behind `hardware`. Other hosts report nothing.
use super::hid;
use anyhow::Result;

#[derive(Debug, Default)]
pub struct Board { pub maker: String, pub board: String, pub product: String }

#[cfg(windows)]
pub use win::*;

#[cfg(not(windows))]
mod other {
    use super::*;
    use crate::sys::unsupported;
    pub fn board() -> Board { Board::default() }
    pub fn on_ac() -> bool { false }
    pub fn is_running(_exe: &str) -> bool { false }
    pub fn boost() -> Option<(u32, u32)> { None }
    pub fn set_boost(_ac: u32, _dc: u32) -> Result<()> { unsupported() }
    pub fn dedicated_mb() -> Option<u32> { None }
    pub fn armoury_installed() -> bool { false }
    pub fn launch_armoury() -> Result<()> { unsupported() }
    pub enum Atk {}
    impl Atk {
        pub fn open() -> Result<Self> { unsupported() }
        pub fn call(&self, _request: &[u8]) -> Result<[u8; 16]> { match *self {} }
    }
    pub enum Hid {}
    impl Hid { pub fn open(_product: u16, _report: u8) -> Result<Self> { unsupported() } }
    impl hid::Pipe for Hid {
        fn feature(&self, _: &[u8]) -> Result<()> { match *self {} }
        fn output(&self, _: &[u8]) -> Result<()> { match *self {} }
        fn get_feature(&self, _: u8) -> Result<Vec<u8>> { match *self {} }
    }
}
#[cfg(not(windows))]
pub use other::*;

#[cfg(windows)]
mod win {
    use super::*;
    use anyhow::{Context, bail, ensure};
    use windows::ApplicationModel::Package;
    use windows::Management::Deployment::PackageManager;
    use windows::Win32::Devices::DeviceAndDriverInstallation::*;
    use windows::Win32::Devices::HumanInterfaceDevice::*;
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    use windows::Win32::Storage::FileSystem::*;
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Power::*;
    use windows::Win32::System::Registry::*;
    use windows::core::{GUID, HSTRING, Owned, PCWSTR, w};

    const VENDOR: u16 = 0x0B05; // kernel hid-ids.h ASUSTEK, G-Helper AsusHid.cs ASUS_ID
    const USAGE_PAGE: u16 = 0xFF31; // kernel include/linux/hid.h HID_UP_ASUSVENDOR

    pub fn board() -> Board {
        let read = |name: PCWSTR| {
            let mut buf = [0u16; 128];
            let mut size = size_of_val(&buf) as u32;
            let r = unsafe {
                RegGetValueW(HKEY_LOCAL_MACHINE, w!(r"HARDWARE\DESCRIPTION\System\BIOS"), name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size))
            };
            if r.is_err() { return String::new(); }
            let text = buf.split(|c| *c == 0).next().unwrap_or_default();
            String::from_utf16_lossy(text).trim().to_owned()
        };
        Board { maker: read(w!("SystemManufacturer")), board: read(w!("BaseBoardProduct")), product: read(w!("SystemProductName")) }
    }

    /// An unknown power source counts as battery, which has the lower limits.
    pub fn on_ac() -> bool {
        let mut s = SYSTEM_POWER_STATUS::default();
        unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.ACLineStatus == 1
    }

    pub fn is_running(exe: &str) -> bool {
        let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return false };
        let snap = unsafe { Owned::new(snap) };
        let mut p = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = unsafe { Process32FirstW(*snap, &mut p) };
        while more.is_ok() {
            let name = p.szExeFile.split(|c| *c == 0).next().unwrap_or_default();
            if String::from_utf16_lossy(name).eq_ignore_ascii_case(exe) { return true; }
            more = unsafe { Process32NextW(*snap, &mut p) };
        }
        false
    }

    // Microsoft "PERFBOOSTMODE" power setting and winnt.h GUID_PROCESSOR_SETTINGS_SUBGROUP
    const PROCESSOR: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
    const BOOST: GUID = GUID::from_u128(0xbe337238_0d82_4146_a960_4f3749d470c7);

    fn active_scheme() -> Result<GUID> {
        let mut scheme = std::ptr::null_mut();
        unsafe {
            PowerGetActiveScheme(None, &mut scheme).ok()?;
            ensure!(!scheme.is_null(), "Windows reported no power plan");
            let guid = *scheme;
            LocalFree(Some(HLOCAL(scheme.cast())));
            Ok(guid)
        }
    }

    /// Boost mode on (AC, battery) of the active power plan. 0 is off.
    pub fn boost() -> Option<(u32, u32)> {
        let scheme = active_scheme().ok()?;
        let (mut ac, mut dc) = (0, 0);
        unsafe {
            PowerReadACValueIndex(None, Some(&scheme), Some(&PROCESSOR), Some(&BOOST), &mut ac).ok().ok()?;
            WIN32_ERROR(PowerReadDCValueIndex(None, Some(&scheme), Some(&PROCESSOR), Some(&BOOST), &mut dc)).ok().ok()?;
        }
        Some((ac, dc))
    }

    pub fn set_boost(ac: u32, dc: u32) -> Result<()> {
        let scheme = active_scheme()?;
        unsafe {
            PowerWriteACValueIndex(None, &scheme, Some(&PROCESSOR), Some(&BOOST), ac).ok().context("Windows refused the CPU boost setting")?;
            WIN32_ERROR(PowerWriteDCValueIndex(None, &scheme, Some(&PROCESSOR), Some(&BOOST), dc)).ok().context("Windows refused the CPU boost setting")?;
            PowerSetActiveScheme(None, Some(&scheme)).ok()?;
        }
        Ok(())
    }

    /// Dedicated memory of the primary adapter.
    pub fn dedicated_mb() -> Option<u32> {
        let desc = unsafe { CreateDXGIFactory1::<IDXGIFactory1>().ok()?.EnumAdapters1(0).ok()?.GetDesc1().ok()? };
        u32::try_from(desc.DedicatedVideoMemory >> 20).ok()
    }

    fn armoury() -> Result<Package> {
        let packages = PackageManager::new()?.FindPackagesByUserSecurityId(&HSTRING::new())?; // empty means the current user
        for p in packages {
            if p.Id().and_then(|id| id.Name()).is_ok_and(|n| n.to_string_lossy().contains("ArmouryCrate")) { return Ok(p); }
        }
        bail!("Armoury Crate is not installed")
    }
    pub fn armoury_installed() -> bool { armoury().is_ok() }
    pub fn launch_armoury() -> Result<()> {
        let started = armoury()?.GetAppListEntries()?.GetAt(0)?.LaunchAsync()?.join()?;
        ensure!(started, "Windows could not start Armoury Crate");
        Ok(())
    }

    fn open(path: PCWSTR) -> windows::core::Result<Owned<HANDLE>> {
        let h = unsafe {
            CreateFileW(path, GENERIC_READ.0 | GENERIC_WRITE.0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None)?
        };
        Ok(unsafe { Owned::new(h) })
    }

    pub struct Atk(Owned<HANDLE>);
    impl Atk {
        pub fn open() -> Result<Self> { Ok(Self(open(w!(r"\\.\ATKACPI")).context("The ASUS system driver is not available")?)) }
        pub fn call(&self, request: &[u8]) -> Result<[u8; 16]> {
            const CONTROL: u32 = 0x0022_240C; // G-Helper AsusACPI.cs CONTROL_CODE and HC AsusACPI.cs; Windows only
            let (mut reply, mut got) = ([0u8; 16], 0);
            unsafe {
                DeviceIoControl(*self.0, CONTROL, Some(request.as_ptr().cast()), request.len() as u32, Some(reply.as_mut_ptr().cast()), 16, Some(&mut got), None)
                    .context("The ASUS system driver did not answer")?;
            }
            Ok(reply)
        }
    }

    pub struct Hid { file: Owned<HANDLE>, feature: usize, output: usize }

    struct Preparsed(PHIDP_PREPARSED_DATA);
    impl Drop for Preparsed { fn drop(&mut self) { unsafe { HidD_FreePreparsedData(self.0) }; } }

    impl Hid {
        /// The first collection of this controller on the ASUS vendor page that has the feature report.
        pub fn open(product: u16, report: u8) -> Result<Self> {
            paths(product)?.iter().find_map(|p| Self::check(p, product, report)).context("The handheld's controller was not found")
        }

        fn check(path: &[u16], product: u16, report: u8) -> Option<Self> {
            let file = open(PCWSTR(path.as_ptr())).ok()?;
            let mut ids = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
            let mut raw = PHIDP_PREPARSED_DATA::default();
            unsafe {
                if !HidD_GetAttributes(*file, &mut ids) || (ids.VendorID, ids.ProductID) != (VENDOR, product) { return None; }
                if !HidD_GetPreparsedData(*file, &mut raw) { return None; }
                let data = Preparsed(raw);
                let mut caps = HIDP_CAPS::default();
                if HidP_GetCaps(data.0, &mut caps) != HIDP_STATUS_SUCCESS || caps.UsagePage != USAGE_PAGE { return None; }
                // Vendor reports declared as arrays are listed as buttons, the others as values.
                let mut values = vec![HIDP_VALUE_CAPS::default(); caps.NumberFeatureValueCaps.into()];
                let mut buttons = vec![HIDP_BUTTON_CAPS::default(); caps.NumberFeatureButtonCaps.into()];
                let (mut nv, mut nb) = (caps.NumberFeatureValueCaps, caps.NumberFeatureButtonCaps);
                let has_value = nv > 0 && HidP_GetValueCaps(HidP_Feature, values.as_mut_ptr(), &mut nv, data.0) == HIDP_STATUS_SUCCESS
                    && values.iter().take(nv.into()).any(|c| c.ReportID == report);
                let has_button = nb > 0 && HidP_GetButtonCaps(HidP_Feature, buttons.as_mut_ptr(), &mut nb, data.0) == HIDP_STATUS_SUCCESS
                    && buttons.iter().take(nb.into()).any(|c| c.ReportID == report);
                (has_value || has_button).then_some(Self { file, feature: caps.FeatureReportByteLength.into(), output: caps.OutputReportByteLength.into() })
            }
        }
    }

    /// Windows wants every report at the full length of the collection's longest one.
    fn padded(report: &[u8], len: usize) -> Result<Vec<u8>> {
        ensure!(report.len() <= len, "The controller does not accept this command");
        let mut b = report.to_vec();
        b.resize(len, 0);
        Ok(b)
    }

    impl hid::Pipe for Hid {
        fn feature(&self, report: &[u8]) -> Result<()> {
            let b = padded(report, self.feature)?;
            ensure!(unsafe { HidD_SetFeature(*self.file, b.as_ptr().cast(), b.len() as u32) }, "The controller refused the command");
            Ok(())
        }
        /// G-Helper and HC send these as output reports, the Linux driver as feature reports.
        fn output(&self, report: &[u8]) -> Result<()> {
            if self.output < report.len() { return self.feature(report); }
            unsafe { WriteFile(*self.file, Some(&padded(report, self.output)?), None, None) }.context("The controller refused the command")
        }
        fn get_feature(&self, id: u8) -> Result<Vec<u8>> {
            let mut b = padded(&[id], self.feature)?;
            ensure!(unsafe { HidD_GetFeature(*self.file, b.as_mut_ptr().cast(), b.len() as u32) }, "The controller did not answer");
            Ok(b)
        }
    }

    struct Devices(HDEVINFO);
    impl Drop for Devices { fn drop(&mut self) { let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) }; } }

    /// Null-terminated paths of this product's HID collections.
    fn paths(product: u16) -> Result<Vec<Vec<u16>>> {
        let wanted = format!("vid_{:04x}&pid_{product:04x}", VENDOR);
        let guid = unsafe { HidD_GetHidGuid() };
        let set = Devices(unsafe { SetupDiGetClassDevsW(Some(&guid), None, None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE)? });
        let mut found = vec![];
        for index in 0.. {
            let mut face = SP_DEVICE_INTERFACE_DATA { cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
            if unsafe { SetupDiEnumDeviceInterfaces(set.0, None, &guid, index, &mut face) }.is_err() { break; }
            // u32 units keep the detail structure aligned; its path starts after the 4-byte size field.
            let mut buf = [0u32; 512];
            let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            unsafe {
                (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
                if SetupDiGetDeviceInterfaceDetailW(set.0, &face, Some(detail), size_of_val(&buf) as u32, None, None).is_err() { continue; }
            }
            let path: Vec<u16> = buf.iter().skip(1).flat_map(|v| [*v as u16, (*v >> 16) as u16]).take_while(|c| *c != 0).chain([0]).collect();
            if String::from_utf16_lossy(&path).to_ascii_lowercase().contains(&wanted) { found.push(path); }
        }
        Ok(found)
    }
}
