//! XInput polling. Turning raw state into `ui::Action` with repeat and acceleration lives here too.
use crate::ui::{Action, Dir};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Raw {
    pub connected: bool,
    /// XINPUT_GAMEPAD button bits, merged across all connected pads.
    pub buttons: u16,
    pub lt: f32, pub rt: f32,
    /// -1..1 after dead zone; +y is up.
    pub lx: f32, pub ly: f32, pub rx: f32, pub ry: f32,
}

#[cfg(windows)]
pub fn poll() -> Raw {
    use std::{sync::Mutex, time::{Duration, Instant}};
    use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    /// When an empty slot may be probed again: probing an absent pad is slow.
    static RETRY: Mutex<[Option<Instant>; 4]> = Mutex::new([None; 4]);
    let Ok(mut retry) = RETRY.lock() else { return Raw::default() };
    let now = Instant::now();
    let mut out = Raw::default();
    for (slot, retry) in (0u32..).zip(retry.iter_mut()) {
        if retry.is_some_and(|t| now < t) { continue }
        let mut s = XINPUT_STATE::default();
        if unsafe { XInputGetState(slot, &mut s) } != 0 {
            *retry = Some(now + Duration::from_secs(2));
            continue;
        }
        *retry = None;
        let g = s.Gamepad;
        out = merge(out, pad(g.wButtons.0, (g.bLeftTrigger, g.bRightTrigger), (g.sThumbLX, g.sThumbLY), (g.sThumbRX, g.sThumbRY)));
    }
    out
}
#[cfg(not(windows))]
pub fn poll() -> Raw { Raw::default() }

#[cfg(any(windows, test))]
fn pad(buttons: u16, (lt, rt): (u8, u8), l: (i16, i16), r: (i16, i16)) -> Raw {
    // Dead zones recommended by the XInput documentation.
    let ((lx, ly), (rx, ry)) = (dead_zone(l, 7849.), dead_zone(r, 8689.));
    Raw { connected: true, buttons, lt: f32::from(lt) / 255., rt: f32::from(rt) / 255., lx, ly, rx, ry }
}

/// Radial: direction is kept, and the length grows from 0 at the edge of the dead zone to 1.
#[cfg(any(windows, test))]
fn dead_zone((x, y): (i16, i16), dead: f32) -> (f32, f32) {
    let (x, y) = (f32::from(x), f32::from(y));
    let len = x.hypot(y);
    if len <= dead { return (0., 0.) }
    let k = ((len - dead) / (32767. - dead)).min(1.) / len;
    (x * k, y * k)
}

#[cfg(any(windows, test))]
fn merge(a: Raw, b: Raw) -> Raw {
    let far = |p: (f32, f32), q: (f32, f32)| if q.0.hypot(q.1) > p.0.hypot(p.1) { q } else { p };
    let ((lx, ly), (rx, ry)) = (far((a.lx, a.ly), (b.lx, b.ly)), far((a.rx, a.ry), (b.rx, b.ry)));
    Raw { connected: a.connected || b.connected, buttons: a.buttons | b.buttons, lt: a.lt.max(b.lt), rt: a.rt.max(b.rt), lx, ly, rx, ry }
}

/// Stick clicks have no action, and Guide (0x0400) belongs to Game Bar and Armoury Crate.
const BUTTONS: [(u16, Action); 8] = [
    (0x1000, Action::A), (0x2000, Action::B), (0x4000, Action::X), (0x8000, Action::Y),
    (0x0100, Action::Lb), (0x0200, Action::Rb), (0x0010, Action::Start), (0x0020, Action::View),
];
const DPAD: [(u16, Dir); 4] = [(1, Dir::Up), (2, Dir::Down), (4, Dir::Left), (8, Dir::Right)];

const DELAY: f64 = 0.3;
/// Repeats per second at first, and after `RAMP` seconds of repeating.
const RATE: (f64, f64) = (9., 28.);
const RAMP: f64 = 1.5;

