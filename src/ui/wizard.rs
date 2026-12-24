//! First-run setup. It saves choices and asks for one scan; it never touches Windows settings.
use super::{chrome::cycle, keyboard::{KeyEvent, Keyboard}, kit::*, settings::*, *};
use crate::gfx::{draw::*, icons::Icon};

/// Where the app keeps its database, settings and artwork.
const DATA_DIR: &str = if cfg!(windows) { "%LOCALAPPDATA%\\Chrysalis" } else { "~/.local/share/chrysalis" };

const STEPS: [(&str, &str); 8] = [
    ("Welcome to Chrysalis", "A few choices to get your library ready. You can change all of them in Settings."),
    ("Data folder", "Your library, settings and artwork are kept here. It cannot be moved from inside the app yet."),
    ("Look", "Pick a theme mode and an accent colour."),
    ("Storefronts", "Choose which stores to scan for installed games."),
    ("Watched folders", "Add folders that hold other games, then choose how each one is scanned."),
    ("ROMs and emulators", "Add your ROM folder. Emulator paths can be set in Settings > Library & Data."),
    ("SteamGridDB key", "Used to fetch artwork. You can skip this and add it later."),
    ("Ready", "Finish to scan your library. Nothing else on this device is changed."),
];

#[derive(Clone)]
enum Key { Info, Next, Mode, Accent, Store(usize), Root(PathBuf), AddFolder, AddRoms, Secret, Finish }

#[derive(Default)]
pub struct Wizard { step: usize, list: List, kb: Option<Keyboard>, key_entered: bool }

impl Wizard {
    fn rows(&self, ctx: &Ctx) -> Vec<(Row, Key)> {
        let c = &ctx.cfg;
        let mut v: Vec<(Row, Key)> = vec![];
        let folder = |r: &WatchedRoot| (Row::new(r.path.display().to_string(), Value::Choice(mode_name(r.rule.mode).into())).icon(Icon::Folder), Key::Root(r.path.clone()));
        match self.step {
            1 => v.push((Row::new(DATA_DIR, Value::None).icon(Icon::Folder), Key::Info)),
            2 => {
                v.push((Row::new("Theme mode", Value::Choice(THEME_MODES.iter().find(|m| m.0 == c.theme_mode).map_or("", |m| m.1).into())), Key::Mode));
                v.push((Row::new("Accent", Value::Choice(accent_name(ctx).into())).icon(Icon::Palette), Key::Accent));
            }
            3 => for (i, (name, on)) in [("Steam", c.scan_steam), ("Xbox", c.scan_xbox), ("Epic Games", c.scan_epic), ("GOG", c.scan_gog)].into_iter().take(if ctx.windows { 4 } else { 1 }).enumerate() {
                v.push((Row::new(name, Value::Toggle(on)).icon(Icon::Gamepad), Key::Store(i)));
            },
            4 => {
                v.extend(ctx.roots.iter().filter(|r| r.rule.mode != ScanMode::RomPlatform).map(folder));
                v.push((Row::new("Add folder", Value::None).icon(Icon::Plus), Key::AddFolder));
            }
            5 => {
                v.extend(ctx.roots.iter().filter(|r| r.rule.mode == ScanMode::RomPlatform).map(folder));
                v.push((Row::new("Add ROM folder", Value::None).icon(Icon::Plus), Key::AddRoms));
                if c.emulators.is_empty() { v.push((Row::new("No emulators found yet", Value::None).icon(Icon::Cartridge), Key::Info)) }
                for (n, p) in &c.emulators { v.push((Row::new(n.as_str(), Value::None).detail(p.display().to_string()).icon(Icon::Cartridge), Key::Info)) }
            }
            6 => {
                let state = if self.key_entered || ctx.secrets.contains(&"steamgriddb") { "Set" } else { "Not set" };
                v.push((Row::new("Enter key", Value::Text(state.into())).icon(Icon::Lock), Key::Secret));
            }
            7 => {
                let stores = [c.scan_steam, c.scan_xbox, c.scan_epic, c.scan_gog].iter().take(if ctx.windows { 4 } else { 1 }).filter(|x| **x).count();
                v.push((Row::new("Stores to scan", Value::Text(stores.to_string())), Key::Info));
                v.push((Row::new("Watched folders", Value::Text(ctx.roots.len().to_string())), Key::Info));
            }
            _ => {}
        }
        v.push(if self.step + 1 == STEPS.len() { (Row::new("Finish and scan", Value::Chevron).icon(Icon::Check), Key::Finish) }
            else { (Row::new(if self.step == 6 && !self.key_entered { "Skip" } else { "Continue" }, Value::Chevron), Key::Next) });
        v
    }

    fn go(&mut self, step: usize) {
        self.step = step;
        self.list = List::default();
    }

    /// Consume a picker result this screen asked for.
    pub fn update(&mut self, ctx: &mut Ctx) {
        if let Some((tag, path)) = ctx.picked.take_if(|p| matches!(p.0, "wizard_folder" | "wizard_roms")) {
            let mode = if tag == "wizard_roms" { ScanMode::RomPlatform } else { ScanMode::OneGamePerSubfolder };
            if !ctx.roots.iter().any(|r| r.path == path) { set_root(ctx, path, new_rule(mode)) }
        }
    }
}

