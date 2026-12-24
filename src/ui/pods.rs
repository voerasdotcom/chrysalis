//! Activity Log and Picnic (screenshots).
use super::{kit::*, *};
use crate::gfx::{draw::*, icons::Icon};
use chrono::{DateTime, Days, NaiveDate, TimeZone};

/// Split one session's played seconds over the local days it covers, in proportion to wall time on each.
pub fn split_days<Tz: TimeZone>(tz: &Tz, start: i64, ended: Option<i64>, active_s: i64) -> Vec<(NaiveDate, i64)> {
    let active = active_s.clamp(0, 30 * 86400);
    let wall = ended.map_or(0, |e| e.saturating_sub(start)).clamp(active, 30 * 86400).max(1);
    let Some(mut date) = DateTime::from_timestamp(start, 0).map(|d| d.with_timezone(tz).date_naive()) else { return vec![] };
    let (mut out, mut done, end) = (vec![], 0, start.saturating_add(wall));
    let mut at = start;
    while at < end {
        let Some(next) = date.checked_add_days(Days::new(1)) else { break };
        // 01:00 covers zones whose DST jump skips midnight.
        let midnight = [0, 1].iter().filter_map(|&h| next.and_hms_opt(h, 0, 0)).find_map(|n| tz.from_local_datetime(&n).earliest());
        let cut = midnight.map_or(end, |m| m.timestamp()).clamp(at + 1, end);
        let upto = active * (cut - start) / wall;
        out.push((date, upto - done));
        (done, at, date) = (upto, cut, next);
    }
    out
}

#[derive(Debug, PartialEq)]
pub struct Day { pub date: NaiveDate, pub total_s: i64, /// (game, session start, seconds on this day)
    pub sessions: Vec<(GameId, i64, i64)> }

/// The seven days ending `today`, oldest first.
pub fn daily<Tz: TimeZone>(sessions: &[Session], tz: &Tz, today: NaiveDate) -> Vec<Day> {
    let mut days: Vec<Day> = (0..7).rev().filter_map(|i| today.checked_sub_days(Days::new(i))).map(|date| Day { date, total_s: 0, sessions: vec![] }).collect();
    for s in sessions {
        for (date, secs) in split_days(tz, s.started_at, s.ended_at, s.active_s) {
            if let Some(d) = days.iter_mut().find(|d| d.date == date) && secs > 0 {
                d.total_s += secs;
                d.sessions.push((s.game_id, s.started_at, secs));
            }
        }
    }
    days
}

#[derive(Debug, PartialEq)]
pub struct Rank { pub game: GameId, pub total_s: i64, pub times: i64, pub avg_s: i64, pub longest_s: i64 }

/// Most played first. A session counts once however many days it crosses.
pub fn ranking(sessions: &[Session]) -> Vec<Rank> {
    let mut by: std::collections::BTreeMap<GameId, Rank> = Default::default();
    for s in sessions.iter().filter(|s| s.active_s > 0) {
        let r = by.entry(s.game_id).or_insert(Rank { game: s.game_id, total_s: 0, times: 0, avg_s: 0, longest_s: 0 });
        r.total_s += s.active_s;
        r.times += 1;
        r.longest_s = r.longest_s.max(s.active_s);
    }
    let mut v: Vec<Rank> = by.into_values().map(|r| Rank { avg_s: r.total_s / r.times, ..r }).collect();
    v.sort_by_key(|r| std::cmp::Reverse(r.total_s));
    v
}

fn title(ctx: &Ctx, id: GameId) -> String { ctx.game(id).map_or("Removed game".into(), |g| g.title.clone()) }

pub(super) fn heading(dl: &mut DrawList, ctx: &Ctx, r: Rect, text: &str) {
    dl.text(Rect::new(r.x + 40., r.y + 20., r.w - 80., 60.), text, TITLE, Weight::SemiBold, ctx.theme.accent.1, Align::Left);
}

pub(super) fn note(dl: &mut DrawList, ctx: &Ctx, r: Rect, text: &str) { dl.text(r, text, BODY, Weight::SemiBold, ctx.theme.text2, Align::Center) }

pub(super) const BODY_R: Rect = Rect::new(60., 120., 1800., 860.);

