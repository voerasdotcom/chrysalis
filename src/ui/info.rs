//! Game Info: logo and actions on the left, Game Info / Activity Log tabs on the right.
use super::{kit::*, menus, *};
use crate::gfx::{draw::*, icons::Icon};
use chrono::{Datelike, Local, TimeZone};
use std::sync::Arc;

pub struct Info { id: GameId, folder: Option<i64>, tab: usize, sel: usize, shown: f32, viewer: Option<usize> }

const ACTIONS: [(&str, Icon); 3] = [("Play", Icon::Play), ("Favorite", Icon::Star), ("Options", Icon::Settings)];

fn date(ts: i64) -> String { Local.timestamp_opt(ts, 0).single().map_or_else(String::new, |d| d.format("%-d %b %Y").to_string()) }

/// Seconds played on each of the last seven local days, oldest first.
fn week(sessions: &[Session], id: GameId, today: chrono::NaiveDate) -> [i64; 7] {
    let mut out = [0; 7];
    for s in sessions.iter().filter(|s| s.game_id == id) {
        let Some(d) = Local.timestamp_opt(s.started_at, 0).single() else { continue };
        let ago = (today - d.date_naive()).num_days();
        if (0..7).contains(&ago) { out[6 - ago as usize] += s.active_s }
    }
    out
}

impl Info {
    pub fn new(id: GameId, folder: Option<i64>) -> Self { Self { id, folder, tab: 0, sel: 0, shown: 0., viewer: None } }

    fn draw_info(&self, dl: &mut DrawList, ctx: &Ctx, g: &Game, r: Rect) {
        let t = &ctx.theme;
        let mut right = r.x + r.w - 32.;
        for (s, label, icon, color) in [(g.meta.hltb_full_s, "to complete", Icon::Trophy, "sunflower"), (g.meta.hltb_main_s, "to beat", Icon::Clock, "wisteria")] {
            let Some(s) = s else { continue };
            let text = format!("{}h {label}", (s + 1800) / 3600);
            let w = 72. + text.len() as f32 * 13.5;
            right -= w;
            pill(dl, right, r.y + 28., icon, &text, crate::theme::folder_fill(color));
            right -= 14.;
        }
        dl.text(Rect::new(r.x + 32., r.y + 22., right - r.x - 40., 64.), g.title.as_str(), TITLE, Weight::Bold, t.accent.1, Align::Left);
        let by = g.meta.developer.as_ref().or(g.meta.publisher.as_ref());
        let line = [Some(super::home::platform_label(g)), by.cloned(), g.meta.release_date.clone(), g.meta.genre.clone()].into_iter().flatten().collect::<Vec<_>>().join("  ·  ");
        dl.text(Rect::new(r.x + 32., r.y + 90., r.w - 64., 40.), line, SMALL, Weight::SemiBold, t.text2, Align::Left);
        let shots = !g.art.screenshots.is_empty();
        let h = if shots { r.h - 160. - 190. } else { r.h - 170. };
        let about = g.meta.description.as_deref().unwrap_or("No description yet. Choose Options, then Download artwork and info.");
        dl.paragraph(Rect::new(r.x + 32., r.y + 142., r.w - 64., h), about, 24., t.text, (h / 34.) as u32);
        for (i, p) in g.art.screenshots.iter().take(4).enumerate() {
            let w = (r.w - 64. - 42.) / 4.;
            let c = Rect::new(r.x + 32. + i as f32 * (w + 14.), r.y + r.h - 190., w, 158.);
            dl.rect(c, 16., t.tile);
            dl.image(c, 16., p, Fit::Cover);
        }
    }