/// A new or reset Repeater ignores whatever is already held until it is released.
#[derive(Default)]
pub struct Repeater {
    primed: bool,
    held: u16,
    lt: bool,
    rt: bool,
    dir: Option<Dir>,
    dir_blocked: bool,
    since: f64,
    next: f64,
}

impl Repeater {
    /// Call when the window regains focus.
    pub fn reset(&mut self) { *self = Self::default() }

    /// Call once per frame. `now` is seconds from any fixed origin.
    pub fn step(&mut self, raw: Raw, now: f64) -> Vec<Action> {
        let mut out = vec![];
        let primed = std::mem::replace(&mut self.primed, true);

        let pressed = raw.buttons & !self.held;
        self.held = raw.buttons;
        out.extend(BUTTONS.iter().filter(|(bit, _)| pressed & bit != 0).map(|(_, a)| a.clone()));
        for (held, v, a) in [(&mut self.lt, raw.lt, Action::Lt), (&mut self.rt, raw.rt, Action::Rt)] {
            let on = v >= if *held { 0.3 } else { 0.5 };
            if on && !*held { out.push(a) }
            *held = on;
        }

        let dir = direction(self.dir, raw);
        if !primed {
            out.clear();
            self.dir_blocked = dir.is_some();
        }
        let changed = dir != self.dir;
        self.dir = dir;
        match dir {
            None => self.dir_blocked = false,
            Some(_) if self.dir_blocked => {}
            Some(d) if changed => {
                (self.since, self.next) = (now, now + DELAY);
                out.push(Action::Move(d, false));
            }
            Some(d) if now >= self.next => {
                let ramp = ((now - self.since - DELAY) / RAMP).clamp(0., 1.);
                let every = 1. / (RATE.0 + (RATE.1 - RATE.0) * ramp);
                // After a slow frame carry on from now instead of catching up in a burst.
                self.next = if self.next + every > now { self.next + every } else { now + every };
                out.push(Action::Move(d, true));
            }
            Some(_) => {}
        }
        out
    }
}

