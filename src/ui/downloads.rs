//! Sort Downloads: shows what was found and where it goes. Nothing moves before the user starts it.
use super::{import::{next_system, rom_row}, kit::*, pods::{BODY_R, heading, note}, *};
use crate::gfx::{draw::*, icons::Icon};
use crate::library::downloads::{Kind, Picks, Plan, dir_for};

#[derive(Default)]
pub struct Downloads { list: List, asked: bool, plan: Option<Plan>, own_folders: bool, picks: Picks, clean: bool }

#[derive(Clone, Copy, PartialEq)]
enum Key { Start, Own, Pick(&'static str), Clean, Program(usize), Rom(usize) }

impl Downloads {
    fn look(&mut self, ctx: &mut Ctx) {
        self.plan = None;
        ctx.downloads = None;
        ctx.send(AppCmd::PlanDownloads(if self.own_folders { self.picks.clone() } else { Picks::default() }));
    }

    fn rows(&self, ctx: &Ctx) -> Vec<(Row, Key)> {
        let none = Plan::default();
        let p = self.plan.as_ref().unwrap_or(&none);
        let n = p.programs.iter().filter(|p| p.take).count() + p.roms.iter().filter(|r| r.system.is_some() && r.problem.is_none()).count();
        let left = p.leftovers.len();
        let stay = if p.unknown > 0 { format!("{} files of an unknown system stay where they are. Import ROMs can take them", p.unknown) } else { "Everything else stays where it is".into() };
        let mut v = vec![
            (Row::new(format!("Sort {n} {}", if n == 1 { "item" } else { "items" }), Value::Chevron).icon(Icon::Check).enabled(n > 0 || self.clean && left > 0).detail(stay), Key::Start),
            (Row::new("Choose the folders myself", Value::Toggle(self.own_folders)).icon(Icon::Folder).detail("Optional. Chrysalis picks folders it already knows when this is off"), Key::Own),
        ];
        if self.own_folders {
            for (id, title, path) in [("dl_from", "Look in", &p.places.from), ("dl_roms", "ROMs go to", &p.places.roms), ("dl_emulators", "Emulators go to", &p.places.emulators), ("dl_ports", "PC ports go to", &p.places.ports)] {
                v.push((Row::new(title, Value::Choice(path.display().to_string())), Key::Pick(id)));
            }
        }
        v.push((Row::new("Remove leftover ROM archives", Value::Toggle(self.clean)).icon(Icon::Trash)
            .detail(format!("{left} zip, rar or 7z files look extracted already. Each is compared first, then goes to the {}", crate::sys::TRASH)), Key::Clean));
        v.extend(p.programs.iter().enumerate().map(|(i, x)| {
            let kind = if x.kind == Kind::Port { "PC port" } else { "Emulator" };
            let detail = x.note.clone().unwrap_or_else(|| format!("{kind}  ·  Goes to {}", dir_for(&p.places, x).display()));
            (Row::new(x.name.as_str(), Value::Toggle(x.take)).icon(if x.kind == Kind::Port { Icon::Chip } else { Icon::Gamepad }).detail(detail), Key::Program(i))
        }));
        v.extend(p.roms.iter().enumerate().map(|(i, r)| (rom_row(r, ctx), Key::Rom(i))));
        v
    }
}

impl Screen for Downloads {
    fn update(&mut self, ctx: &mut Ctx) {
        if !self.asked { self.asked = true; self.look(ctx) }
        if let Some((id, path)) = ctx.picked.take_if(|p| p.0.starts_with("dl_")) {
            let slot = match id { "dl_from" => &mut self.picks.from, "dl_roms" => &mut self.picks.roms, "dl_emulators" => &mut self.picks.emulators, _ => &mut self.picks.ports };
            *slot = Some(path);
            self.look(ctx);
        }
        if let Some(p) = ctx.downloads.take() { self.plan = Some(p) }
    }
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        if a == Action::B { ctx.sfx(Sfx::Back); return Nav::Pop }
        let (rows, keys): (Vec<_>, Vec<_>) = self.rows(ctx).into_iter().unzip();
        let (i, step) = match self.list.handle(&a, &rows, ctx) {
            ListEvent::None => return Nav::Stay,
            ListEvent::Activate(i) => (i, 0),
            ListEvent::Adjust(i, s) => (i, s),
        };
        match (keys.get(i).copied(), &mut self.plan) {
            (Some(Key::Start), Some(_)) if step == 0 => {
                let Some(mut plan) = self.plan.take() else { return Nav::Stay };
                plan.programs.retain(|p| p.take);
                plan.roms.retain(|r| r.system.is_some() && r.problem.is_none());
                ctx.send(AppCmd::SortDownloads { plan, clean: self.clean });
                return Nav::Home;
            }
            (Some(Key::Own), _) => { self.own_folders = !self.own_folders; if self.picks != Picks::default() { self.look(ctx) } }
            (Some(Key::Pick(id)), _) if step == 0 => ctx.send(AppCmd::PickFolder(id)),
            (Some(Key::Clean), _) => self.clean = !self.clean,
            (Some(Key::Program(i)), Some(p)) => if let Some(x) = p.programs.get_mut(i) { x.take = !x.take },
            (Some(Key::Rom(i)), Some(p)) => if let Some(r) = p.roms.get_mut(i) { next_system(r, step) },
            _ => {}
        }
        Nav::Stay
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        panel(dl, ctx, BODY_R, RADIUS);
        heading(dl, ctx, BODY_R, "Sort Downloads");
        let list = Rect::new(80., 220., 1760., 660.);
        let rows: Vec<Row> = self.rows(ctx).into_iter().map(|r| r.0).collect();
        let text = match &self.plan {
            None => Some("Looking for emulators, ports and ROMs…"),
            Some(p) if p.programs.is_empty() && p.roms.is_empty() => Some("No emulators, ports or ROMs found here"),
            _ => None,
        };
        let top = rows.len() as f32 * 92.;
        if let Some(t) = text.filter(|_| top < list.h) { note(dl, ctx, Rect::new(list.x, list.y + top, list.w, list.h - top), t) }
        self.list.draw(dl, ctx, list, &rows) | self.plan.is_none()
    }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![(Button::Dpad, "Change".into()), (Button::A, "Select".into()), (Button::B, "Back".into())] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::downloads::Program;

    #[test]
    fn only_chosen_things_are_sent() {
        let mut ctx = kit::sample::ctx();
        let mut s = Downloads::default();
        s.update(&mut ctx);
        assert!(matches!(ctx.cmds.last(), Some(AppCmd::PlanDownloads(p)) if *p == Picks::default()));
        s.handle(Action::A, &mut ctx);
        let program = |n: &str| Program { from: n.into(), name: n.into(), kind: Kind::Port, take: true, note: None };
        ctx.downloads = Some(Plan { programs: vec![program("a"), program("b")], leftovers: vec!["x.zip".into()], ..Default::default() });
        s.update(&mut ctx);
        s.list.sel = 1;
        s.handle(Action::A, &mut ctx); // own folders
        s.list.sel = 3;
        s.handle(Action::A, &mut ctx);
        assert!(matches!(ctx.cmds.last(), Some(AppCmd::PickFolder("dl_roms"))));
        s.list.sel = 7;
        s.handle(Action::A, &mut ctx); // not a
        s.list.sel = 0;
        assert!(matches!(s.handle(Action::A, &mut ctx), Nav::Home));
        let sent: Vec<_> = ctx.cmds.iter().filter_map(|c| match c { AppCmd::SortDownloads { plan, clean } => Some((plan, *clean)), _ => None }).collect();
        let [(plan, clean)] = sent.as_slice() else { panic!("sent once") };
        assert_eq!((plan.programs.len(), plan.programs[0].name.as_str(), *clean), (1, "b", false), "archives stay unless asked");
        ctx.picked = Some(("dl_roms", "/r".into()));
        s.update(&mut ctx);
        assert!(matches!(ctx.cmds.last(), Some(AppCmd::PlanDownloads(p)) if p.roms == Some("/r".into())));
    }
}