    fn draw_log(&self, dl: &mut DrawList, ctx: &Ctx, g: &Game, r: Rect) {
        let t = &ctx.theme;
        dl.text(Rect::new(r.x + 32., r.y + 22., r.w - 64., 64.), "Activity Log", TITLE, Weight::Bold, t.accent.1, Align::Left);
        let first = ctx.sessions.iter().filter(|s| s.game_id == g.id).map(|s| s.started_at).min();
        let rows = [("Play Time", fmt_play(g.playtime_s)), ("Times Played", g.play_count.to_string()),
            ("Average Play Time", fmt_play(if g.play_count > 0 { g.playtime_s / g.play_count } else { 0 })),
            ("First Played", first.map_or("Never".into(), date)), ("Last Played", g.last_played.map_or("Never".into(), date))];
        let half = r.w * 0.46;
        for (i, (k, v)) in rows.iter().enumerate() {
            let y = r.y + 130. + i as f32 * 84.;
            dl.text(Rect::new(r.x + 32., y, half, 60.), *k, SMALL, Weight::SemiBold, t.text2, Align::Left);
            dl.text(Rect::new(r.x + 32., y, half, 60.), v.as_str(), SMALL, Weight::Bold, t.text, Align::Right);
            if i < 4 { dl.rect(Rect::new(r.x + 32., y + 70., half, 3.), 1.5, t.divider) }
        }
        let today = Local::now().date_naive();
        let days = week(&ctx.sessions, g.id, today);
        let hours = (days.iter().max().copied().unwrap_or(0) as f32 / 3600.).ceil().max(1.);
        let c = Rect::new(r.x + half + 140., r.y + 140., r.w - half - 180., 370.);
        let lines = if hours <= 6. { hours as i32 } else { 6 };
        for i in 0..=lines {
            let y = c.y + c.h - c.h * i as f32 / lines as f32;
            dl.rect(Rect::new(c.x, y, c.w, 2.), 1., t.divider);
            if i > 0 { dl.text(Rect::new(c.x - 70., y - 16., 58., 32.), format!("{:.0}h", hours * i as f32 / lines as f32), 20., Weight::SemiBold, t.text2, Align::Right) }
        }
        let step = c.w / 7.;
        for (i, s) in days.iter().enumerate() {
            let h = c.h * *s as f32 / 3600. / hours * self.shown;
            if *s > 0 { dl.rect(Rect::new(c.x + i as f32 * step + step * 0.22, c.y + c.h - h.max(6.), step * 0.56, h.max(6.)), 6., t.accent) }
            let d = today - chrono::Duration::days(6 - i as i64);
            let color = if i == 6 { t.accent.1 } else { t.text2 };
            dl.text(Rect::new(c.x + i as f32 * step, c.y + c.h + 12., step, 34.), ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][d.weekday().num_days_from_monday() as usize], 20., Weight::SemiBold, color, Align::Center);
        }
    }
}

