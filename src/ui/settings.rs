use super::*;
#[derive(Default)]
pub struct Settings {}
impl Screen for Settings {
    fn handle(&mut self, a: Action, _: &mut Ctx) -> Nav { if a == Action::B { Nav::Pop } else { Nav::Stay } }
    fn draw(&mut self, _: &mut DrawList, _: &Ctx) -> bool { false }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![] }
}
