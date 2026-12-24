//! Handheld detection and control.
//! Rules: every write is clamped to the device's own limits, is read back where the firmware allows it,
//! and happens only from an explicit user action. Unknown models get no write access at all.
mod asus;
mod hid;
mod os;

use anyhow::{Result, bail, ensure};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Model { RogAlly, RogAllyX, XboxAlly, XboxAllyX, LegionGo, MsiClaw, #[default] Unknown }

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
    /// Running right now. Power and fan writes are refused while it is.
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

const HANDHELD_COMPANION: &str = "HandheldCompanion.exe";

/// Exact SMBIOS strings. Boards: Handheld Companion IDevice.cs; RC71, RC72 and RC73XA also in the kernel's asus-armoury.h.
fn identify(b: &os::Board) -> (Model, String) {
    let is = |text: &str, wanted: &str| text.eq_ignore_ascii_case(wanted);
    let known = if is(&b.maker, "ASUSTeK COMPUTER INC.") {
        match b.board.as_str() {
            "RC71L" => Some((Model::RogAlly, "ROG Ally")),
            "RC72LA" => Some((Model::RogAllyX, "ROG Ally X")),
            "RC73YA" => Some((Model::XboxAlly, "ROG Xbox Ally")),
            "RC73XA" => Some((Model::XboxAllyX, "ROG Xbox Ally X")),
            _ => None,
        }
    } else if is(&b.maker, "LENOVO") {
        match b.product.as_str() {
            "83E1" => Some((Model::LegionGo, "Legion Go")),
            "83N0" | "83N1" => Some((Model::LegionGo, "Legion Go 2")),
            "83L3" | "83N6" | "83Q2" | "83Q3" => Some((Model::LegionGo, "Legion Go S")),
            _ => None,
        }
    } else if is(&b.maker, "Micro-Star International Co., Ltd.") {
        match b.board.as_str() {
            "MS-1T41" => Some((Model::MsiClaw, "MSI Claw A1M")),
            "MS-1T42" => Some((Model::MsiClaw, "MSI Claw 7 AI+")),
            "MS-1T52" => Some((Model::MsiClaw, "MSI Claw 8 AI+")),
            "MS-1T8K" => Some((Model::MsiClaw, "MSI Claw A8")),
            _ => None,
        }
    } else {
        None
    };
    known.map_or_else(|| (Model::Unknown, b.product.clone()), |(m, n)| (m, n.to_owned()))
}

fn device() -> &'static (Model, String) {
    static DEVICE: OnceLock<(Model, String)> = OnceLock::new();
    DEVICE.get_or_init(|| identify(&os::board()))
}

/// Kept only once the driver answered, so a driver that starts late is still found.
fn probe(atk: &os::Atk) -> asus::Probe {
    static PROBE: OnceLock<asus::Probe> = OnceLock::new();
    if let Some(p) = PROBE.get() { return *p; }
    let p = asus::probe(&|r| atk.call(r));
    if p != asus::Probe::default() { let _ = PROBE.set(p); }
    p
}

static SESSION: Mutex<asus::Session> = Mutex::new(asus::Session { profile: None, watts: None });
fn session() -> std::sync::MutexGuard<'static, asus::Session> { SESSION.lock().unwrap_or_else(|e| e.into_inner()) }

/// Never writes. `profile` and `watts` are what this process last set, because the firmware does not report them.
/// `vrr` stays None: Windows has no documented way to read whether variable refresh is active.
pub fn read() -> State {
    static ARMOURY: OnceLock<bool> = OnceLock::new();
    static DEDICATED: OnceLock<Option<u32>> = OnceLock::new(); // changes only with a reboot
    static CONTROLLER: OnceLock<(bool, bool)> = OnceLock::new();

    let (model, name) = device();
    let on_ac = os::on_ac();
    let boost = os::boost();
    let mut s = State {
        model: *model,
        model_name: name.clone(),
        cpu_boost: boost.map(|(ac, dc)| if on_ac { ac != 0 } else { dc != 0 }),
        vram_now_mb: *DEDICATED.get_or_init(os::dedicated_mb),
        ..State::default()
    };
    s.caps.cpu_boost = *model != Model::Unknown && boost.is_some();
    s.caps.handheld_companion = os::is_running(HANDHELD_COMPANION);
    let (Some(limits), Some(product)) = (asus::limits(*model, on_ac), hid::product_id(*model)) else { return s };

    s.caps.armoury_crate = *ARMOURY.get_or_init(os::armoury_installed);
    let found = |report| os::Hid::open(product, report).is_ok();
    (s.caps.led, s.caps.pad_mode) = CONTROLLER.get().copied().unwrap_or_else(|| {
        let c = (found(hid::AURA), found(hid::INPUT));
        if c == (true, true) { let _ = CONTROLLER.set(c); }
        c
    });
    if let Ok(atk) = os::Atk::open() {
        let call: asus::Call = &|r| atk.call(r);
        let p = probe(&atk);
        s.caps.profiles = p.profiles;
        s.caps.watts = p.watts.then_some(limits.sustained);
        s.caps.fan_curve = p.fan_curve;
        s.fan_rpm = asus::fan_rpm(call);
        s.cpu_temp_c = asus::cpu_temp(call);
        if p.vram {
            s.caps.vram_options = asus::vram_options();
            s.vram = asus::vram(call);
        }
        let last = *session();
        s.profile = last.profile;
        s.watts = last.watts.filter(|_| last.profile == Some(Profile::Custom));
    }
    s
}

