//! Controllers through the kernel's evdev files. Each poll asks for the present state, so there are no events to keep up with.
//! Signed-in users may read game controllers, but not keyboards, so no extra rights are needed.
use super::{Raw, merge, pad};
use std::{fs::{File, OpenOptions}, os::{fd::AsRawFd, unix::fs::OpenOptionsExt}, sync::Mutex, time::{Duration, Instant}};

const RESCAN: Duration = Duration::from_secs(2);
const KEYS: usize = 0x300 / 8;

struct Device { file: File, name: std::ffi::OsString, /// Sony and Nintendo drivers report X and Y by position, the Xbox one by letter.
    by_place: bool, /// Made by Steam Input.
    steam: bool }
struct Pads { next: Option<Instant>, list: Vec<Device> }

/// `_IOC(_IOC_READ, 'E', nr, size)`
fn read<const N: usize>(f: &File, nr: u32) -> Option<[u8; N]> {
    let mut b = [0u8; N];
    let request = 2 << 30 | (N as u32) << 16 | 0x45 << 8 | nr;
    // SAFETY: the kernel writes at most the N bytes that are part of the request.
    (unsafe { libc::ioctl(f.as_raw_fd(), request as _, b.as_mut_ptr()) } >= 0).then_some(b)
}

fn bit(b: &[u8], n: usize) -> bool { b.get(n / 8).is_some_and(|v| v >> (n % 8) & 1 == 1) }

fn open(path: &std::path::Path, name: std::ffi::OsString) -> Option<Device> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC).open(path).ok()?;
    // EVIOCGBIT(EV_KEY): only game controllers have a BTN_SOUTH.
    if !bit(&read::<KEYS>(&file, 0x21)?, 0x130) { return None }
    let id = read::<8>(&file, 0x02)?;
    let vendor = u16::from_ne_bytes([id[2], id[3]]);
    Some(Device { file, name, by_place: matches!(vendor, 0x054C | 0x057E), steam: vendor == 0x28DE && u16::from_ne_bytes([id[4], id[5]]) == 0x11FF })
}

pub fn poll() -> Raw {
    static PADS: Mutex<Pads> = Mutex::new(Pads { next: None, list: vec![] });
    let Ok(mut p) = PADS.lock() else { return Raw::default() };
    let now = Instant::now();
    if p.next.is_none_or(|t| now >= t) {
        p.next = Some(now + RESCAN);
        for e in std::fs::read_dir("/dev/input").into_iter().flatten().flatten() {
            let name = e.file_name();
            if name.to_string_lossy().starts_with("event") && !p.list.iter().any(|d| d.name == name) { p.list.extend(open(&e.path(), name)) }
        }
    }
    // Started from Steam, the real controller is there as well, and its buttons would count twice.
    let only_steam = std::env::var_os("SteamGameId").is_some() && p.list.iter().any(|d| d.steam);
    let mut out = Raw::default();
    p.list.retain(|d| {
        // EVIOCGKEY fails once the controller is gone.
        let Some(keys) = read::<KEYS>(&d.file, 0x18) else { return false };
        if only_steam && !d.steam { return true }
        let axis = |n: u32| {
            let b = read::<24>(&d.file, 0x40 + n)?;
            let at = |i: usize| b.get(i..i + 4).and_then(|b| b.try_into().ok()).map(i32::from_ne_bytes);
            Some((at(0)?, at(4)?, at(8)?)).filter(|(_, lo, hi)| hi > lo)
        };
        out = merge(out, state(&keys, axis, d.by_place));
        true
    });
    out
}

/// Kernel key codes and XInput bits. `axis` gives value, minimum and maximum.
fn state(keys: &[u8], axis: impl Fn(u32) -> Option<(i32, i32, i32)>, by_place: bool) -> Raw {
    let (x, y) = if by_place { (0x134, 0x133) } else { (0x133, 0x134) };
    let mut buttons = [(0x130, 0x1000), (0x131, 0x2000), (x, 0x4000), (y, 0x8000), (0x136, 0x0100), (0x137, 0x0200), (0x13A, 0x0020), (0x13B, 0x0010),
        (0x13D, 0x0040), (0x13E, 0x0080), (0x220, 1), (0x221, 2), (0x222, 4), (0x223, 8)].iter().filter(|(key, _)| bit(keys, *key)).fold(0u16, |all, (_, b)| all | b);
    let part = |n: u32| axis(n).map(|(v, lo, hi)| (v as f32 - lo as f32) / (hi as f32 - lo as f32));
    // The D-pad is two axes on most controllers.
    for (n, less, more) in [(0x10, 4u16, 8u16), (0x11, 1, 2)] {
        match axis(n) { Some((v, ..)) if v < 0 => buttons |= less, Some((v, ..)) if v > 0 => buttons |= more, _ => {} }
    }
    let trigger = |n: u32, key: usize| (part(n).unwrap_or(0.).clamp(0., 1.) * 255.) as u8 | if bit(keys, key) { 255 } else { 0 };
    let stick = |n: u32, flip: bool| { let v = part(n).unwrap_or(0.5).clamp(0., 1.) * 2. - 1.; ((if flip { -v } else { v }) * 32767.) as i16 };
    pad(buttons, (trigger(2, 0x138), trigger(5, 0x139)), (stick(0, false), stick(1, true)), (stick(3, false), stick(4, true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_like_xinput() {
        let held = |codes: &[usize]| { let mut k = [0u8; KEYS]; for c in codes { k[c / 8] |= 1 << (c % 8) } k };
        let rest = |n: u32| match n { 0 | 1 | 3 | 4 => Some((0, -32768, 32767)), 2 | 5 => Some((0, 0, 1023)), 0x10 | 0x11 => Some((0, -1, 1)), _ => None };
        let r = state(&held(&[]), rest, false);
        assert_eq!(r, Raw { connected: true, ..Default::default() });
        assert_eq!(state(&held(&[0x130, 0x133, 0x13A]), rest, false).buttons, 0x1000 | 0x4000 | 0x0020);
        assert_eq!(state(&held(&[0x133]), rest, true).buttons, 0x8000, "triangle is on top");
        let r = state(&held(&[]), |n| match n { 0 => Some((255, 0, 255)), 1 => Some((0, 0, 255)), 5 => Some((255, 0, 255)), 0x11 => Some((-1, -1, 1)), _ => None }, false);
        assert!(r.lx > 0.6 && r.ly > 0.6 && r.rt == 1. && r.lt == 0. && r.buttons == 1, "{r:?}");
        assert_eq!(state(&held(&[0x138]), |_| None, true).lt, 1., "a trigger without travel");
        poll();
    }
}
