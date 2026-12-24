//! ROM import: pick a file or folder, check the detected systems, then import.
use super::{kit::*, pods::{BODY_R, heading, note}, *};
use crate::gfx::{draw::*, icons::Icon};
use crate::library::import::{Item, Plan};

#[derive(Default)]
pub struct Import { list: List, asked: bool, waiting: bool, root: Option<PathBuf>, keep: bool, plan: Option<Plan> }

const FIXED: usize = 4;

fn is_rom_root(r: &WatchedRoot) -> bool { r.rule.mode == ScanMode::RomPlatform && r.rule.platform.is_none() }

pub(super) fn rom_row(i: &Item, ctx: &Ctx) -> Row {
    let system = i.system.as_ref().and_then(|s| ctx.platforms.iter().find(|p| &p.id == s));
    let runner = i.system.as_ref().and_then(|s| ctx.platforms.iter().find(|p| p.id == if s != "wii" && i.main.extension().is_some_and(|e| e.eq_ignore_ascii_case("rpx")) { "wiiu" } else { s.as_str() }));
    let file = i.main.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let detail = match (&i.problem, system) {
        (Some(p), _) => p.clone(),
        (_, None) => format!("{file}  ·  Skipped until you choose a system"),
        _ if !runner.is_some_and(|p| p.players.iter().any(|x| ctx.cfg.emulators.contains_key(&x.emulator))) => format!("{file}  ·  No emulator set up yet"),
        _ if i.unpack => format!("{file}  ·  Unpacked, and the archive stays where it is"),
        _ => file,
    };
    let name = match (&i.system, system) { (Some(_), Some(p)) => p.name.clone(), (Some(id), None) => id.clone(), _ => "Choose system".into() };
    Row::new(i.title.as_str(), Value::Choice(name)).detail(detail).icon(Icon::Cartridge).enabled(i.problem.is_none())
}

pub(super) fn next_system(item: &mut Item, step: i32) {
    // "Not chosen" is one of the stops, so a game can be left out.
    let at = item.system.as_ref().and_then(|s| item.choices.iter().position(|c| c == s)).map_or(0, |p| p + 1);
    let n = item.choices.len() + 1;
    let next = (at + if step < 0 { n - 1 } else { 1 }) % n;
    item.system = next.checked_sub(1).and_then(|i| item.choices.get(i).cloned());
}

impl Import {
    fn ready(&self) -> impl Iterator<Item = &Item> { self.plan.iter().flat_map(|p| &p.items).filter(|i| i.system.is_some() && i.problem.is_none()) }

    fn rows(&self, ctx: &Ctx) -> Vec<Row> {
        let n = self.ready().count();
        let known = self.plan.as_ref().map_or(0, |p| p.known);
        let place = self.root.as_ref().map_or("Choose a folder".into(), |r| r.to_string_lossy().into_owned());
        let mut v = vec![
            Row::new(format!("Import {n} {}", if n == 1 { "game" } else { "games" }), Value::Chevron).icon(Icon::Check).enabled(n > 0 && self.root.is_some())
                .detail(match (&self.root, self.keep) { (None, _) => "Choose a ROM folder first", (_, true) => "Copies them into a folder for each system", _ => "Moves them into a folder for each system" }),
            Row::new("ROM folder", Value::Choice(place)).icon(Icon::Folder),
            Row::new("Keep the originals", Value::Toggle(self.keep)).icon(Icon::Layers),
            Row::new("Choose another file or folder", Value::Chevron).icon(Icon::Search)
                .detail(if known > 0 { format!("{known} already in your library") } else { String::new() }),
        ];
        v.extend(self.plan.iter().flat_map(|p| &p.items).map(|i| rom_row(i, ctx)));
        v
    }
}

