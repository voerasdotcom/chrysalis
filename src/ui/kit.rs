//! Shared drawing pieces. Use these instead of raw rects so Solid and Glass, light and dark stay consistent.
use super::*;
use crate::{config::Material, gfx::{draw::*, icons::Icon}};

pub const RADIUS: f32 = 28.;
pub const BODY: f32 = 26.;
pub const SMALL: f32 = 22.;
pub const TITLE: f32 = 40.;

fn soft_shadow(ctx: &Ctx) -> Option<Shadow> { Some(Shadow { blur: 24., dy: 6., color: ctx.theme.shadow }) }

/// Card or bar surface in the configured material.
pub fn panel(dl: &mut DrawList, ctx: &Ctx, r: Rect, radius: f32) {
    let shadow = soft_shadow(ctx);
    match ctx.cfg.material {
        Material::Glass => {
            let mut glass = ctx.cfg.glass();
            // Dark text needs a lighter panel than white text needs a dark one.
            if !ctx.theme.dark { glass.tint = 1. - (1. - glass.tint) * 0.45 }
            dl.push(Cmd::Glass { r, radius, fill: ctx.theme.card, glass, shadow })
        }
        Material::Solid => dl.push(Cmd::Rect { r, radius, fill: ctx.theme.card, border: 0., border_fill: Color::CLEAR.into(), shadow }),
    }
}

/// Selection ring with glow. `a` fades it.
pub fn ring(dl: &mut DrawList, ctx: &Ctx, r: Rect, radius: f32, a: f32) {
    let s = ctx.theme.selection;
    dl.push(Cmd::Rect { r: r.inset(-6.), radius: radius + 6., fill: Color::CLEAR.into(), border: 6.,
        border_fill: Fill(s.0.alpha(a), s.1.alpha(a)), shadow: Some(Shadow { blur: 26., dy: 0., color: ctx.theme.glow.alpha(a) }) });
}

/// Coloured capsule with icon and label. Returns its width.
pub fn pill(dl: &mut DrawList, x: f32, y: f32, icon: Icon, label: &str, fill: Fill) -> f32 {
    let w = 72. + text_w(label, SMALL);
    dl.rect(Rect::new(x, y, w, 52.), 26., fill);
    dl.icon(Rect::new(x + 14., y + 12., 28., 28.), icon, Color::WHITE);
    dl.text(Rect::new(x + 50., y, w - 50., 52.), label, SMALL, Weight::SemiBold, Color::WHITE, Align::Left);
    w
}

/// Small grey key cap with a button name, as in the status bars.
pub fn keycap(dl: &mut DrawList, ctx: &Ctx, x: f32, cy: f32, b: Button) -> f32 {
    let label = match b { Button::A => "A", Button::B => "B", Button::X => "X", Button::Y => "Y", Button::Lb => "LB", Button::Rb => "RB",
        Button::Lt => "LT", Button::Rt => "RT", Button::Start => "MENU", Button::View => "VIEW", Button::Dpad => "D-PAD" };
    let w = if label.len() == 1 { 34. } else { 20. + label.len() as f32 * 13. };
    dl.rect(Rect::new(x, cy - 17., w, 34.), if label.len() == 1 { 17. } else { 10. }, ctx.theme.text2);
    dl.text(Rect::new(x, cy - 17., w, 34.), label, 18., Weight::Bold, ctx.theme.card.0, Align::Center);
    w
}

/// Right-hand part of a settings row.
#[derive(Clone, Debug, PartialEq)]
pub enum Value { None, Chevron, Toggle(bool), /// 0..1 with label
    Slider(f32, String), Choice(String), Text(String), Danger }

#[derive(Clone, Debug, PartialEq)]
pub struct Row { pub icon: Option<Icon>, pub title: String, pub detail: String, pub value: Value, pub enabled: bool }
impl Row {
    pub fn new(title: impl Into<String>, value: Value) -> Self { Self { icon: None, title: title.into(), detail: String::new(), value, enabled: true } }
    pub fn icon(mut self, i: Icon) -> Self { self.icon = Some(i); self }
    pub fn detail(mut self, d: impl Into<String>) -> Self { self.detail = d.into(); self }
    pub fn enabled(mut self, e: bool) -> Self { self.enabled = e; self }
}