/// One direction at a time. The current one is kept until released, so diagonals do not flutter. The D-pad wins over the stick.
fn direction(cur: Option<Dir>, raw: Raw) -> Option<Dir> {
    let down = |d| DPAD.iter().any(|&(bit, x)| x == d && raw.buttons & bit != 0);
    if let Some(d) = cur.filter(|&d| down(d)).or_else(|| DPAD.iter().map(|p| p.1).find(|&d| down(d))) { return Some(d) }
    let (x, y) = (raw.lx, raw.ly);
    let along = |d| match d { Dir::Up => y, Dir::Down => -y, Dir::Left => -x, Dir::Right => x };
    let best = if x.abs() > y.abs() { if x > 0. { Dir::Right } else { Dir::Left } } else if y > 0. { Dir::Up } else { Dir::Down };
    match cur {
        Some(d) if along(d) >= 0.3 && along(best) < along(d) * 1.6 => Some(d),
        _ => (along(best) >= 0.5).then_some(best),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const RIGHT: Action = Action::Move(Dir::Right, false);

    fn ready() -> Repeater {
        let mut r = Repeater::default();
        assert!(r.step(Raw::default(), 0.).is_empty());
        r
    }
    fn btn(buttons: u16) -> Raw { Raw { connected: true, buttons, ..Raw::default() } }
    fn stick(lx: f32, ly: f32) -> Raw { Raw { connected: true, lx, ly, ..Raw::default() } }

    #[test]
    fn buttons_fire_once_and_guide_never() {
        let mut r = ready();
        assert_eq!(r.step(btn(0x1000 | 0x0400), 0.1), [Action::A]);
        assert!(r.step(btn(0x1000), 5.).is_empty());
        assert_eq!(r.step(btn(0x1000 | 0x0020), 5.1), [Action::View]);
        assert!(r.step(btn(0), 5.2).is_empty());
        assert_eq!(r.step(btn(0x1000), 5.3), [Action::A]);
    }

    #[test]
    fn triggers_have_hysteresis() {
        let mut r = ready();
        let mut fired = 0;
        for (i, lt) in [0.4, 0.55, 0.45, 0.52, 0.35, 0.6, 0.1, 0.6].into_iter().enumerate() {
            fired += r.step(Raw { lt, ..btn(0) }, i as f64).len();
        }
        assert_eq!(fired, 2);
    }

    #[test]
    fn repeat_waits_then_accelerates() {
        let mut r = ready();
        assert_eq!(r.step(btn(8), 1.), [RIGHT]);
        let mut at = vec![];
        for i in 1..=360 {
            let t = i as f64 / 120.;
            for a in r.step(btn(8), 1. + t) {
                assert_eq!(a, Action::Move(Dir::Right, true));
                at.push(t);
            }
        }
        assert!((0.29..0.32).contains(&at[0]), "{}", at[0]);
        let rate = |a: f64, b: f64| at.iter().filter(|t| (a..b).contains(*t)).count() as f64 / (b - a);
        assert!((8.0..13.).contains(&rate(0.3, 0.7)), "{}", rate(0.3, 0.7));
        assert!((26.0..29.5).contains(&rate(2., 3.)), "{}", rate(2., 3.));
        assert_eq!(r.step(btn(8), 60.).len(), 1, "no burst after a hitch");
    }

    #[test]
    fn diagonals_do_not_flutter() {
        let mut r = ready();
        let mut moves = vec![];
        for i in 0..30 {
            let wobble = if i % 2 == 0 { 0.04 } else { -0.04 };
            moves.extend(r.step(stick(0.7 + wobble, 0.7 - wobble), 0.01 * f64::from(i)));
        }
        assert_eq!(moves, [RIGHT]);
        assert_eq!(r.step(stick(0.35, 0.9), 0.31), [Action::Move(Dir::Up, false)]);
        // D-pad diagonal: the first direction stays until it is released.
        let mut r = ready();
        assert_eq!(r.step(btn(8), 0.1), [RIGHT]);
        assert!(r.step(btn(8 | 1), 0.2).is_empty());
        assert_eq!(r.step(btn(1), 0.25), [Action::Move(Dir::Up, false)]);
    }

    #[test]
    fn stick_has_separate_on_and_off_points() {
        let mut r = ready();
        assert!(r.step(stick(0.45, 0.), 0.1).is_empty());
        assert_eq!(r.step(stick(0.55, 0.), 0.2), [RIGHT]);
        assert!(r.step(stick(0.35, 0.), 0.25).is_empty());
        assert!(r.step(stick(0.52, 0.), 0.3).is_empty(), "never released");
        assert!(r.step(stick(0.2, 0.), 0.35).is_empty());
        assert_eq!(r.step(stick(0.55, 0.), 0.4), [RIGHT]);
    }

    #[test]
    fn reset_swallows_held_input_until_release() {
        let mut r = ready();
        r.reset();
        let held = Raw { rt: 1., ..btn(0x2000 | 8) };
        for i in 0..50 { assert!(r.step(held, f64::from(i) * 0.1).is_empty()) }
        // Another button works while the first is still held.
        assert_eq!(r.step(Raw { buttons: held.buttons | 0x1000, ..held }, 6.), [Action::A]);
        assert!(r.step(btn(0), 6.1).is_empty());
        assert_eq!(r.step(held, 6.2), [Action::B, Action::Rt, RIGHT]);
    }

    #[test]
    fn dead_zone_is_radial_and_pads_merge() {
        assert_eq!(dead_zone((5000, 5000), 7849.), (0., 0.));
        let (x, y) = dead_zone((i16::MIN, i16::MIN), 7849.);
        assert!((x.hypot(y) - 1.).abs() < 1e-3 && x == y && x < 0.);
        let (x, _) = dead_zone((8000, 0), 7849.);
        assert!(x > 0. && x < 0.02);
        let m = merge(pad(1, (255, 0), (0, 0), (0, 20000)), pad(0x1000, (0, 10), (-32768, 0), (0, 0)));
        assert_eq!((m.connected, m.buttons, m.lt, m.lx, m.ly), (true, 0x1001, 1., -1., 0.));
        assert!(m.ry > 0.);
    }
}