impl Screen for Info {
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        let Some(g) = ctx.game(self.id).cloned() else { return Nav::Pop };
        if let Some(i) = &mut self.viewer {
            let n = g.art.screenshots.len();
            match a {
                Action::Move(Dir::Left, _) if *i > 0 => { *i -= 1; ctx.sfx(Sfx::Navigate) }
                Action::Move(Dir::Right, _) if *i + 1 < n => { *i += 1; ctx.sfx(Sfx::Navigate) }
                Action::B | Action::Y => { self.viewer = None; ctx.sfx(Sfx::Back) }
                _ => {}
            }
            return Nav::Stay;
        }
        match a {
            Action::B => { ctx.sfx(Sfx::Back); return Nav::Pop }
            Action::Lb | Action::Rb => { self.tab = 1 - self.tab; self.shown = 0.; ctx.sfx(Sfx::Navigate) }
            Action::Move(Dir::Up, _) if self.sel > 0 => { self.sel -= 1; ctx.sfx(Sfx::Navigate) }
            Action::Move(Dir::Down, _) if self.sel < 2 => { self.sel += 1; ctx.sfx(Sfx::Navigate) }
            Action::Y if !g.art.screenshots.is_empty() => { self.viewer = Some(0); ctx.sfx(Sfx::Pop) }
            Action::A => match self.sel {
                0 => { ctx.sfx(Sfx::Launch); ctx.send(AppCmd::Launch(self.id)) }
                1 => { ctx.sfx(Sfx::Pop); ctx.send(AppCmd::SetFavorite(vec![self.id], !g.favorite)) }
                _ => { ctx.sfx(Sfx::Select); return Nav::Push(Box::new(menus::game(self.id, self.folder, ctx))) }
            },
            _ => {}
        }
        Nav::Stay
    }

    fn backdrop(&self, ctx: &Ctx) -> Option<PathBuf> { ctx.game(self.id)?.art.hero.clone() }

    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        let Some(g) = ctx.game(self.id) else { return false };
        let busy = approach(&mut self.shown, 1., 10., ctx.dt);
        dl.rect(SCREEN, 0., Color::BLACK.alpha(0.35));
        let left = Rect::new(60., 130., 560., 380.);
        match &g.art.logo {
            Some(l) => dl.image(left, 0., l, Fit::Contain),
            None => dl.push(Cmd::Text { r: left, text: g.title.as_str().into(), size: 56., weight: Weight::Bold, color: on_backdrop(ctx, self.backdrop(ctx).is_some()), align: Align::Center, lines: 4 }),
        }
        for (i, (label, icon)) in ACTIONS.iter().enumerate() {
            let b = Rect::new(120., 560. + i as f32 * 100., 440., 80.);
            let sel = i == self.sel;
            if i == 0 { dl.rect(b, 40., ctx.theme.accent) } else { panel(dl, ctx, b, 40.) }
            if sel { ring(dl, ctx, b, 40., 1.) }
            let color = if i == 0 { Color::WHITE } else { ctx.theme.text };
            let (label, icon) = match i {
                0 if ctx.playing == Some(self.id) => ("Return to game", *icon),
                1 if g.favorite => ("Favorited", Icon::Star), 1 => (*label, Icon::StarOutline), _ => (*label, *icon),
            };
            dl.icon(Rect::new(b.x + 34., b.y + 22., 36., 36.), icon, color);
            dl.text(Rect::new(b.x + 90., b.y, b.w - 110., b.h), label, 28., Weight::SemiBold, color, Align::Left);
        }
        let r = Rect::new(660. + (1. - self.shown) * 40., 130., 1220., 760.);
        panel(dl, ctx, r, 36.);
        if self.tab == 0 { self.draw_info(dl, ctx, g, r) } else { self.draw_log(dl, ctx, g, r) }
        let tabs = Rect::new(660., 906., 560., 72.);
        panel(dl, ctx, tabs, 36.);
        keycap(dl, ctx, tabs.x + 18., tabs.y + 36., Button::Lb);
        keycap(dl, ctx, tabs.x + tabs.w - 64., tabs.y + 36., Button::Rb);
        for (i, (l, icon)) in [("Info", Icon::Info), ("Activity", Icon::Clock)].into_iter().enumerate() {
            let c = Rect::new(tabs.x + 76. + i as f32 * 206., tabs.y + 8., 200., 56.);
            let on = i == self.tab;
            if on { dl.rect(c, 28., ctx.theme.accent) }
            let color = if on { Color::WHITE } else { ctx.theme.text2 };
            dl.icon(Rect::new(c.x + 26., c.y + 13., 30., 30.), icon, color);
            dl.text(Rect::new(c.x + 66., c.y, c.w - 70., c.h), l, SMALL, Weight::SemiBold, color, Align::Left);
        }
        if let Some(p) = self.viewer.and_then(|i| g.art.screenshots.get(i)) {
            dl.rect(SCREEN, 0., Color::BLACK.alpha(0.92));
            dl.push(Cmd::Image { r: SCREEN, radius: 0., path: Arc::new(p.clone()), fit: Fit::Contain, alpha: 1., yaw: 0. });
        }
        busy
    }

    fn hints(&self, ctx: &Ctx) -> Vec<(Button, String)> {
        if self.viewer.is_some() { return vec![(Button::Dpad, "Browse".into()), (Button::B, "Close".into())] }
        let mut v = vec![(Button::A, "Choose".to_string())];
        if ctx.game(self.id).is_some_and(|g| !g.art.screenshots.is_empty()) { v.push((Button::Y, "Screenshots".into())) }
        v.push((Button::B, "Back".into()));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn week_buckets_by_local_day() {
        let now = Local::now();
        let s = |days: i64, a| Session { id: 0, game_id: 1, started_at: (now - chrono::Duration::days(days)).timestamp(), ended_at: None, active_s: a };
        let w = week(&[s(0, 10), s(0, 5), s(6, 7), s(8, 99), Session { game_id: 2, ..s(0, 1000) }], 1, now.date_naive());
        assert_eq!((w[6], w[0], w.iter().sum::<i64>()), (15, 7, 22));
    }
}
