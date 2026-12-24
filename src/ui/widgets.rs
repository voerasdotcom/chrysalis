//! Widgets drawn inside grid tiles.
use super::*;
/// Draw into `r`; `w`x`h` is the size in grid cells. The caller draws the selection ring.
pub fn draw(_w: Widget, _cells: (i32, i32), _r: Rect, _dl: &mut DrawList, _ctx: &Ctx) -> bool { false }
/// What pressing A does.
pub fn activate(_w: Widget, _ctx: &mut Ctx) -> Nav { Nav::Stay }
/// Allowed sizes in cells, smallest first.
pub fn sizes(_w: Widget) -> &'static [(i32, i32)] { &[(1, 1)] }
