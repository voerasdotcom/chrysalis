//! Handheld detection and control.
//! Rules: every write is clamped to the device's own limits, is read back where the firmware allows it,
//! and happens only from an explicit user action. Unknown models get no write access at all.
use anyhow::Result;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Model { RogAlly, RogAllyX, LegionGo, MsiClaw, #[default] Unknown }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile { Silent, Performance, Turbo, Custom }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watts { pub sustained: u8, pub slow: u8, pub fast: u8 }

/// Eight (temperature °C, duty %) points, both non-decreasing.
pub type FanCurve = [(u8, u8); 8];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedMode { Off, Static, Breathing, ColorCycle, Rainbow }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Led { pub mode: LedMode, pub rgb: u32, /// 0..=3
    pub brightness: u8 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadMode { Auto, Gamepad, Desktop }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vram { Auto, Gb(u8) }

/// What this machine supports. The UI hides everything that is false or empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Caps {
    pub profiles: bool,
    /// Lowest and highest sustained wattage allowed, given the current power source.
    pub watts: Option<(u8, u8)>,
    pub fan_curve: bool,
    pub cpu_boost: bool,
    pub led: bool,
    pub vram_options: Vec<Vram>,
    pub pad_mode: bool,
    pub armoury_crate: bool,
    pub handheld_companion: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub model: Model,
    pub model_name: String,
    pub caps: Caps,
    pub profile: Option<Profile>,
    pub watts: Option<Watts>,
    pub cpu_boost: Option<bool>,
    pub fan_rpm: Option<u32>,
    pub cpu_temp_c: Option<u32>,
    pub vram: Option<Vram>,
    /// Dedicated video memory Windows reports right now, in MB.
    pub vram_now_mb: Option<u32>,
    pub vrr: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Change { Profile(Profile), Watts(Watts), CpuBoost(bool), FanCurve(FanCurve), Led(Led), Vram(Vram), PadMode(PadMode) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied { Now, NeedsReboot }

pub fn read() -> State { State::default() }
pub fn apply(_c: Change) -> Result<Applied> { super::unsupported() }
pub fn open_armoury_crate() -> Result<()> { super::unsupported() }