#[derive(Default)]
pub struct LogPod { ranking: bool, /// Days back from today.
    back: usize, list: List }

impl LogPod {
    fn days(ctx: &Ctx) -> Vec<Day> { daily(&ctx.sessions, &chrono::Local, chrono::Local::now().date_naive()) }

    fn rows(&self, ctx: &Ctx) -> Vec<Row> {
        if self.ranking {
            return ranking(&ctx.sessions).iter().map(|r| Row::new(title(ctx, r.game), Value::Text(fmt_play(r.total_s)))
                .detail(format!("Played {} {}  ·  average {}  ·  longest {}", r.times, if r.times == 1 { "time" } else { "times" }, fmt_play(r.avg_s), fmt_play(r.longest_s)))
                .icon(Icon::Trophy)).collect();
        }
        let days = Self::days(ctx);
        let Some(d) = days.iter().rev().nth(self.back) else { return vec![] };
        d.sessions.iter().map(|&(g, start, secs)| {
            let at = DateTime::from_timestamp(start, 0).map_or(String::new(), |t| super::chrome::clock_text(t.with_timezone(&chrono::Local).time(), ctx.cfg.clock_24h));
            Row::new(title(ctx, g), Value::Text(fmt_play(secs))).detail(format!("Started {at}")).icon(Icon::Gamepad)
        }).collect()
    }

    fn chart(&self, dl: &mut DrawList, ctx: &Ctx, r: Rect) {
        let t = &ctx.theme;
        let days = Self::days(ctx);
        let max = days.iter().map(|d| d.total_s).max().unwrap_or(0);
        let hours = ((max + 3599) / 3600).max(1);
        let every = (hours as u64).div_ceil(6).max(1) as i64;
        let top = hours.div_euclid(every) * every + if hours % every == 0 { 0 } else { every };
        let plot = Rect::new(r.x + 60., r.y + 40., r.w - 60., r.h - 90.);
        for h in (every..=top).step_by(every as usize) {
            let y = plot.y + plot.h * (1. - h as f32 / top as f32);
            dl.rect(Rect::new(plot.x, y, plot.w, 3.), 1.5, t.divider);
            dl.text(Rect::new(r.x, y - 16., 50., 32.), format!("{h}h"), 20., Weight::SemiBold, t.text2, Align::Right);
        }
        dl.rect(Rect::new(plot.x, plot.y + plot.h, plot.w, 3.), 1.5, t.divider);
        let step = plot.w / 7.;
        let selected = 6usize.saturating_sub(self.back);
        for (i, d) in days.iter().enumerate() {
            let x = plot.x + i as f32 * step;
            if i == selected { dl.rect(Rect::new(x + 6., plot.y - 36., step - 12., plot.h + 84.), 18., t.text.alpha(0.08)) }
            let h = plot.h * d.total_s as f32 / (top * 3600) as f32;
            if d.total_s > 0 {
                dl.rect(Rect::new(x + step * 0.3, plot.y + plot.h - h.max(6.), step * 0.4, h.max(6.)), 6., t.accent);
                dl.text(Rect::new(x, plot.y + plot.h - h - 36., step, 32.), fmt_play(d.total_s), 20., Weight::SemiBold, t.text, Align::Center);
            }
            let c = if i == 6 { t.accent.1 } else { t.text };
            dl.text(Rect::new(x, plot.y + plot.h + 8., step, 36.), d.date.format("%a").to_string(), 22., Weight::SemiBold, c, Align::Center);
        }
    }
}