impl Screen for Wizard {
    fn update(&mut self, ctx: &mut Ctx) { Wizard::update(self, ctx) }
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        if let Some(kb) = &mut self.kb {
            match kb.handle(&a, ctx) {
                KeyEvent::None => return Nav::Stay,
                KeyEvent::Cancel => {}
                KeyEvent::Done(value) => if !value.trim().is_empty() {
                    ctx.send(AppCmd::SetSecret { name: "steamgriddb", value: value.trim().into() });
                    self.key_entered = true;
                },
            }
            self.kb = None;
            return Nav::Stay;
        }
        self.update(ctx);
        if a == Action::B {
            if self.step > 0 { ctx.sfx(Sfx::Back); self.go(self.step - 1) }
            return Nav::Stay;
        }
        let (rows, keys): (Vec<_>, Vec<_>) = self.rows(ctx).into_iter().unzip();
        let (i, step) = match self.list.handle(&a, &rows, ctx) {
            ListEvent::None => return Nav::Stay,
            ListEvent::Activate(i) => (i, 0),
            ListEvent::Adjust(i, s) => (i, s),
        };
        let s = if step == 0 { 1 } else { step };
        let Some(key) = keys.into_iter().nth(i) else { return Nav::Stay };
        match key {
            Key::Info => {}
            Key::Next => self.go((self.step + 1).min(STEPS.len() - 1)),
            Key::Mode => if let Some(m) = cycle(&THEME_MODES.map(|m| m.0), Some(ctx.cfg.theme_mode), s) { ctx.config(|c| c.theme_mode = m) },
            Key::Accent => step_accent(ctx, s),
            Key::Store(i) => ctx.config(|c| if let Some(v) = [&mut c.scan_steam, &mut c.scan_xbox, &mut c.scan_epic, &mut c.scan_gog].into_iter().nth(i) { *v = !*v }),
            // The ROM step lists ROM folders only, so their mode is fixed there.
            Key::Root(p) => if self.step == 4
                && let Some(mut rule) = ctx.roots.iter().find(|r| r.path == p).map(|r| r.rule.clone())
                && let Some(m) = cycle(&[ScanMode::OneGamePerSubfolder, ScanMode::Flat], Some(rule.mode), s) {
                rule.mode = m;
                set_root(ctx, p, rule);
            },
            Key::AddFolder => ctx.send(AppCmd::PickFolder("wizard_folder")),
            Key::AddRoms => ctx.send(AppCmd::PickFolder("wizard_roms")),
            Key::Secret => self.kb = Some(Keyboard::new("SteamGridDB key", "", true)),
            Key::Finish => {
                ctx.config(|c| c.setup_done = true);
                ctx.send(AppCmd::Rescan);
                return Nav::Home;
            }
        }
        Nav::Stay
    }

    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        let r = Rect::new(360., 110., 1200., 870.);
        panel(dl, ctx, r, RADIUS);
        let (title, text) = STEPS.get(self.step).copied().unwrap_or_default();
        dl.text(Rect::new(r.x + 40., r.y + 30., 860., 60.), title, TITLE, Weight::SemiBold, ctx.theme.accent.1, Align::Left);
        dl.paragraph(Rect::new(r.x + 40., r.y + 104., r.w - 80., 80.), text, SMALL, ctx.theme.text2, 2);
        for i in 0..STEPS.len() {
            let dot = Rect::new(r.x + r.w - 40. - (STEPS.len() - i) as f32 * 26., r.y + 50., 16., 16.);
            dl.rect(dot, 8., if i <= self.step { ctx.theme.accent } else { ctx.theme.text2.alpha(0.35).into() });
        }
        let rows: Vec<Row> = self.rows(ctx).into_iter().map(|x| x.0).collect();
        let mut moving = self.list.draw(dl, ctx, Rect::new(r.x + 30., r.y + 200., r.w - 60., 640.), &rows);
        if let Some(kb) = &mut self.kb { kb.draw(dl, ctx); moving = false }
        moving
    }

    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> {
        if let Some(kb) = &self.kb { return kb.hints() }
        let mut h = vec![(Button::A, "Select".to_owned())];
        if self.step > 0 { h.push((Button::B, "Back".into())) }
        h
    }
    fn wants_text(&self) -> bool { self.kb.is_some() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finishes_with_setup_saved_and_a_scan() {
        let mut ctx = kit::sample::ctx();
        let mut w = Wizard::default();
        for _ in 0..STEPS.len() {
            w.list.sel = w.rows(&ctx).len() - 1;
            if matches!(w.handle(Action::A, &mut ctx), Nav::Home) { break }
        }
        assert!(ctx.cfg.setup_done);
        assert!(ctx.cmds.iter().any(|c| matches!(c, AppCmd::Rescan)));
        assert!(!ctx.cmds.iter().any(|c| matches!(c, AppCmd::RiceApply(_))));
    }
}
