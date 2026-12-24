//! ASUS firmware calls for the ROG Ally: device IDs, value encoding and validation.
//! Sources: "kernel" is drivers/platform/x86/asus-wmi.c, asus-armoury.{c,h} and
//! include/linux/platform_data/x86/asus-wmi.h (Linux 7.3). "G-Helper" is app/AsusACPI.cs.
use super::{Applied, Change, FanCurve, Model, Profile, Vram, Watts};
use anyhow::{Result, bail, ensure};

/// One firmware call: request bytes in, 16 reply bytes out.
pub type Call<'a> = &'a dyn Fn(&[u8]) -> Result<[u8; 16]>;

const DSTS: u32 = 0x5354_5344; // kernel asus-wmi.h METHODID_DSTS, G-Helper DSTS
const DEVS: u32 = 0x5356_4544; // kernel asus-wmi.h METHODID_DEVS, G-Helper DEVS

const PROFILE: u32 = 0x0012_0075; // kernel THROTTLE_THERMAL_POLICY, G-Helper PerformanceMode
const PPT_SUSTAINED: u32 = 0x0012_00A3; // kernel PPT_PL1_SPL, G-Helper PPT_APUA3
const PPT_SLOW: u32 = 0x0012_00A0; // kernel PPT_PL2_SPPT, G-Helper PPT_APUA0
const PPT_FAST: u32 = 0x0012_00C1; // kernel PPT_PL3_FPPT, G-Helper PPT_APUC1
const CPU_FAN: u32 = 0x0011_0013; // kernel CPU_FAN_CTRL, G-Helper CPU_Fan
const CPU_FAN_CURVE: u32 = 0x0011_0024; // kernel CPU_FAN_CURVE, G-Helper DevsCPUFanCurve
const GPU_FAN_CURVE: u32 = 0x0011_0025; // kernel GPU_FAN_CURVE, G-Helper DevsGPUFanCurve
const CPU_TEMP: u32 = 0x0012_0094; // G-Helper Temp_CPU only; the kernel has no such ID. Read-only use.
const UMA: u32 = 0x0006_00C1; // kernel APU_MEM, G-Helper APU_MEM

/// Inclusive (min, max) watts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits { pub sustained: (u8, u8), pub slow: (u8, u8), pub fast: (u8, u8) }

/// kernel asus-armoury.h, entries RC71 and RC72, which are identical, and RC73XA. The kernel has none for the
/// RC73YA, so that one keeps to AMD's rating for its Ryzen Z2 A chip (cTDP 6-20 W), boost included.
/// G-Helper allows 5..=50 W; the kernel range is narrower.
pub fn limits(model: Model, on_ac: bool) -> Option<Limits> {
    match (model, on_ac) {
        (Model::RogAlly | Model::RogAllyX, true) => Some(Limits { sustained: (7, 30), slow: (15, 43), fast: (15, 53) }),
        (Model::RogAlly | Model::RogAllyX, false) => Some(Limits { sustained: (7, 25), slow: (15, 30), fast: (15, 35) }),
        (Model::XboxAllyX, true) => Some(Limits { sustained: (7, 35), slow: (14, 45), fast: (19, 55) }),
        (Model::XboxAllyX, false) => Some(Limits { sustained: (7, 35), slow: (13, 45), fast: (19, 55) }),
        (Model::XboxAlly, _) => Some(Limits { sustained: (6, 20), slow: (6, 20), fast: (6, 20) }),
        _ => None,
    }
}

/// ASUS documents 4 GB as the default and 8 GB as the maximum for the Ally
/// (rog.asus.com, "How to increase the ROG Ally's VRAM allocation").
pub fn vram_options() -> Vec<Vram> {
    vec![Vram::Auto, Vram::Gb(4), Vram::Gb(5), Vram::Gb(6), Vram::Gb(7), Vram::Gb(8)]
}

/// The caller only sees the sustained range, so a boost limit outside its own range is moved to the nearest allowed value.
fn fit_watts(w: Watts, l: Limits) -> Result<Watts> {
    let (min, max) = l.sustained;
    ensure!((min..=max).contains(&w.sustained), "Sustained power must be between {min} W and {max} W on the current power source");
    ensure!(w.sustained <= w.slow && w.slow <= w.fast, "Power limits must rise from sustained to slow to fast");
    Ok(Watts { slow: w.slow.clamp(l.slow.0, l.slow.1), fast: w.fast.clamp(l.fast.0, l.fast.1), ..w })
}

