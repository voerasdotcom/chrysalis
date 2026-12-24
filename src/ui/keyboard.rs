//! On-screen keyboard usable with a controller; also takes typed `Action::Char`.
use super::{kit::*, *};
use crate::gfx::draw::*;

const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl-", "zxcvbnm._/"];
const SYMBOLS: [&str; 4] = ["!@#$%^&*()", "`~-_=+[]{}", "\\|;:'\",.<>", "?/€£¥§°±·¬"];
const WIDE: [&str; 5] = ["Shift", "Symbols", "Space", "Delete", "Done"];
const MAX: usize = 512;

pub enum KeyEvent { None, Done(String), Cancel }

pub struct Keyboard {
    /// Moves the panel down so content fits above it.
    pub dy: f32, /// The live text, for filtering while typing.
    pub text: String, title: String, masked: bool, row: usize, col: usize, shift: bool, symbols: bool }

fn key_rect(row: usize, col: usize, dy: f32) -> Rect {
    let w = if row < 4 { 110. } else { 232. };
    Rect::new(350. + col as f32 * (w + 12.), 420. + dy + row as f32 * 100., w, 88.)
}

impl Keyboard {
    pub fn new(title: impl Into<String>, initial: impl Into<String>, masked: bool) -> Self {
        Self { title: title.into(), text: initial.into(), masked, dy: 0., row: 1, col: 0, shift: false, symbols: false }
    }

    fn label(&self, row: usize, col: usize) -> String {
        if row == 4 { return WIDE.get(col).copied().unwrap_or("").into() }
        let c = if self.symbols { SYMBOLS } else { LETTERS }.get(row).and_then(|r| r.chars().nth(col)).unwrap_or(' ');
        if self.shift { c.to_uppercase().collect() } else { c.into() }
    }

    fn insert(&mut self, c: char) { if !c.is_control() && self.text.chars().count() < MAX { self.text.push(c) } }

    fn press(&mut self) -> KeyEvent {
        match (self.row, self.col) {
            (4, 0) => self.shift = !self.shift,
            (4, 1) => self.symbols = !self.symbols,
            (4, 2) => self.insert(' '),
            (4, 3) => { self.text.pop(); }
            (4, _) => return KeyEvent::Done(self.text.clone()),
            (r, c) => if let Some(c) = self.label(r, c).chars().next() { self.insert(c) },
        }
        KeyEvent::None
    }

    pub fn handle(&mut self, a: &Action, ctx: &mut Ctx) -> KeyEvent {
        match *a {
            Action::Move(d, _) => {
                let n = if self.row == 4 { 5 } else { 10 };
                match d {
                    Dir::Left => self.col = (self.col + n - 1) % n,
                    Dir::Right => self.col = (self.col + 1) % n,
                    Dir::Up | Dir::Down => {
                        let row = (self.row + if d == Dir::Up { 4 } else { 1 }) % 5;
                        if row == 4 && self.row != 4 { self.col /= 2 } else if row != 4 && self.row == 4 { self.col *= 2 }
                        self.row = row;
                    }
                }
                ctx.sfx(Sfx::Navigate);
            }
            Action::A => { ctx.sfx(Sfx::Select); return self.press() }
            Action::B => { ctx.sfx(Sfx::Back); return KeyEvent::Cancel }
            Action::X => { self.text.pop(); }
            Action::Y => self.insert(' '),
            Action::Lt => self.shift = !self.shift,
            Action::Rt => self.symbols = !self.symbols,
            Action::Start => return KeyEvent::Done(self.text.clone()),
            Action::Char('\u{8}') => { self.text.pop(); }
            Action::Char('\r' | '\n') => return KeyEvent::Done(self.text.clone()),
            Action::Char(c) => self.insert(c),
            Action::Click(x, y) => for row in 0..5 {
                for col in 0..if row == 4 { 5 } else { 10 } {
                    let r = key_rect(row, col, self.dy);
                    if x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h { (self.row, self.col) = (row, col); return self.press() }
                }
            },
            _ => {}
        }
        KeyEvent::None
    }

    pub fn hints(&self) -> Vec<(Button, String)> {
        [(Button::A, "Type"), (Button::X, "Delete"), (Button::Y, "Space"), (Button::Lt, "Shift"), (Button::Rt, "Symbols"), (Button::Start, "Done"), (Button::B, "Cancel")]
            .map(|(b, l)| (b, l.to_owned())).to_vec()
    }

    pub fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) {
        let t = &ctx.theme;
        // A moved keyboard shares the screen with content its owner drew, so the owner dims.
        if self.dy == 0. { dl.rect(SCREEN, 0., Color::BLACK.alpha(0.55)) }
        panel(dl, ctx, Rect::new(310., 210. + self.dy, 1300., 730.), RADIUS);
        dl.text(Rect::new(350., 235. + self.dy, 1220., 56.), self.title.as_str(), 34., Weight::SemiBold, t.accent.1, Align::Left);
        let field = Rect::new(350., 305. + self.dy, 1220., 84.);
        dl.rect(field, 24., t.text.alpha(0.10));
        let n = self.text.chars().count();
        let tail: String = if self.masked { "•".repeat(n.min(48)) } else { self.text.chars().skip(n.saturating_sub(48)).collect() };
        dl.text(field.inset(24.), format!("{tail}|"), 34., Weight::Medium, t.text, Align::Left);
        for row in 0..5 {
            for col in 0..if row == 4 { 5 } else { 10 } {
                let r = key_rect(row, col, self.dy);
                let on = row == 4 && ((col == 0 && self.shift) || (col == 1 && self.symbols));
                dl.rect(r, 22., if on { t.accent } else { t.text.alpha(0.10).into() });
                if (row, col) == (self.row, self.col) { ring(dl, ctx, r, 22., 1.) }
                dl.text(r, self.label(row, col), if row == 4 { BODY } else { 34. }, Weight::SemiBold, if on { Color::WHITE } else { t.text }, Align::Center);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn types_with_pad_and_keyboard() {
        let mut ctx = kit::sample::ctx();
        let mut k = Keyboard::new("t", "", false);
        for a in [Action::A, Action::Lt, Action::Move(Dir::Right, false), Action::A, Action::Char('!'), Action::Char('z'), Action::Char('\u{8}')] {
            assert!(matches!(k.handle(&a, &mut ctx), KeyEvent::None));
        }
        assert!(matches!(k.handle(&Action::Start, &mut ctx), KeyEvent::Done(s) if s == "qW!"));
    }
}
