//! Widgets drawn inside grid tiles.
use super::{kit::*, pods::{self, LogPod, PicnicPod}, *};
use crate::gfx::{draw::*, icons::Icon};
use std::cell::Cell;

/// Seconds the dice shuffles before showing its pick.
const REVEAL: f64 = 0.8;

thread_local! {
    // `activate` only gets a Ctx, so the pick lives here: (game, time picked). UI is one thread.
    static PICK: Cell<Option<(GameId, f64)>> = const { Cell::new(None) };
}

fn playable(ctx: &Ctx) -> impl Iterator<Item = &Game> { ctx.games.iter().filter(|g| !g.hidden && !g.missing) }

fn recent(ctx: &Ctx) -> Vec<&Game> {
    let mut v: Vec<&Game> = playable(ctx).filter(|g| g.last_played.is_some()).collect();
    v.sort_by_key(|g| std::cmp::Reverse(g.last_played));
    v
}

pub fn ago(now: i64, then: i64) -> String {
    match now.saturating_sub(then) {
        ..60 => "Just now".into(),
        s @ ..3600 => format!("{}m ago", s / 60),
        s @ ..86400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86400),
    }
}

fn cover(dl: &mut DrawList, ctx: &Ctx, r: Rect, g: &Game) {
    dl.rect(r, 18., ctx.theme.tile);
    match &g.art.grid {
        Some(p) => dl.image(r, 18., p, Fit::Cover),
        None => dl.push(Cmd::Text { r: r.inset(8.), text: g.title.as_str().into(), size: 20., weight: Weight::SemiBold, color: ctx.theme.text, align: Align::Center, lines: 3 }),
    }
}

fn empty(dl: &mut DrawList, ctx: &Ctx, r: Rect, icon: Icon, text: &str) {
    let s = (r.h * 0.3).min(64.);
    dl.icon(Rect::new(r.x + r.w / 2. - s / 2., r.y + r.h * 0.45 - s, s, s), icon, ctx.theme.text2);
    dl.push(Cmd::Text { r: Rect::new(r.x + 10., r.y + r.h * 0.52, r.w - 20., r.h * 0.4), text: text.into(), size: 20., weight: Weight::SemiBold,
        color: ctx.theme.text2, align: Align::Center, lines: 2 });
}

/// Draw into `r`; `w`x`h` is the size in grid cells. The caller draws the selection ring.
pub fn draw(w: Widget, cells: (i32, i32), r: Rect, dl: &mut DrawList, ctx: &Ctx) -> bool {
    panel(dl, ctx, r, RADIUS);
    let t = &ctx.theme;
    let pad = (r.h * 0.08).clamp(8., 20.);
    let inner = r.inset(pad);
    match w {
        Widget::Clock => {
            let now = chrono::Local::now();
            let size = (r.h * 0.3).min(inner.w / 5.).clamp(24., 96.);
            let time = super::chrome::clock_text(now.time(), ctx.cfg.clock_24h);
            dl.text(Rect::new(inner.x, inner.y, inner.w, inner.h * 0.65), time, size, Weight::Bold, t.text, Align::Center);
            let date = now.format(if cells.0 > 1 { "%A %-d %B" } else { "%a %-d %b" }).to_string();
            dl.text(Rect::new(inner.x, inner.y + inner.h * 0.62, inner.w, inner.h * 0.3), date, 22., Weight::SemiBold, t.accent.1, Align::Center);
        }
        Widget::LastPlayed => {
            let Some(g) = recent(ctx).first().copied() else { empty(dl, ctx, r, Icon::Play, "Nothing played yet"); return false };
            let cw = (inner.h * 2. / 3.).min(inner.w * 0.4);
            cover(dl, ctx, Rect { w: cw, ..inner }, g);
            let x = inner.x + cw + pad;
            let tw = inner.w - cw - pad;
            dl.push(Cmd::Text { r: Rect::new(x, inner.y, tw, inner.h * 0.62), text: g.title.as_str().into(), size: 26., weight: Weight::SemiBold,
                color: t.text, align: Align::Left, lines: if inner.h > 180. { 3 } else { 2 } });
            let when = g.last_played.map_or(String::new(), |p| ago(crate::db::now(), p));
            dl.text(Rect::new(x, inner.y + inner.h - 34., tw, 34.), when, 22., Weight::SemiBold, t.accent.1, Align::Left);
        }
        Widget::RecentlyPlayed => {
            let games = recent(ctx);
            if games.is_empty() { empty(dl, ctx, r, Icon::Clock, "Nothing played yet"); return false }
            let n = if cells.0 >= 3 { 5 } else { 3 };
            let cw = (inner.w - (n - 1) as f32 * 10.) / n as f32;
            for (i, g) in games.iter().take(n).enumerate() {
                cover(dl, ctx, Rect::new(inner.x + i as f32 * (cw + 10.), inner.y, cw, inner.h), g);
            }
        }
        Widget::RandomGame => {
            let pick = PICK.get().and_then(|(id, at)| Some((ctx.game(id)?, ctx.t - at)));
            let Some((g, age)) = pick else {
                empty(dl, ctx, r, Icon::Dice, if playable(ctx).next().is_some() { "Random game" } else { "No games yet" });
                return false;
            };
            let rolling = (0. ..REVEAL).contains(&age);
            let shown = if rolling { playable(ctx).nth((age * 14.) as usize % playable(ctx).count().max(1)).unwrap_or(g) } else { g };
            if cells.0 > 1 {
                let cw = (inner.h * 2. / 3.).min(inner.w * 0.4);
                cover(dl, ctx, Rect { w: cw, ..inner }, shown);
                let x = inner.x + cw + pad;
                dl.push(Cmd::Text { r: Rect::new(x, inner.y, inner.w - cw - pad, inner.h * 0.65), text: shown.title.as_str().into(), size: 26.,
                    weight: Weight::SemiBold, color: t.text, align: Align::Left, lines: 2 });
                if !rolling { dl.text(Rect::new(x, inner.y + inner.h - 34., inner.w - cw - pad, 34.), "A to play", 22., Weight::SemiBold, t.accent.1, Align::Left) }
            } else {
                cover(dl, ctx, inner, shown);
            }
            return rolling;
        }
        Widget::Log => {
            let days = pods::daily(&ctx.sessions, &chrono::Local, chrono::Local::now().date_naive());
            let total: i64 = days.iter().map(|d| d.total_s).sum();
            if total == 0 { empty(dl, ctx, r, Icon::Chart, "No play this week"); return false }
            dl.text(Rect::new(inner.x, inner.y, inner.w, 32.), format!("This week  {}", fmt_play(total)), 22., Weight::SemiBold, t.accent.1, Align::Left);
            let max = days.iter().map(|d| d.total_s).max().unwrap_or(1).max(1) as f32;
            let (bottom, height) = (inner.y + inner.h - 28., (inner.h - 68.).max(4.));
            let step = inner.w / 7.;
            for (i, d) in days.iter().enumerate() {
                let x = inner.x + i as f32 * step;
                let h = (height * d.total_s as f32 / max).max(4.);
                dl.rect(Rect::new(x + step * 0.2, bottom - h, step * 0.6, h), 6., t.accent);
                dl.text(Rect::new(x, bottom, step, 28.), d.date.format("%a").to_string().chars().take(1).collect::<String>(), 20., Weight::SemiBold, t.text2, Align::Center);
            }
        }
        Widget::Picnic => {
            // shortcut: takes the app's first entry as the newest; file times need I/O the UI must not do.
            match ctx.shots.iter().find_map(|s| s.1.first()) {
                Some(p) => dl.image(r.inset(6.), RADIUS - 6., p, Fit::Cover),
                None => empty(dl, ctx, r, Icon::Camera, "No screenshots yet"),
            }
        }
    }
    false
}

