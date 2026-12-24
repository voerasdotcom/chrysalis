use super::*;
pub enum KeyEvent { None, Done(String), Cancel }
pub struct Keyboard { pub text: String }
impl Keyboard {
    pub fn new(_title: impl Into<String>, initial: &str, _masked: bool) -> Self { Self { text: initial.into() } }
    pub fn handle(&mut self, a: &Action, _: &mut Ctx) -> KeyEvent { match a { Action::B => KeyEvent::Cancel, Action::Start => KeyEvent::Done(self.text.clone()), Action::Char(c) => { self.text.push(*c); KeyEvent::None } _ => KeyEvent::None } }
    pub fn draw(&mut self, _: &mut DrawList, _: &Ctx) {}
}
