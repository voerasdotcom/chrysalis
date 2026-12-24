//! Game Info: logo and actions on the left, Game Info / Activity Log tabs on the right.
use super::{kit::*, menus, *};
use crate::gfx::{draw::*, icons::Icon};
use chrono::{Datelike, Local, TimeZone};
use crate::achievements::{self, Copy, State};
use std::sync::Arc;

pub struct Info { id: GameId, folder: Option<i64>, tab: usize, sel: usize, shown: f32, viewer: Option<usize>,
    /// Row of the achievement list, if the list has the focus.
    row: Option<usize>, scroll: f32, asked: bool }

const TABS: [(&str, Icon, f32); 3] = [("Info", Icon::Info, 200.), ("Activity", Icon::Clock, 200.), ("Achievements", Icon::Trophy, 270.)];
const TROPHIES: usize = 2;
const ROW: f32 = 104.;
const ROWS: usize = 5;

/// The site has achievements for this game's system.
pub fn has_achievements(g: &Game) -> bool { g.source == Source::Rom && achievements::console(&g.platform).is_some() }
fn tabs(g: &Game) -> usize { if has_achievements(g) { 3 } else { 2 } }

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
    pub fn new(id: GameId, folder: Option<i64>) -> Self { Self { id, folder, tab: 0, sel: 0, shown: 0., viewer: None, row: None, scroll: 0., asked: false } }
    pub fn achievements(id: GameId) -> Self { Self { tab: TROPHIES, ..Self::new(id, None) } }

    fn set<'a>(&self, ctx: &'a Ctx) -> Option<&'a achievements::Set> { match ctx.achievements.get(&self.id) { Some((_, State::Ready(s))) if !s.list.is_empty() => Some(s), _ => None } }

    fn draw_achievements(&mut self, dl: &mut DrawList, ctx: &Ctx, r: Rect) -> bool {
        let t = &ctx.theme;
        let line = Rect::new(r.x + 32., r.y + 90., r.w - 64., 40.);
        dl.text(Rect::new(r.x + 32., r.y + 22., r.w - 64., 64.), "Achievements", TITLE, Weight::Bold, t.accent.1, Align::Left);
        let Some(set) = self.set(ctx) else {
            let text = match ctx.achievements.get(&self.id).map(|s| &s.1) {
                Some(State::NoKey) => "Add your RetroAchievements user name and web API key in Settings, Integrations. The key is in your settings on retroachievements.org.".into(),
                Some(State::Nothing | State::Ready(_)) => "RetroAchievements has nothing for this game yet.".into(),
                Some(State::Failed(why)) => format!("RetroAchievements did not answer: {why}."),
                Some(State::Loading) | None => "Asking RetroAchievements…".to_owned(),
            };
            dl.paragraph(Rect::new(line.x, line.y, line.w, 200.), text, 24., t.text, 4);
            return false;
        };
        let earned = set.list.iter().filter(|a| a.earned.is_some());
        let (n, points, all) = (earned.clone().count(), earned.map(|a| a.points).sum::<u32>(), set.list.iter().map(|a| a.points).sum::<u32>());
        let note = match set.copy {
            Copy::Unknown => "Your copy is another version, so it may not unlock these",
            _ if n == 0 => "Sign in to RetroAchievements in your emulator to unlock these",
            Copy::ByName => "Found by the game's name",
            Copy::Supported => "",
        };
        dl.text(line, format!("{n} of {} unlocked  ·  {points} of {all} points", set.list.len()), SMALL, Weight::SemiBold, t.text2, Align::Left);
        dl.text(line, note, 20., Weight::SemiBold, t.text2, Align::Right);
        let bar = Rect::new(line.x, r.y + 136., line.w, 10.);
        dl.rect(bar, 5., t.divider);
        if n > 0 { dl.rect(Rect::new(bar.x, bar.y, (bar.w * n as f32 / set.list.len() as f32 * self.shown).max(10.), bar.h), 5., t.accent) }
        let view = Rect::new(r.x + 16., r.y + 168., r.w - 32., ROW * ROWS as f32 + 40.);
        let end = (set.list.len() as f32 * ROW - view.h).max(0.);
        let busy = approach(&mut self.scroll, ((self.row.unwrap_or(0) as f32 - 2.) * ROW).clamp(0., end), 14., ctx.dt);
        dl.push(Cmd::PushClip(view));
        for (i, a) in set.list.iter().enumerate() {
            let c = Rect::new(view.x + 8., view.y + 4. + i as f32 * ROW - self.scroll, view.w - 16., ROW - 12.);
            if c.y + c.h < view.y || c.y > view.y + view.h { continue }
            dl.rect(c, 20., t.tile);
            if self.row == Some(i) { ring(dl, ctx, c, 20., 1.) }
            let b = Rect::new(c.x + 12., c.y + 12., 68., 68.);
            let on = a.earned.is_some();
            match &a.badge {
                Some(p) => dl.push(Cmd::Image { r: b, radius: 12., path: Arc::new(p.clone()), fit: Fit::Cover, alpha: if on { 1. } else { 0.3 }, yaw: 0. }),
                None => dl.icon(Rect::new(b.x + 14., b.y + 14., 40., 40.), if on { Icon::Trophy } else { Icon::Lock }, t.text2),
            }
            let (x, side) = (c.x + 98., 210.);
            let w = c.w - 98. - side - 24.;
            dl.text(Rect::new(x, c.y + 10., w, 36.), a.title.as_str(), 24., Weight::SemiBold, if on { t.text } else { t.text2 }, Align::Left);
            dl.text(Rect::new(x, c.y + 48., w, 32.), a.about.as_str(), 20., Weight::SemiBold, t.text2, Align::Left);
            let right = |y: f32| Rect::new(c.x + c.w - side - 16., c.y + y, side, 34.);
            dl.text(right(10.), if a.hardcore { format!("{} points, hardcore", a.points) } else { format!("{} points", a.points) }, 20., Weight::Bold, if on { t.accent.1 } else { t.text2 }, Align::Right);
            dl.text(right(48.), a.earned.map_or_else(|| format!("{:.0}% have it", a.rarity * 100.), |d| d.format("%-d %b %Y").to_string()), 20., Weight::SemiBold, t.text2, Align::Right);
        }
        dl.push(Cmd::PopClip);
        busy
    }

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
        let list = if self.tab == TROPHIES { self.set(ctx).map_or(0, |s| s.list.len()) } else { 0 };
        if let Some(i) = self.row.filter(|_| list > 0) {
            let to = match a {
                Action::Move(Dir::Up, _) => i.saturating_sub(1),
                Action::Move(Dir::Down, _) => (i + 1).min(list - 1),
                Action::Move(Dir::Left, _) | Action::B => { self.row = None; ctx.sfx(Sfx::Back); return Nav::Stay }
                Action::Lb | Action::Rb => i,
                _ => return Nav::Stay,
            };
            if to != i { self.row = Some(to); ctx.sfx(Sfx::Navigate) }
            if !matches!(a, Action::Lb | Action::Rb) { return Nav::Stay }
        }
        match a {
            Action::B => { ctx.sfx(Sfx::Back); return Nav::Pop }
            Action::Lb | Action::Rb => {
                let n = tabs(&g);
                self.tab = (self.tab + if a == Action::Rb { 1 } else { n - 1 }) % n;
                (self.shown, self.row) = (0., None);
                ctx.sfx(Sfx::Navigate)
            }
            Action::Move(Dir::Right, _) if list > 0 => { self.row = Some(0); ctx.sfx(Sfx::Navigate) }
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

    fn update(&mut self, ctx: &mut Ctx) {
        if self.asked || self.tab != TROPHIES { return }
        self.asked = true;
        // The site should not be asked again each time someone looks.
        if ctx.achievements.get(&self.id).is_none_or(|(t, s)| ctx.t - t > 60. || matches!(s, State::Failed(_))) { ctx.send(AppCmd::Achievements(self.id)) }
    }

    fn backdrop(&self, ctx: &Ctx) -> Option<PathBuf> { ctx.game(self.id)?.art.hero.clone() }

    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        let Some(g) = ctx.game(self.id) else { return false };
        let mut busy = approach(&mut self.shown, 1., 10., ctx.dt);
        dl.rect(SCREEN, 0., Color::BLACK.alpha(0.35));
        let left = Rect::new(60., 130., 560., 380.);
        match &g.art.logo {
            Some(l) => dl.image(left, 0., l, Fit::Contain),
            None => dl.push(Cmd::Text { r: left, text: g.title.as_str().into(), size: 56., weight: Weight::Bold, color: on_backdrop(ctx, self.backdrop(ctx).is_some()), align: Align::Center, lines: 4 }),
        }
        for (i, (label, icon)) in ACTIONS.iter().enumerate() {
            let b = Rect::new(120., 560. + i as f32 * 100., 440., 80.);
            let sel = i == self.sel && self.row.is_none();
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
        match self.tab { 0 => self.draw_info(dl, ctx, g, r), 1 => self.draw_log(dl, ctx, g, r), _ => busy |= self.draw_achievements(dl, ctx, r) }
        let shown = &TABS[..tabs(g)];
        let tabs = Rect::new(660., 906., 148. + shown.iter().map(|t| t.2 + 6.).sum::<f32>(), 72.);
        panel(dl, ctx, tabs, 36.);
        keycap(dl, ctx, tabs.x + 18., tabs.y + 36., Button::Lb);
        keycap(dl, ctx, tabs.x + tabs.w - 64., tabs.y + 36., Button::Rb);
        let mut x = tabs.x + 76.;
        for (i, &(l, icon, w)) in shown.iter().enumerate() {
            let c = Rect::new(x, tabs.y + 8., w, 56.);
            x += w + 6.;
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
        if self.row.is_some() { return vec![(Button::Dpad, "Browse".into()), (Button::B, "Back".into())] }
        let mut v = vec![(Button::A, "Choose".to_string())];
        if self.tab == TROPHIES && self.set(ctx).is_some() { v.push((Button::Dpad, "Browse".into())) }
        if ctx.game(self.id).is_some_and(|g| !g.art.screenshots.is_empty()) { v.push((Button::Y, "Screenshots".into())) }
        v.push((Button::B, "Back".into()));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn achievements_are_asked_for_and_browsed() {
        let mut ctx = sample::ctx();
        let id = ctx.games.iter().find(|g| g.platform == "snes").unwrap().id;
        for g in &mut ctx.games { if g.id == id { g.source = Source::Rom } else { g.source = Source::Steam } }
        let other = ctx.games.iter().find(|g| g.id != id).unwrap().id;
        let mut plain = Info::new(other, None);
        plain.handle(Action::Lb, &mut ctx);
        assert_eq!(plain.tab, 1, "no third tab for a game without");
        let mut s = Info::new(id, None);
        let asks = |ctx: &Ctx| ctx.cmds.iter().filter(|c| matches!(c, AppCmd::Achievements(_))).count();
        s.update(&mut ctx);
        assert_eq!(asks(&ctx), 0);
        s.handle(Action::Lb, &mut ctx);
        s.update(&mut ctx);
        s.update(&mut ctx);
        assert_eq!((s.tab, asks(&ctx)), (TROPHIES, 1));
        s.handle(Action::Move(Dir::Right, false), &mut ctx);
        assert_eq!(s.row, None, "nothing to browse yet");
        let one = achievements::Achievement { title: "t".into(), about: "a".into(), points: 5, earned: None, hardcore: false, rarity: 0.1, badge: None };
        ctx.achievements.insert(id, (ctx.t, State::Ready(achievements::Set { title: "g".into(), list: vec![one; 2], copy: Copy::Supported })));
        for (a, want) in [(Action::Move(Dir::Right, false), Some(0)), (Action::Move(Dir::Down, false), Some(1)), (Action::Move(Dir::Down, true), Some(1)), (Action::A, Some(1)), (Action::B, None)] {
            assert!(matches!(s.handle(a, &mut ctx), Nav::Stay));
            assert_eq!(s.row, want);
        }
        assert!(!ctx.cmds.iter().any(|c| matches!(c, AppCmd::Launch(_))));
        assert!(matches!(s.handle(Action::B, &mut ctx), Nav::Pop));
        Info::achievements(id).update(&mut ctx);
        assert_eq!(asks(&ctx), 1, "a fresh answer is kept");
    }

    #[test]
    fn week_buckets_by_local_day() {
        let now = Local::now();
        let s = |days: i64, a| Session { id: 0, game_id: 1, started_at: (now - chrono::Duration::days(days)).timestamp(), ended_at: None, active_s: a };
        let w = week(&[s(0, 10), s(0, 5), s(6, 7), s(8, 99), Session { game_id: 2, ..s(0, 1000) }], 1, now.date_naive());
        assert_eq!((w[6], w[0], w.iter().sum::<i64>()), (15, 7, 22));
    }
}