/// What pressing A does.
pub fn activate(w: Widget, ctx: &mut Ctx) -> Nav {
    let launch = |ctx: &mut Ctx, id| { ctx.sfx(Sfx::Launch); ctx.send(AppCmd::Launch(id)) };
    match w {
        Widget::Clock => {}
        Widget::LastPlayed | Widget::RecentlyPlayed => match recent(ctx).first().map(|g| g.id) {
            Some(id) => launch(ctx, id),
            None => ctx.sfx(Sfx::Error),
        },
        Widget::RandomGame => match PICK.get().filter(|p| ctx.game(p.0).is_some()) {
            Some((_, at)) if (0. ..REVEAL).contains(&(ctx.t - at)) => {}
            Some((id, _)) => { PICK.set(None); launch(ctx, id) }
            None => {
                let ids: Vec<GameId> = playable(ctx).map(|g| g.id).collect();
                let seed = (ctx.t.to_bits() ^ crate::db::now() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
                match ids.get(seed as usize % ids.len().max(1)) {
                    Some(&id) => { PICK.set(Some((id, ctx.t))); ctx.sfx(Sfx::Pop) }
                    None => ctx.sfx(Sfx::Error),
                }
            }
        },
        Widget::Log => { ctx.sfx(Sfx::Select); return Nav::Push(Box::new(LogPod::default())) }
        Widget::Picnic => { ctx.sfx(Sfx::Select); return Nav::Push(Box::new(PicnicPod::default())) }
    }
    Nav::Stay
}

/// Allowed sizes in cells, smallest first.
pub fn sizes(w: Widget) -> &'static [(i32, i32)] {
    match w {
        Widget::Clock | Widget::RandomGame => &[(1, 1), (2, 1)],
        Widget::LastPlayed | Widget::Log => &[(2, 1), (2, 2)],
        Widget::RecentlyPlayed => &[(2, 1), (3, 1)],
        Widget::Picnic => &[(1, 1), (2, 1), (2, 2)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn random_game_picks_then_launches_after_the_reveal() {
        let mut ctx = kit::sample::ctx();
        PICK.set(None);
        let launches = |c: &Ctx| c.cmds.iter().filter(|c| matches!(c, AppCmd::Launch(_))).count();
        activate(Widget::RandomGame, &mut ctx);
        activate(Widget::RandomGame, &mut ctx);
        assert_eq!(launches(&ctx), 0);
        ctx.t += 1.;
        activate(Widget::RandomGame, &mut ctx);
        assert_eq!(launches(&ctx), 1);
    }

    #[test]
    fn every_widget_draws_full_and_empty() {
        let mut ctx = kit::sample::ctx();
        for round in 0..2 {
            for w in [Widget::Clock, Widget::LastPlayed, Widget::RecentlyPlayed, Widget::RandomGame, Widget::Log, Widget::Picnic] {
                for &(cw, ch) in sizes(w) {
                    let mut dl = DrawList::default();
                    draw(w, (cw, ch), Rect::new(100., 100., cw as f32 * 200., ch as f32 * 200.), &mut dl, &ctx);
                    assert!(!dl.cmds.is_empty(), "{round} {w:?}");
                }
                activate(w, &mut ctx);
            }
            ctx.games.clear(); ctx.sessions.clear(); ctx.shots.clear();
        }
    }
}