/// Vertical focus list with smooth scroll. Owns only focus and scroll; rows are rebuilt each frame.
#[derive(Default, Clone, Debug)]
pub struct List { pub sel: usize, scroll: f32, glow: f32 }

pub enum ListEvent { None, Activate(usize), /// -1 or +1; repeat steps are the same size
    Adjust(usize, i32) }

const ROW_H: f32 = 92.;

impl List {
    pub fn handle(&mut self, a: &Action, rows: &[Row], ctx: &mut Ctx) -> ListEvent {
        if rows.is_empty() { return ListEvent::None }
        self.sel = self.sel.min(rows.len() - 1);
        match a {
            Action::Move(d @ (Dir::Up | Dir::Down), rep) => {
                let n = rows.len();
                let next = match (d, rep) {
                    (Dir::Up, _) if self.sel > 0 => self.sel - 1,
                    (Dir::Down, _) if self.sel + 1 < n => self.sel + 1,
                    (Dir::Up, false) => n - 1, (Dir::Down, false) => 0,
                    _ => self.sel,
                };
                if next != self.sel { self.sel = next; ctx.sfx(Sfx::Navigate) }
                ListEvent::None
            }
            Action::Move(d, _) if rows[self.sel].enabled && matches!(rows[self.sel].value, Value::Slider(..) | Value::Choice(_) | Value::Toggle(_)) => {
                let step = if *d == Dir::Left { -1 } else { 1 };
                ctx.sfx(if step < 0 { Sfx::SliderDecrease } else { Sfx::SliderIncrease });
                ListEvent::Adjust(self.sel, step)
            }
            Action::A if rows[self.sel].enabled => { ctx.sfx(Sfx::Select); ListEvent::Activate(self.sel) }
            Action::A => { ctx.sfx(Sfx::Error); ListEvent::None }
            _ => ListEvent::None,
        }
    }

    /// Draw inside `r`. Returns true while scrolling.
    pub fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx, r: Rect, rows: &[Row]) -> bool {
        if rows.is_empty() { return false }
        self.sel = self.sel.min(rows.len() - 1);
        let max = (rows.len() as f32 * ROW_H - r.h).max(0.);
        let target = (self.sel as f32 * ROW_H + ROW_H / 2. - r.h / 2.).clamp(0., max);
        let moving = approach(&mut self.scroll, target, 16., ctx.dt) | approach(&mut self.glow, 1., 12., ctx.dt);
        dl.push(Cmd::PushClip(r));
        for (i, row) in rows.iter().enumerate() {
            let c = Rect::new(r.x + 10., r.y + i as f32 * ROW_H - self.scroll + 5., r.w - 20., ROW_H - 10.);
            if c.intersects(r) { draw_row(dl, ctx, c, row, i == self.sel) }
        }
        dl.push(Cmd::PopClip);
        moving
    }
}