/// Lowest duty allowed at each temperature. Below the stock Ally curve in Handheld Companion's ROGAlly.cs
/// (26 % at 68 °C, 41 % at 77 °C, 48 % at 81 °C, 69 % at 98 °C), so the stock curve always passes.
const FAN_FLOOR: [(u8, u8); 4] = [(70, 25), (80, 40), (90, 45), (100, 60)];

fn check_curve(c: &FanCurve) -> Result<()> {
    ensure!(c.iter().all(|p| (20..=100).contains(&p.0) && p.1 <= 100), "Fan points must be 20 to 100 °C and 0 to 100 %");
    ensure!(c.is_sorted_by(|a, b| a.0 <= b.0 && a.1 <= b.1), "Fan speed and temperature must not fall from one point to the next");
    for (temp, floor) in FAN_FLOOR {
        // Whether the firmware interpolates is not documented, so only points already reached count.
        let duty = c.iter().filter(|p| p.0 <= temp).map(|p| p.1).max().unwrap_or(0);
        ensure!(duty >= floor, "The fan must run at {floor} % or more by {temp} °C");
    }
    Ok(())
}

/// Eight temperatures, then eight duties in percent. kernel fan_curve_write, G-Helper SetFanCurve.
fn curve_bytes(c: &FanCurve) -> [u8; 16] {
    let mut b = [0; 16];
    for (i, (temp, duty)) in c.iter().enumerate() {
        b[i] = *temp;
        // Handheld Companion AsusACPI.cs caps at 99 because some BIOS versions misbehave at 100. G-Helper sends 100.
        b[i + 8] = (*duty).min(99);
    }
    b
}

/// A fan curve reply has no presence bit; unsupported IDs give an error code or zeroes. kernel asus_wmi_evaluate_method_buf.
fn is_curve(b: &[u8; 16]) -> bool {
    let (temps, duties) = b.split_at(8);
    temps.is_sorted() && temps.iter().all(|t| (1..=120).contains(t)) && duties.iter().all(|d| *d <= 100) && duties.iter().any(|d| *d > 0)
}

fn uma_code(v: Vram) -> Result<u32> {
    // kernel apu_mem_map and G-Helper apuMemEnum agree. 0x100 and 0x101 must never be written: the kernel refuses
    // them as unsafe. A kernel comment calls the index "+ 1 GB"; G-Helper's labels and ASUS's 8 GB maximum say index = GB.
    Ok(match v {
        Vram::Auto => 0x000,
        Vram::Gb(4) => 0x105,
        Vram::Gb(5) => 0x107,
        Vram::Gb(6) => 0x108,
        Vram::Gb(7) => 0x109,
        Vram::Gb(8) => 0x106,
        Vram::Gb(n) => bail!("{n} GB of video memory is not an option on this handheld"),
    })
}

fn uma_from(code: u32) -> Option<Vram> {
    match code {
        0x000 | 0x100 => Some(Vram::Auto), // kernel: a read gives 0x100 after 0x000 was written
        0x102..=0x105 => Some(Vram::Gb((code - 0x101) as u8)),
        0x106 => Some(Vram::Gb(8)),
        0x107..=0x109 => Some(Vram::Gb((code - 0x102) as u8)),
        _ => None,
    }
}

/// Method, argument length, device ID, arguments. G-Helper CallMethod.
fn request(method: u32, id: u32, args: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(12 + args.len());
    for word in [method, 4 + args.len() as u32, id] { b.extend(word.to_le_bytes()); }
    b.extend(args);
    b
}

fn word(reply: &[u8; 16]) -> u32 { u32::from_le_bytes([reply[0], reply[1], reply[2], reply[3]]) }

/// Bit 16 marks a present device (kernel DSTS_PRESENCE_BIT); 0xFFFFFFFE is "unsupported method" and has that bit set too.
fn value(raw: u32) -> Option<u32> { (raw & 0x8001_0000 == 0x0001_0000).then_some(raw & 0xFFFF) }

fn get(call: Call, id: u32) -> Option<u32> { call(&request(DSTS, id, &[0; 4])).ok().and_then(|r| value(word(&r))) }

fn set(call: Call, id: u32, args: &[u8], what: &str) -> Result<()> {
    let r = word(&call(&request(DEVS, id, args))?);
    ensure!(r == 1, "The firmware rejected the {what} (code {r:#x})"); // 1 is success in the kernel and G-Helper
    Ok(())
}

fn has_curve(call: Call, id: u32) -> bool { call(&request(DSTS, id, &[0; 4])).is_ok_and(|r| is_curve(&r)) }

