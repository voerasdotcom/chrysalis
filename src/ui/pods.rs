use super::*;
#[derive(Default)]
pub struct LogPod {}
impl Screen for LogPod {
    fn handle(&mut self, a: Action, _: &mut Ctx) -> Nav { if a == Action::B { Nav::Pop } else { Nav::Stay } }
    fn draw(&mut self, _: &mut DrawList, _: &Ctx) -> bool { false }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![] }
}
#[derive(Default)]
pub struct PicnicPod {}
impl Screen for PicnicPod {
    fn handle(&mut self, a: Action, _: &mut Ctx) -> Nav { if a == Action::B { Nav::Pop } else { Nav::Stay } }
    fn draw(&mut self, _: &mut DrawList, _: &Ctx) -> bool { false }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![] }
}