pub fn draw_row(dl: &mut DrawList, ctx: &Ctx, c: Rect, row: &Row, sel: bool) {
    let t = &ctx.theme;
    let dim = if row.enabled { 1. } else { 0.4 };
    if sel {
        dl.push(Cmd::Rect { r: c, radius: 20., fill: t.text.alpha(0.08).into(), border: 4., border_fill: t.selection, shadow: None });
    }
    let mut x = c.x + 24.;
    if let Some(i) = row.icon { dl.icon(Rect::new(x, c.y + c.h / 2. - 20., 40., 40.), i, t.icon.alpha(dim)); x += 62. }
    // Room for whatever stands on the right.
    let text_w = match row.value { Value::None | Value::Danger => c.w - 24., Value::Chevron => c.w - 70., _ => c.w * 0.62 } - (x - c.x);
    let color = if row.value == Value::Danger { t.warning } else { t.text };
    if row.detail.is_empty() {
        dl.text(Rect::new(x, c.y, text_w, c.h), row.title.as_str(), BODY, Weight::SemiBold, color.alpha(dim), Align::Left);
    } else {
        dl.text(Rect::new(x, c.y + 8., text_w, 38.), row.title.as_str(), BODY, Weight::SemiBold, color.alpha(dim), Align::Left);
        dl.text(Rect::new(x, c.y + 44., text_w, 30.), row.detail.as_str(), 20., Weight::Medium, t.text2.alpha(dim), Align::Left);
    }
    let (right, cy) = (c.x + c.w - 24., c.y + c.h / 2.);
    let label = Rect::new(c.x + c.w * 0.62, c.y, c.w * 0.38 - 24., c.h);
    match &row.value {
        Value::None | Value::Danger => {}
        Value::Chevron => dl.icon(Rect::new(right - 30., cy - 15., 30., 30.), Icon::ChevronRight, t.text2.alpha(dim)),
        Value::Toggle(on) => {
            let r = Rect::new(right - 84., cy - 23., 84., 46.);
            let fill = if *on { t.accent } else { t.text2.alpha(0.5).into() };
            dl.rect(r, 23., Fill(fill.0.alpha(dim), fill.1.alpha(dim)));
            dl.rect(Rect::new(if *on { r.x + 42. } else { r.x + 4. }, r.y + 4., 38., 38.), 19., Color::WHITE.alpha(dim));
        }
        Value::Slider(v, s) => {
            let track = Rect::new(right - 340., cy - 6., 240., 12.);
            dl.rect(track, 6., t.text2.alpha(0.35 * dim));
            dl.rect(Rect { w: (track.w * v.clamp(0., 1.)).max(12.), ..track }, 6., Fill(t.accent.0.alpha(dim), t.accent.1.alpha(dim)));
            dl.rect(Rect::new(track.x + track.w * v.clamp(0., 1.) - 14., cy - 14., 28., 28.), 14., Color::WHITE.alpha(dim));
            dl.text(Rect::new(right - 90., c.y, 90., c.h), s.as_str(), SMALL, Weight::SemiBold, t.text2.alpha(dim), Align::Right);
        }
        Value::Choice(s) => {
            dl.icon(Rect::new(right - 24., cy - 12., 24., 24.), Icon::ChevronRight, t.text2.alpha(dim));
            dl.text(Rect { w: label.w - 34., ..label }, s.as_str(), SMALL, Weight::SemiBold, t.text.alpha(dim), Align::Right);
        }
        Value::Text(s) => dl.text(label, s.as_str(), SMALL, Weight::Medium, t.text2.alpha(dim), Align::Right),
    }
}

/// Yes/No dialog. Focus starts on No.
pub struct Confirm { pub title: String, pub lines: Vec<String>, pub yes: String, pub cmd: Option<AppCmd>, pub on_yes: bool }
impl Confirm {
    pub fn new(title: impl Into<String>, lines: Vec<String>, yes: impl Into<String>, cmd: AppCmd) -> Self {
        Self { title: title.into(), lines, yes: yes.into(), cmd: Some(cmd), on_yes: false }
    }
}
impl Screen for Confirm {
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        match a {
            Action::Move(Dir::Left | Dir::Right, _) => { self.on_yes = !self.on_yes; ctx.sfx(Sfx::Navigate); Nav::Stay }
            Action::B => { ctx.sfx(Sfx::Back); Nav::Pop }
            Action::A => {
                ctx.sfx(if self.on_yes { Sfx::Select } else { Sfx::Back });
                if self.on_yes && let Some(c) = self.cmd.take() { ctx.send(c) }
                Nav::Pop
            }
            _ => Nav::Stay,
        }
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        dl.rect(SCREEN, 0., Color::BLACK.alpha(0.55));
        let n = self.lines.len().min(18) as f32;
        let h = 230. + n * 40.;
        let r = Rect::new((W - 1000.) / 2., (H - h) / 2., 1000., h);
        panel(dl, ctx, r, RADIUS);
        dl.text(Rect::new(r.x + 40., r.y + 26., r.w - 80., 60.), self.title.as_str(), 34., Weight::Bold, ctx.theme.text, Align::Left);
        for (i, l) in self.lines.iter().take(18).enumerate() {
            dl.text(Rect::new(r.x + 40., r.y + 96. + i as f32 * 40., r.w - 80., 40.), l.as_str(), SMALL, Weight::Medium, ctx.theme.text2, Align::Left);
        }
        for (i, label) in ["Cancel", self.yes.as_str()].into_iter().enumerate() {
            let b = Rect::new(r.x + 40. + i as f32 * 470., r.y + r.h - 104., 450., 68.);
            let sel = (i == 1) == self.on_yes;
            dl.rect(b, 34., if sel && i == 1 { ctx.theme.accent } else { ctx.theme.text.alpha(0.10).into() });
            if sel { ring(dl, ctx, b, 34., 1.) }
            dl.text(b, label, BODY, Weight::SemiBold, if sel && i == 1 { Color::WHITE } else { ctx.theme.text }, Align::Center);
        }
        false
    }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![(Button::A, "Choose".into()), (Button::B, "Cancel".into())] }
    fn overlay(&self) -> bool { true }
}