/// Which controls this firmware answers for. Fixed for the life of the machine, so the caller keeps it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Probe { pub profiles: bool, pub watts: bool, pub fan_curve: bool, pub vram: bool }

pub fn probe(call: Call) -> Probe {
    Probe {
        profiles: get(call, PROFILE).is_some(),
        watts: [PPT_SUSTAINED, PPT_SLOW, PPT_FAST].iter().all(|id| get(call, *id).is_some()),
        fan_curve: has_curve(call, CPU_FAN_CURVE) && has_curve(call, GPU_FAN_CURVE),
        vram: get(call, UMA).is_some(),
    }
}

/// Reported in hundreds of RPM. kernel fan1_input, G-Helper GetFan, which treats more than 120 as invalid.
pub fn fan_rpm(call: Call) -> Option<u32> { get(call, CPU_FAN).filter(|v| *v <= 120).map(|v| v * 100) }
pub fn cpu_temp(call: Call) -> Option<u32> { get(call, CPU_TEMP).filter(|v| (1..=120).contains(v)) }
pub fn vram(call: Call) -> Option<Vram> { get(call, UMA).and_then(uma_from) }

/// What this process last set. Neither source reads the profile or the wattage back: the firmware does not report them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Session { pub profile: Option<Profile>, pub watts: Option<Watts> }

fn set_profile(call: Call, p: Profile) -> Result<()> {
    // kernel ASUS_THROTTLE_THERMAL_POLICY_*, G-Helper AsusMode
    let code: u32 = match p {
        Profile::Performance => 0,
        Profile::Turbo => 1,
        Profile::Silent => 2,
        Profile::Custom => bail!("Custom is not a firmware profile"),
    };
    set(call, PROFILE, &code.to_le_bytes(), "power profile")
}

