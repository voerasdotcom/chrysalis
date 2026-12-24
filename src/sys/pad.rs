//! XInput polling. Turning raw state into `ui::Action` with repeat and acceleration lives here too.
use crate::ui::Action;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Raw {
    pub connected: bool,
    /// XINPUT_GAMEPAD button bits, merged across all connected pads.
    pub buttons: u16,
    pub lt: f32, pub rt: f32,
    /// -1..1 after dead zone; +y is up.
    pub lx: f32, pub ly: f32, pub rx: f32, pub ry: f32,
}

pub fn poll() -> Raw { Raw::default() }

#[derive(Default)]
pub struct Repeater;
impl Repeater {
    /// Call once per frame. `now` is seconds from any fixed origin.
    pub fn reset(&mut self) {}
    pub fn step(&mut self, _raw: Raw, _now: f64) -> Vec<Action> { vec![] }
}
