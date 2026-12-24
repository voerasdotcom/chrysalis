//! Optimize Handheld: choose what stays, review, confirm. Nothing changes before the confirmation.
use super::{kit::*, pods::{BODY_R, heading, note}, *};
use crate::gfx::{draw::*, icons::Icon};
use crate::sys::optimize::{Choice, Found, Item};

#[derive(Default)]
pub struct Optimize { list: List, asked: bool, found: Option<Found>, show_buttons: bool }

const FIXED: usize = 4;

/// "Removes: a, b, c", broken into lines that fit the dialog.
fn wrapped(intro: &str, items: &[&Item]) -> Vec<String> {
    let mut lines = vec![intro.to_owned()];
    for (i, item) in items.iter().enumerate() {
        let word = format!(" {}{}", item.label, if i + 1 < items.len() { "," } else { "" });
        let last = lines.last_mut().expect("starts with one line");
        if text_w(&format!("{last}{word}"), SMALL) > 900. { lines.push(word.trim_start().into()) } else { last.push_str(&word) }
    }
    lines
}

impl Optimize {
    fn going<'a>(items: &'a [Item]) -> Vec<&'a Item> { items.iter().filter(|i| !i.keep).collect() }

    fn rows(&self, ctx: &Ctx) -> Vec<Row> {
        let none = Found::default();
        let f = self.found.as_ref().unwrap_or(&none);
        let (apps, pins) = (Self::going(&f.apps).len(), Self::going(&f.pins).len());
        let mut v = vec![
            Row::new("Review and optimize", Value::Chevron).icon(Icon::Bolt).enabled(self.found.is_some() && (apps + pins > 0 || !self.show_buttons))
                .detail(format!("Apps to remove: {apps}  ·  Taskbar buttons to unpin: {pins}")),
            Row::new("Hide the Search and Task View buttons", Value::Toggle(!self.show_buttons)).icon(Icon::Search),
            Row::new("Uninstall other programs", Value::Chevron).icon(Icon::Settings).detail("Opens the list of installed programs in Windows"),
            Row::new("Restore the taskbar", Value::Chevron).icon(Icon::Refresh).enabled(ctx.riced).detail("Also undoes the desktop changes made in Settings"),
        ];
        let stay = |i: &Item, go: &str| Value::Choice(if i.keep { "Keep".into() } else { go.into() });
        v.extend(f.pins.iter().map(|i| Row::new(i.label.as_str(), stay(i, "Unpin")).icon(Icon::Desktop).detail("On the taskbar. The app itself stays installed")));
        v.extend(f.apps.iter().map(|i| Row::new(i.label.as_str(), stay(i, "Remove")).icon(if i.keep { Icon::Check } else { Icon::Trash }).detail("Installed app")));
        v.extend(f.removed.iter().map(|r| Row::new(r.label.as_str(), Value::Text("Get it back".into())).icon(Icon::Download).detail("Removed. Opens its Microsoft Store page")));
        v
    }

    fn review(&self) -> Option<Confirm> {
        let f = self.found.as_ref()?;
        let (apps, pins) = (Self::going(&f.apps), Self::going(&f.pins));
        let ids = |v: &[&Item]| v.iter().map(|i| i.id.clone()).collect();
        let choice = Choice { unpin: ids(&pins), remove: ids(&apps), hide_buttons: !self.show_buttons };
        let mut lines = vec![];
        if !apps.is_empty() {
            lines.extend(wrapped("Removes these apps:", &apps));
            lines.push("This deletes their data on this PC and can't be undone here.".into());
            lines.push("To get one back, install it again from the Microsoft Store.".into());
        }
        if !pins.is_empty() { lines.extend(wrapped("Unpins from the taskbar:", &pins)) }
        if choice.hide_buttons { lines.push("Hides the Search and Task View buttons and centres the icons.".into()) }
        if !pins.is_empty() || choice.hide_buttons { lines.push("Restore the taskbar brings your current taskbar back.".into()) }
        Some(Confirm::new("Optimize this handheld?", lines, "Optimize", AppCmd::Optimize(choice)))
    }
}