pub fn apply(call: Call, probe: Probe, limits: Limits, s: &mut Session, c: Change) -> Result<Applied> {
    match c {
        Change::Profile(Profile::Custom) => match s.watts {
            Some(w) => return apply(call, probe, limits, s, Change::Watts(w)),
            None => bail!("Set the wattage first. The Custom profile uses it"),
        },
        Change::Profile(p) => {
            ensure!(probe.profiles, "This firmware does not offer power profiles");
            set_profile(call, p)?; // also resets the wattage and the fan curve to the profile's own
            s.profile = Some(p);
        }
        Change::Watts(w) => {
            ensure!(probe.watts, "This firmware does not offer wattage control");
            let w = fit_watts(w, limits)?;
            for (id, watts) in [(PPT_SUSTAINED, w.sustained), (PPT_SLOW, w.slow), (PPT_FAST, w.fast)] {
                if let Err(e) = set(call, id, &u32::from(watts).to_le_bytes(), "power limit") {
                    *s = Session::default(); // some limits may already have changed
                    return Err(e.context("Wattage was not fully applied. Choose a power profile to reset it"));
                }
            }
            *s = Session { profile: Some(Profile::Custom), watts: Some(w) };
        }
        Change::FanCurve(curve) => {
            ensure!(probe.fan_curve, "This firmware does not offer fan curves");
            check_curve(&curve)?;
            let bytes = curve_bytes(&curve);
            let written = set(call, CPU_FAN_CURVE, &bytes, "fan curve").and_then(|()| set(call, GPU_FAN_CURVE, &bytes, "fan curve"));
            if let Err(e) = written {
                // Writing the profile is how the kernel and G-Helper return the fans to automatic.
                let base = s.profile.filter(|p| *p != Profile::Custom).unwrap_or(Profile::Performance);
                set_profile(call, base).map_err(|r| anyhow::anyhow!("{e}. The fans could not be returned to automatic either: {r}"))?;
                s.profile = Some(base);
                return Err(e.context("The fans were returned to automatic"));
            }
        }
        Change::Vram(v) => {
            ensure!(probe.vram, "This firmware does not offer video memory control");
            set(call, UMA, &uma_code(v)?.to_le_bytes(), "video memory size")?;
            ensure!(vram(call) == Some(v), "The firmware did not keep the new video memory size");
            return Ok(Applied::NeedsReboot);
        }
        Change::CpuBoost(_) | Change::Led(_) | Change::PadMode(_) => bail!("Not a firmware setting"),
    }
    Ok(Applied::Now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    const CURVE: FanCurve = [(58, 8), (61, 17), (64, 22), (68, 26), (72, 34), (77, 41), (81, 48), (98, 69)];
    const ALL: Probe = Probe { profiles: true, watts: true, fan_curve: true, vram: true };

    /// Firmware that stores what DEVS writes and refuses the IDs in `reject`.
    struct Fake { mem: RefCell<HashMap<u32, Vec<u8>>>, log: RefCell<Vec<(u32, Vec<u8>)>>, reject: Vec<u32> }
    impl Fake {
        fn new(reject: &[u32]) -> Self {
            let curve = curve_bytes(&CURVE).to_vec();
            let mut mem: HashMap<u32, Vec<u8>> = [PROFILE, PPT_SUSTAINED, PPT_SLOW, PPT_FAST, UMA].map(|id| (id, vec![0; 4])).into();
            mem.extend([(CPU_FAN, vec![42, 0, 0, 0]), (CPU_TEMP, vec![61, 0, 0, 0]), (CPU_FAN_CURVE, curve.clone()), (GPU_FAN_CURVE, curve)]);
            Self { mem: mem.into(), log: vec![].into(), reject: reject.to_vec() }
        }
        fn call(&self, r: &[u8]) -> Result<[u8; 16]> {
            let at = |i: usize| u32::from_le_bytes(r[i..i + 4].try_into().unwrap());
            let (method, len, id, args) = (at(0), at(4), at(8), r[12..].to_vec());
            assert_eq!(len as usize, 4 + args.len());
            let mut out = [0; 16];
            if method == DEVS {
                self.log.borrow_mut().push((id, args.clone()));
                if !self.reject.contains(&id) {
                    self.mem.borrow_mut().insert(id, args);
                    out[0] = 1;
                }
            } else {
                assert_eq!(method, DSTS);
                match self.mem.borrow().get(&id) {
                    Some(v) if v.len() == 16 => out.copy_from_slice(v),
                    Some(v) => { out[..4].copy_from_slice(v); out[2] |= 1; }
                    None => out[..4].copy_from_slice(&0xFFFF_FFFE_u32.to_le_bytes()),
                }
            }
            Ok(out)
        }
        fn apply(&self, s: &mut Session, c: Change) -> Result<Applied> {
            apply(&|r| self.call(r), ALL, limits(Model::RogAlly, true).unwrap(), s, c)
        }
    }

    #[test]
    fn request_layout() {
        assert_eq!(request(DEVS, PPT_SUSTAINED, &15u32.to_le_bytes()),
            [0x44, 0x45, 0x56, 0x53, 8, 0, 0, 0, 0xA3, 0, 0x12, 0, 15, 0, 0, 0]);
        assert_eq!(request(DEVS, CPU_FAN_CURVE, &[0; 16]).len(), 28);
    }

    #[test]
    fn status_words() {
        assert_eq!(value(0x0001_0105), Some(0x105));
        assert_eq!(value(0), None);
        assert_eq!(value(0xFFFF_FFFE), None);
    }

    #[test]
    fn watt_rules() {
        let ac = limits(Model::RogAlly, true).unwrap();
        let dc = limits(Model::RogAllyX, false).unwrap();
        let w = |sustained, slow, fast| Watts { sustained, slow, fast };
        assert_eq!(fit_watts(w(15, 20, 25), ac).unwrap(), w(15, 20, 25));
        assert_eq!(fit_watts(w(7, 7, 7), ac).unwrap(), w(7, 15, 15));
        assert_eq!(fit_watts(w(25, 43, 53), dc).unwrap(), w(25, 30, 35));
        assert!(fit_watts(w(30, 30, 30), dc).is_err());
        assert!(fit_watts(w(6, 15, 15), ac).is_err());
        assert!(fit_watts(w(31, 43, 53), ac).is_err());
        assert!(fit_watts(w(20, 15, 25), ac).is_err());
        assert!(fit_watts(w(20, 25, 22), ac).is_err());
        assert_eq!(limits(Model::LegionGo, true), None);
        assert_eq!(limits(Model::Unknown, true), None);
    }

    #[test]
    fn curve_rules() {
        assert!(check_curve(&CURVE).is_ok());
        assert_eq!(curve_bytes(&CURVE), [58, 61, 64, 68, 72, 77, 81, 98, 8, 17, 22, 26, 34, 41, 48, 69]);
        assert!(check_curve(&[(20, 0), (30, 0), (40, 0), (50, 0), (60, 0), (70, 0), (80, 0), (90, 0)]).is_err());
        // Enough at 100 °C, but nothing until then.
        assert!(check_curve(&[(30, 0), (40, 0), (50, 0), (60, 0), (70, 0), (80, 0), (99, 0), (100, 100)]).is_err());
        // Ends early at a duty that is too low for 100 °C.
        assert!(check_curve(&[(30, 50); 8]).is_err());
        assert!(check_curve(&[(30, 100); 8]).is_ok());
        let mut falls = CURVE;
        falls[7].1 = 40;
        assert!(check_curve(&falls).is_err());
        let mut hot = CURVE;
        hot[7].0 = 120;
        assert!(check_curve(&hot).is_err());
        assert!(is_curve(&curve_bytes(&CURVE)));
        assert!(!is_curve(&[0; 16]));
        let mut unsupported = [0; 16];
        unsupported[..4].copy_from_slice(&0xFFFF_FFFE_u32.to_le_bytes());
        assert!(!is_curve(&unsupported));
    }

    #[test]
    fn uma_codes() {
        for v in vram_options() {
            let code = uma_code(v).unwrap();
            assert!(code != 0x100 && code != 0x101);
            assert_eq!(uma_from(code), Some(v));
        }
        assert_eq!(uma_code(Vram::Gb(8)).unwrap(), 0x106);
        assert_eq!(uma_from(0x100), Some(Vram::Auto));
        assert_eq!(uma_from(0x104), Some(Vram::Gb(3)));
        assert_eq!(uma_from(0x101), None);
        assert!(uma_code(Vram::Gb(0)).is_err() && uma_code(Vram::Gb(16)).is_err());
    }

    #[test]
    fn probe_and_sensors() {
        let f = Fake::new(&[]);
        assert_eq!(probe(&|r| f.call(r)), ALL);
        assert_eq!((fan_rpm(&|r| f.call(r)), cpu_temp(&|r| f.call(r))), (Some(4200), Some(61)));
        assert!(f.log.borrow().is_empty(), "reading must not write");
        f.mem.borrow_mut().clear();
        assert_eq!(probe(&|r| f.call(r)), Probe::default());
        assert_eq!(fan_rpm(&|r| f.call(r)), None);
    }

    #[test]
    fn profile_and_custom() {
        let (f, mut s) = (Fake::new(&[]), Session::default());
        assert!(f.apply(&mut s, Change::Profile(Profile::Custom)).is_err());
        let w = Watts { sustained: 15, slow: 20, fast: 25 };
        f.apply(&mut s, Change::Watts(w)).unwrap();
        assert_eq!(s, Session { profile: Some(Profile::Custom), watts: Some(w) });
        f.apply(&mut s, Change::Profile(Profile::Silent)).unwrap();
        assert_eq!(f.log.borrow().last().unwrap(), &(PROFILE, vec![2, 0, 0, 0]));
        f.apply(&mut s, Change::Profile(Profile::Custom)).unwrap();
        assert_eq!(f.log.borrow().last().unwrap(), &(PPT_FAST, vec![25, 0, 0, 0]));
        assert_eq!(s.profile, Some(Profile::Custom));
    }

    #[test]
    fn failures_leave_safe_state() {
        let (f, mut s) = (Fake::new(&[PPT_FAST]), Session::default());
        assert!(f.apply(&mut s, Change::Watts(Watts { sustained: 15, slow: 20, fast: 25 })).is_err());
        assert_eq!(s, Session::default());

        let f = Fake::new(&[GPU_FAN_CURVE]);
        s.profile = Some(Profile::Turbo);
        assert!(f.apply(&mut s, Change::FanCurve(CURVE)).is_err());
        assert_eq!(f.log.borrow().last().unwrap(), &(PROFILE, vec![1, 0, 0, 0]));

        let f = Fake::new(&[]);
        assert!(f.apply(&mut s, Change::FanCurve([(50, 0); 8])).is_err());
        assert!(f.log.borrow().is_empty());
    }

    #[test]
    fn vram_reads_back() {
        let (f, mut s) = (Fake::new(&[]), Session::default());
        assert_eq!(f.apply(&mut s, Change::Vram(Vram::Gb(6))).unwrap(), Applied::NeedsReboot);
        assert_eq!(vram(&|r| f.call(r)), Some(Vram::Gb(6)));
        // Firmware that says yes and does nothing.
        let deaf = |r: &[u8]| { let mut out = f.call(r)?; if r[1] == b'S' { out[..4].copy_from_slice(&0x0001_0105_u32.to_le_bytes()); } Ok(out) };
        assert!(apply(&deaf, ALL, limits(Model::RogAlly, true).unwrap(), &mut s, Change::Vram(Vram::Gb(8))).is_err());
    }
}
