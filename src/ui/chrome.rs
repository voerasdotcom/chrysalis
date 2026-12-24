//! Status bar, controller hints, toasts, and the status panel (Quick Settings).
use super::*;
/// Top bar pills. `alpha` fades them out in fullscreen views.
pub fn status_bar(_dl: &mut DrawList, _ctx: &Ctx, _alpha: f32) {}
pub fn hints(_dl: &mut DrawList, _ctx: &Ctx, _h: &[(Button, String)], _alpha: f32) {}
pub fn toasts(_dl: &mut DrawList, _ctx: &Ctx, _t: &[Toast]) {}
/// Overlay opened with RB from Home.
#[derive(Default)]
pub struct QuickSettings {}
impl Screen for QuickSettings {
    fn handle(&mut self, a: Action, _: &mut Ctx) -> Nav { if a == Action::B { Nav::Pop } else { Nav::Stay } }
    fn draw(&mut self, _: &mut DrawList, _: &Ctx) -> bool { false }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![] }
    fn overlay(&self) -> bool { true }
}
