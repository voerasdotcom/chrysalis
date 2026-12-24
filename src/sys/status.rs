//! Status bar readings and Quick Settings.
use anyhow::Result;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Radio { #[default] Absent, Off, On, Connected }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub battery_pct: Option<u8>,
    pub charging: bool,
    pub wifi: Radio,
    pub bluetooth: Radio,
    pub volume: Option<f32>,
    pub muted: bool,
    pub brightness: Option<u8>,
    pub refresh_hz: Option<u32>,
    pub refresh_options: Vec<u32>,
    /// None when Windows gives no supported way to read it.
    pub dnd: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Set { Wifi(bool), Bluetooth(bool), Volume(f32), Mute(bool), Brightness(u8), Refresh(u32), Dnd(bool) }

pub fn read() -> Status { Status::default() }
pub fn set(_s: Set) -> Result<()> { super::unsupported() }