/// A profile change resets wattage and fan curve in the firmware: apply the profile first.
pub fn apply(c: Change) -> Result<Applied> {
    let (model, name) = device();
    ensure!(*model != Model::Unknown, "This handheld is not recognised, so its hardware settings are read-only");
    if let Change::CpuBoost(on) = c {
        let (ac, dc) = os::boost().ok_or_else(|| anyhow::anyhow!("Windows does not offer the CPU boost setting"))?;
        let next = |now: u32| match (on, now) { (false, _) => 0, (true, 0) => 2, (true, kept) => kept }; // 2 is Aggressive
        let want = (next(ac), next(dc));
        os::set_boost(want.0, want.1)?;
        ensure!(os::boost() == Some(want), "Windows did not keep the CPU boost setting");
        return Ok(Applied::Now);
    }
    let (Some(limits), Some(product)) = (asus::limits(*model, os::on_ac()), hid::product_id(*model)) else {
        bail!("This control is not available on the {name}");
    };
    match c {
        Change::Led(led) => hid::set_led(&os::Hid::open(product, hid::AURA)?, led)?,
        Change::PadMode(mode) => hid::set_pad_mode(&os::Hid::open(product, hid::INPUT)?, mode)?,
        other => {
            // A profile change also resets watts and fans, so it counts as writing them.
            ensure!(matches!(other, Change::Vram(_)) || !os::is_running(HANDHELD_COMPANION),
                "Handheld Companion is running and controls power and fans. Close it first");
            let atk = os::Atk::open()?;
            return asus::apply(&|r| atk.call(r), probe(&atk), limits, &mut session(), other);
        }
    }
    Ok(Applied::Now)
}

pub fn open_armoury_crate() -> Result<()> { os::launch_armoury() }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_match_exactly() {
        let id = |maker: &str, board: &str, product: &str| {
            identify(&os::Board { maker: maker.into(), board: board.into(), product: product.into() })
        };
        assert_eq!(id("ASUSTeK COMPUTER INC.", "RC71L", "ROG Ally RC71L_RC71L"), (Model::RogAlly, "ROG Ally".into()));
        assert_eq!(id("ASUSTeK COMPUTER INC.", "RC72LA", "").0, Model::RogAllyX);
        assert_eq!(id("ASUSTeK COMPUTER INC.", "RC73YA", ""), (Model::XboxAlly, "ROG Xbox Ally".into()));
        assert_eq!(id("ASUSTeK COMPUTER INC.", "RC73XA", "").0, Model::XboxAllyX);
        assert_eq!(id("LENOVO", "LNVNB161216", "83E1").0, Model::LegionGo);
        assert_eq!(id("Micro-Star International Co., Ltd.", "MS-1T41", "Claw A1M").0, Model::MsiClaw);
        for (maker, board, product) in [
            ("ASUSTeK COMPUTER INC.", "RC74XA", "ROG Xbox Ally X20"), ("ASUSTeK COMPUTER INC.", "RC71L2", "x"),
            ("ASUSTeK COMPUTER INC.", "GA403", "ROG Ally RC71L"), ("Other", "RC71L", "x"), ("", "", ""),
        ] {
            assert_eq!(id(maker, board, product), (Model::Unknown, product.into()));
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn unknown_machine_is_read_only() {
        assert_eq!(read().caps, Caps::default());
        assert!(apply(Change::CpuBoost(false)).is_err());
        assert!(apply(Change::Vram(Vram::Auto)).is_err());
    }
}