impl Screen for LogPod {
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        match a {
            Action::B => { ctx.sfx(Sfx::Back); return Nav::Pop }
            Action::Lb | Action::Rb => { self.ranking = !self.ranking; self.list = List::default(); ctx.sfx(Sfx::Navigate) }
            Action::Move(d @ (Dir::Left | Dir::Right), _) if !self.ranking => {
                self.back = if d == Dir::Left { (self.back + 1).min(6) } else { self.back.saturating_sub(1) };
                self.list = List::default();
                ctx.sfx(Sfx::Navigate);
            }
            Action::Move(..) => { let rows = self.rows(ctx); self.list.handle(&a, &rows, ctx); }
            _ => {}
        }
        Nav::Stay
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        panel(dl, ctx, BODY_R, RADIUS);
        heading(dl, ctx, BODY_R, "Activity Log");
        for (i, name) in ["Daily Activity", "Games Ranking"].into_iter().enumerate() {
            let b = Rect::new(1220. + i as f32 * 310., 140., 290., 56.);
            let on = (i == 1) == self.ranking;
            dl.rect(b, 28., if on { ctx.theme.accent } else { ctx.theme.text.alpha(0.08).into() });
            dl.text(b, name, SMALL, Weight::SemiBold, if on { Color::WHITE } else { ctx.theme.text }, Align::Center);
        }
        let rows = self.rows(ctx);
        let list = if self.ranking { Rect::new(80., 230., 1760., 660.) } else {
            self.chart(dl, ctx, Rect::new(100., 220., 1720., 400.));
            Rect::new(80., 640., 1760., 276.)
        };
        if rows.is_empty() { note(dl, ctx, list, if self.ranking { "Play a game to fill the ranking" } else { "Nothing played on this day" }) }
        self.list.draw(dl, ctx, list, &rows)
    }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> {
        let mut h = vec![(Button::Lb, "Tab".into()), (Button::Rb, "Tab".into())];
        if !self.ranking { h.push((Button::Dpad, "Day".into())) }
        h.push((Button::B, "Back".into()));
        h
    }
}

const COLS: usize = 4;

#[derive(Default)]
pub struct PicnicPod { list: List, /// Open game; None while the list of games shows.
    album: Option<Option<GameId>>, sel: usize, full: bool, scroll: f32 }

impl PicnicPod {
    fn albums(ctx: &Ctx) -> impl Iterator<Item = &(Option<GameId>, Vec<std::path::PathBuf>)> { ctx.shots.iter().filter(|s| !s.1.is_empty()) }
    fn name(ctx: &Ctx, g: Option<GameId>) -> String { g.map_or("Unmatched".into(), |g| title(ctx, g)) }
    fn rows(ctx: &Ctx) -> Vec<Row> {
        Self::albums(ctx).map(|s| Row::new(Self::name(ctx, s.0), Value::Text(s.1.len().to_string())).icon(Icon::Camera)).collect()
    }
    fn shots<'a>(&self, ctx: &'a Ctx) -> Option<&'a [std::path::PathBuf]> {
        let key = self.album?;
        Self::albums(ctx).find(|s| s.0 == key).map(|s| s.1.as_slice())
    }
}