impl Screen for Import {
    fn update(&mut self, ctx: &mut Ctx) {
        if !self.asked {
            self.asked = true;
            ctx.import_plan = None;
            self.root = ctx.roots.iter().find(|r| is_rom_root(r)).map(|r| r.path.clone());
            ctx.send(AppCmd::PickFile("import"));
        }
        match ctx.picked.take_if(|p| matches!(p.0, "import" | "import_root")) {
            Some(("import", p)) => { self.waiting = true; self.plan = None; ctx.send(AppCmd::PlanImport(p)) }
            Some((_, p)) => self.root = Some(p),
            None => {}
        }
        if let Some(p) = ctx.import_plan.take() { self.plan = Some(p); self.waiting = false }
    }
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        if a == Action::B { ctx.sfx(Sfx::Back); return Nav::Pop }
        let (i, step) = match self.list.handle(&a, &self.rows(ctx), ctx) {
            ListEvent::None => return Nav::Stay,
            ListEvent::Activate(i) => (i, 0),
            ListEvent::Adjust(i, s) => (i, s),
        };
        match i {
            0 if step == 0 => if let Some(root) = self.root.clone() {
                let items: Vec<Item> = self.ready().cloned().collect();
                if items.is_empty() { return Nav::Stay }
                ctx.send(AppCmd::Import { items, root, keep: self.keep });
                return Nav::Home;
            },
            1 if step == 0 => ctx.send(AppCmd::PickFolder("import_root")),
            2 => self.keep = !self.keep,
            3 if step == 0 => ctx.send(AppCmd::PickFile("import")),
            _ => if let Some(item) = i.checked_sub(FIXED).and_then(|i| self.plan.as_mut()?.items.get_mut(i)).filter(|i| i.problem.is_none()) {
                next_system(item, step);
            },
        }
        Nav::Stay
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        panel(dl, ctx, BODY_R, RADIUS);
        heading(dl, ctx, BODY_R, "Import ROMs");
        let list = Rect::new(80., 220., 1760., 660.);
        let text = match &self.plan {
            _ if self.waiting => Some("Checking which system each file is for…"),
            Some(p) if p.items.is_empty() && p.known > 0 => Some("Everything here is already in your library"),
            Some(p) if p.items.is_empty() => Some("No ROMs found here"),
            _ => None,
        };
        let rows = self.rows(ctx);
        if let Some(t) = text { note(dl, ctx, Rect::new(list.x, list.y + FIXED as f32 * 92., list.w, list.h - FIXED as f32 * 92.), t) }
        self.list.draw(dl, ctx, list, &rows) | self.waiting
    }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![(Button::Dpad, "Change system".into()), (Button::A, "Select".into()), (Button::B, "Back".into())] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, system: Option<&str>, problem: Option<&str>) -> Item {
        Item { main: format!("/in/{title}.bin").into(), title: title.into(), system: system.map(Into::into), choices: vec!["genesis".into(), "psx".into()], unpack: false, problem: problem.map(Into::into) }
    }

    #[test]
    fn only_known_systems_are_sent_and_the_user_can_choose() {
        let mut ctx = kit::sample::ctx();
        ctx.roots = vec![WatchedRoot { id: 1, path: "/roms".into(), rule: settings::new_rule(ScanMode::RomPlatform) }];
        let mut s = Import::default();
        s.update(&mut ctx);
        assert!(matches!(ctx.cmds.last(), Some(AppCmd::PickFile("import"))));
        ctx.picked = Some(("import", "/in".into()));
        s.update(&mut ctx);
        assert!(matches!(ctx.cmds.last(), Some(AppCmd::PlanImport(_))) && s.waiting);
        s.handle(Action::A, &mut ctx);
        assert!(!ctx.cmds.iter().any(|c| matches!(c, AppCmd::Import { .. })), "nothing to import yet");
        ctx.import_plan = Some(Plan { items: vec![item("a", Some("psx"), None), item("b", None, None), item("c", None, Some("x is missing"))], known: 0 });
        s.update(&mut ctx);
        s.list.sel = FIXED + 1;
        s.handle(Action::Move(Dir::Right, false), &mut ctx);
        s.list.sel = FIXED;
        s.handle(Action::Move(Dir::Right, false), &mut ctx);
        s.list.sel = 0;
        assert!(matches!(s.handle(Action::A, &mut ctx), Nav::Home));
        let Some(AppCmd::Import { items, root, keep }) = ctx.cmds.iter().find(|c| matches!(c, AppCmd::Import { .. })) else { panic!() };
        assert_eq!(items.iter().map(|i| (i.title.as_str(), i.system.as_deref())).collect::<Vec<_>>(), [("b", Some("genesis"))]);
        assert_eq!((root.as_path(), *keep), (std::path::Path::new("/roms"), false));
    }
}