impl Screen for Optimize {
    fn update(&mut self, ctx: &mut Ctx) {
        if !self.asked { self.asked = true; ctx.optimize = None; ctx.send(AppCmd::OptimizeScan) }
        if let Some(mut new) = ctx.optimize.take() {
            if let Some(old) = &self.found {
                for (new, old) in [(&mut new.apps, &old.apps), (&mut new.pins, &old.pins)] {
                    for i in new { if let Some(o) = old.iter().find(|o| o.id == i.id) { i.keep = o.keep } }
                }
            }
            self.found = Some(new);
        }
    }
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        if a == Action::B { ctx.sfx(Sfx::Back); return Nav::Pop }
        let (i, pressed) = match self.list.handle(&a, &self.rows(ctx), ctx) {
            ListEvent::None => return Nav::Stay,
            ListEvent::Activate(i) => (i, true),
            ListEvent::Adjust(i, _) => (i, false),
        };
        match i {
            0 if pressed => if let Some(c) = self.review() { return Nav::Push(Box::new(c)) },
            1 => self.show_buttons = !self.show_buttons,
            2 if pressed => ctx.send(AppCmd::OpenUri("ms-settings:appsfeatures".into())),
            3 if pressed => return Nav::Push(Box::new(Confirm::new("Restore the taskbar?",
                vec!["Undoes every desktop change Chrysalis made to Windows.".into(), "Removed apps do not come back.".into()], "Restore", AppCmd::RiceRestore))),
            _ => if let (Some(f), Some(mut i)) = (&mut self.found, i.checked_sub(FIXED)) {
                if let Some(p) = f.pins.get_mut(i) { p.keep = !p.keep; return Nav::Stay }
                i -= f.pins.len();
                if let Some(a) = f.apps.get_mut(i) { a.keep = !a.keep; return Nav::Stay }
                if let Some(r) = f.removed.get(i - f.apps.len()).filter(|_| pressed) { ctx.send(AppCmd::OpenUri(format!("ms-windows-store://pdp/?PFN={}", r.family))) }
            },
        }
        Nav::Stay
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        panel(dl, ctx, BODY_R, RADIUS);
        heading(dl, ctx, BODY_R, "Optimize Handheld");
        let list = Rect::new(80., 220., 1760., 660.);
        let text = match &self.found {
            None => Some("Looking at your apps and taskbar…"),
            Some(f) if f.apps.is_empty() && f.pins.is_empty() && f.removed.is_empty() => Some("Nothing to clean up"),
            _ => None,
        };
        if let Some(t) = text { note(dl, ctx, Rect::new(list.x, list.y + FIXED as f32 * 92., list.w, list.h - FIXED as f32 * 92.), t) }
        self.list.draw(dl, ctx, list, &self.rows(ctx)) | self.found.is_none()
    }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![(Button::A, "Keep or remove".into()), (Button::B, "Back".into())] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_happens_without_a_confirmation() {
        let mut ctx = kit::sample::ctx();
        let item = |id: &str, keep| Item { id: id.into(), label: id.into(), keep };
        let mut s = Optimize::default();
        s.update(&mut ctx);
        assert!(matches!(s.handle(Action::A, &mut ctx), Nav::Stay), "still looking");
        ctx.optimize = Some(Found { pins: vec![item("firefox", true), item("edge", false)], apps: vec![item("news", false), item("spotify", true)], removed: vec![] });
        s.update(&mut ctx);
        s.list.sel = FIXED + 2;
        s.handle(Action::A, &mut ctx); // keep news
        s.list.sel = FIXED + 3;
        s.handle(Action::A, &mut ctx); // remove spotify
        s.list.sel = 0;
        let Nav::Push(mut dialog) = s.handle(Action::A, &mut ctx) else { panic!() };
        dialog.handle(Action::A, &mut ctx); // Cancel is selected first
        assert!(!ctx.cmds.iter().any(|c| matches!(c, AppCmd::Optimize(_))));
        let Nav::Push(mut dialog) = s.handle(Action::A, &mut ctx) else { panic!() };
        dialog.handle(Action::Move(Dir::Right, false), &mut ctx);
        dialog.handle(Action::A, &mut ctx);
        let Some(AppCmd::Optimize(c)) = ctx.cmds.iter().find(|c| matches!(c, AppCmd::Optimize(_))) else { panic!() };
        assert_eq!(*c, Choice { unpin: vec!["edge".into()], remove: vec!["spotify".into()], hide_buttons: true });
    }
}