impl Screen for PicnicPod {
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        let Some(n) = self.shots(ctx).map(<[_]>::len) else {
            (self.album, self.full) = (None, false);
            if a == Action::B { ctx.sfx(Sfx::Back); return Nav::Pop }
            let rows = Self::rows(ctx);
            if let ListEvent::Activate(i) = self.list.handle(&a, &rows, ctx) {
                self.album = Self::albums(ctx).nth(i).map(|s| s.0);
                (self.sel, self.scroll) = (0, 0.);
            }
            return Nav::Stay;
        };
        self.sel = self.sel.min(n - 1);
        let old = self.sel;
        match a {
            Action::B => { ctx.sfx(Sfx::Back); if self.full { self.full = false } else { self.album = None } }
            Action::A => { ctx.sfx(Sfx::Select); self.full = true }
            Action::Move(Dir::Left, _) => self.sel = self.sel.saturating_sub(1),
            Action::Move(Dir::Right, _) => self.sel = (self.sel + 1).min(n - 1),
            Action::Move(Dir::Up, _) if !self.full && self.sel >= COLS => self.sel -= COLS,
            Action::Move(Dir::Down, _) if !self.full && self.sel / COLS < (n - 1) / COLS => self.sel = (self.sel + COLS).min(n - 1),
            _ => {}
        }
        if old != self.sel { ctx.sfx(Sfx::Navigate) }
        Nav::Stay
    }

    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        let Some(shots) = self.shots(ctx).filter(|_| self.album.is_some()) else {
            panel(dl, ctx, BODY_R, RADIUS);
            heading(dl, ctx, BODY_R, "Picnic");
            let rows = Self::rows(ctx);
            if rows.is_empty() { note(dl, ctx, BODY_R, "No screenshots yet") }
            return self.list.draw(dl, ctx, Rect::new(80., 220., 1760., 660.), &rows);
        };
        let sel = self.sel.min(shots.len() - 1);
        if self.full {
            dl.rect(SCREEN, 0., Color::BLACK);
            if let Some(p) = shots.get(sel) { dl.image(SCREEN, 0., p, Fit::Contain) }
            dl.text(Rect::new(40., H - 70., 300., 40.), format!("{} / {}", sel + 1, shots.len()), SMALL, Weight::SemiBold, Color::WHITE, Align::Left);
            return false;
        }
        panel(dl, ctx, BODY_R, RADIUS);
        heading(dl, ctx, BODY_R, &Self::name(ctx, self.album.flatten()));
        let view = Rect::new(80., 220., 1760., 740.);
        let (tw, th, gap) = (416., 234., 24.);
        let rows = shots.len().div_ceil(COLS);
        let max = (rows as f32 * (th + gap) - view.h).max(0.);
        let target = ((sel / COLS) as f32 * (th + gap) - (view.h - th) / 2.).clamp(0., max);
        let moving = approach(&mut self.scroll, target, 16., ctx.dt);
        dl.push(Cmd::PushClip(view));
        for (i, p) in shots.iter().enumerate() {
            let r = Rect::new(view.x + 12. + (i % COLS) as f32 * (tw + gap), view.y + 12. + (i / COLS) as f32 * (th + gap) - self.scroll, tw, th);
            if !r.intersects(view) { continue }
            dl.rect(r, 18., ctx.theme.tile);
            dl.image(r, 18., p, Fit::Cover);
            if i == sel { ring(dl, ctx, r, 18., 1.) }
        }
        dl.push(Cmd::PopClip);
        moving
    }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> {
        if self.full { vec![(Button::Dpad, "Previous / next".into()), (Button::B, "Back".into())] }
        else { vec![(Button::A, "Open".into()), (Button::B, "Back".into())] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn session(game_id: GameId, started_at: i64, ended_at: Option<i64>, active_s: i64) -> Session { Session { id: 0, game_id, started_at, ended_at, active_s } }
    fn at(tz: &FixedOffset, d: u32, h: u32) -> i64 {
        tz.from_local_datetime(&NaiveDate::from_ymd_opt(2026, 3, d).unwrap().and_hms_opt(h, 0, 0).unwrap()).unwrap().timestamp()
    }
    fn date(d: u32) -> NaiveDate { NaiveDate::from_ymd_opt(2026, 3, d).unwrap() }

    #[test]
    fn splits_at_local_midnight() {
        let tz = FixedOffset::east_opt(2 * 3600).unwrap();
        assert_eq!(split_days(&tz, at(&tz, 1, 23), Some(at(&tz, 2, 1)), 7200), vec![(date(1), 3600), (date(2), 3600)]);
        // Half the wall time was paused; the total stays exact.
        assert_eq!(split_days(&tz, at(&tz, 1, 23), Some(at(&tz, 2, 3)), 7201).iter().map(|x| x.1).sum::<i64>(), 7201);
        assert_eq!(split_days(&tz, at(&tz, 1, 10), None, 60), vec![(date(1), 60)]);
        assert!(split_days(&tz, i64::MAX, Some(i64::MIN), i64::MAX).is_empty());
    }

    #[test]
    fn totals_and_ranking() {
        let tz = FixedOffset::east_opt(0).unwrap();
        let s = [session(1, at(&tz, 7, 23), Some(at(&tz, 8, 1)), 7200), session(1, at(&tz, 8, 9), None, 600), session(2, at(&tz, 8, 12), None, 9000)];
        let days = daily(&s, &tz, date(8));
        assert_eq!((days.len(), days[5].total_s, days[6].total_s), (7, 3600, 3600 + 600 + 9000));
        assert_eq!(ranking(&s)[0].game, 2);
        assert_eq!(ranking(&s)[1], Rank { game: 1, total_s: 7800, times: 2, avg_s: 3900, longest_s: 7200 });
    }
}