/// Width of one line of Poppins, for sizing panels around text. Kerning and fallback fonts are ignored.
pub fn text_w(s: &str, size: f32) -> f32 {
    static FACE: std::sync::LazyLock<ttf_parser::Face<'static>> =
        std::sync::LazyLock::new(|| ttf_parser::Face::parse(include_bytes!("../../assets/fonts/Poppins-Bold.ttf"), 0).expect("bundled font"));
    let em = FACE.units_per_em() as f32;
    s.chars().map(|c| FACE.glyph_index(c).and_then(|g| FACE.glyph_hor_advance(g)).map_or(1., |a| a as f32 / em)).sum::<f32>() * size
}

/// Largest size up to `size` at which `s` fits in `w`, but never below `min`.
pub fn fit_size(s: &str, size: f32, w: f32, min: f32) -> f32 { (size * w / text_w(s, size).max(1.)).clamp(min.min(size), size) }

/// Text drawn straight on the backdrop: white over a picture, the theme's text colour over its plain background.
pub fn on_backdrop(ctx: &Ctx, picture: bool) -> Color { if picture || ctx.cfg.wallpaper.is_some() { Color::WHITE } else { ctx.theme.text } }

#[cfg(test)]
pub(crate) mod sample {
    use super::*;
    use crate::{config::Config, sys, theme::Theme};

    fn game(id: i64, title: &str, platform: &str) -> Game {
        Game {
            id, source: Source::Steam, source_key: id.to_string(), title: title.into(), sort_title: title.to_lowercase(), platform: platform.into(),
            launch: LaunchSpec { target: LaunchTarget::Exe("x".into()), args: vec![], cwd: None, pre: None, post: None, track_dir: None, env: vec![] },
            install_dir: None, meta: Metadata::default(), favorite: false, hidden: false, missing: false, added_at: 0,
            playtime_s: 600, play_count: 2, last_played: Some(crate::db::now() - 7200 * id),
            art: Art { grid: (id % 2 == 0).then(|| "g.png".into()), ..Default::default() },
        }
    }

    pub fn ctx() -> Ctx {
        let now = crate::db::now();
        Ctx {
            windows: true, cfg: Config::default(), theme: Theme::builtin(true), themes: vec!["default".into(), "other".into()],
            games: (1..8).map(|i| game(i, &format!("A game with a rather long title number {i}"), if i > 4 { "snes" } else { "windows" })).collect(),
            folders: vec![],
            sessions: (0..40).map(|i| Session { id: i, game_id: 1 + i % 5, started_at: now - i * 20_000, ended_at: Some(now - i * 20_000 + 5000), active_s: 4000 }).collect(),
            layouts: vec![],
            roots: vec![WatchedRoot { id: 1, path: "/games".into(), rule: WatchRule { mode: ScanMode::Flat, platform: None, ignore: vec![], exe_override: Default::default() } }],
            shots: vec![(Some(1), (0..30).map(|i| format!("{i}.png").into()).collect()), (None, vec!["u.png".into()])],
            status: sys::status::Status { media: Some(sys::status::Media { title: "Night Drive".into(), artist: "Test Artist".into(), playing: true }), battery_pct: Some(8), charging: true, wifi: sys::status::Radio::Connected, bluetooth: sys::status::Radio::On,
                volume: Some(0.5), brightness: Some(50), refresh_hz: Some(120), refresh_options: vec![60, 120], dnd: None, muted: false },
            hw: sys::hardware::State { model: sys::hardware::Model::RogAlly, model_name: "ROG Ally".into(),
                caps: sys::hardware::Caps { profiles: true, watts: Some((7, 30)), fan_curve: true, cpu_boost: true, led: true,
                    vram_options: vec![sys::hardware::Vram::Auto, sys::hardware::Vram::Gb(4)], pad_mode: true, armoury_crate: true, handheld_companion: false },
                vrr: Some(true), ..Default::default() },
            riced: true, secrets: vec!["steamgriddb"], busy: Some(("Scanning".into(), Some(0.5))), picked: None, t: 100., dt: 0.016, ..Ctx::new(Config::default(), Theme::builtin(true))
        }
    }
}
