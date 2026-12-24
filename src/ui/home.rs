//! Home and folder contents: hero preview above a paged grid, or a single row in Standard, Carousel or Cover Flow.
use super::{grid, info::Info, kit::*, menus, pods, settings::Settings, widgets, *};
use crate::{config::{RowStyle, Sort}, gfx::{draw::*, icons::Icon}, theme::folder_fill};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const BAR: f32 = 96.;
const PAD: f32 = 28.;

#[derive(Default)]
pub struct Home {
    folder: Option<i64>,
    cells: Vec<Placed>,
    built: Option<(u64, usize)>,
    cur: usize,
    lane: (i32, i32),
    /// Pixels for the grid, item index for Carousel and Cover Flow.
    scroll: f32,
    ring: Option<Rect>,
    lift: HashMap<ItemRef, f32>,
    hero: f32,
    /// Arrangement before the held item moved, so neighbours slide back as it passes.
    held: Option<(ItemRef, Vec<Placed>)>,
    edit: bool,
    select: Option<HashSet<GameId>>,
    hits: Vec<(usize, Rect)>,
}

pub fn sort_games(v: &mut [&Game], sort: Sort) {
    match sort {
        Sort::Manual | Sort::AZ => v.sort_by(|a, b| a.sort_title.cmp(&b.sort_title)),
        Sort::RecentlyPlayed => v.sort_by_key(|g| (std::cmp::Reverse(g.last_played.unwrap_or(0).max(g.added_at)), g.id)),
        Sort::MostPlayed => v.sort_by_key(|g| (std::cmp::Reverse(g.playtime_s), g.sort_title.clone())),
        Sort::DateAdded => v.sort_by_key(|g| (std::cmp::Reverse(g.added_at), g.id)),
        Sort::Platform => v.sort_by(|a, b| (&a.platform, &a.sort_title).cmp(&(&b.platform, &b.sort_title))),
    }
}

fn item_sizes(item: &ItemRef) -> &'static [(i32, i32)] {
    match item { ItemRef::Widget(w) => widgets::sizes(*w), ItemRef::Game(_) => &[(1, 1), (2, 1), (2, 2), (3, 2)], _ => &[(1, 1)] }
}

impl Home {
    pub fn folder(id: i64) -> Self { Self { folder: Some(id), ..Default::default() } }

    fn single(&self, ctx: &Ctx) -> bool { ctx.cfg.density().rows == 1 && ctx.cfg.row_style != RowStyle::Standard }
    fn focus(&self) -> Option<&ItemRef> { self.cells.get(self.cur).map(|p| &p.item) }
    fn focus_game<'a>(&self, ctx: &'a Ctx) -> Option<&'a Game> {
        match self.focus()? {
            ItemRef::Game(id) => ctx.game(*id),
            ItemRef::Widget(Widget::LastPlayed) => ctx.sessions.first().and_then(|s| ctx.game(s.game_id)),
            _ => None,
        }
    }

    fn rebuild(&mut self, ctx: &Ctx) {
        let d = ctx.cfg.density();
        let visible = |g: &&Game| !g.missing && (ctx.cfg.show_hidden || !g.hidden);
        let keep = self.focus().cloned();
        let (saved, rest): (Vec<Placed>, Vec<(ItemRef, (i32, i32))>) = if let Some(id) = self.folder {
            let ids = ctx.folders.iter().find(|(f, _)| f.id == id).map(|(_, g)| g.as_slice()).unwrap_or_default();
            (vec![], ids.iter().filter_map(|i| ctx.game(*i)).filter(visible).map(|g| (ItemRef::Game(g.id), (1, 1))).collect())
        } else {
            // Games inside a regular folder live there, not on Home. Smart folders only point at them.
            let filed: HashSet<GameId> = ctx.folders.iter().filter(|(f, _)| f.rule.is_none()).flat_map(|(_, g)| g.iter().copied()).collect();
            let mut games: Vec<&Game> = ctx.games.iter().filter(visible).filter(|g| !filed.contains(&g.id)).collect();
            sort_games(&mut games, ctx.cfg.sort);
            let ids: HashSet<GameId> = games.iter().map(|g| g.id).collect();
            let exists = |i: &ItemRef| match i {
                ItemRef::Game(id) => ids.contains(id),
                ItemRef::Folder(id) => ctx.folders.iter().any(|(f, _)| f.id == *id),
                _ => true,
            };
            let saved: Vec<Placed> = if ctx.cfg.sort == Sort::Manual { ctx.layouts.get(ctx.cfg.zoom).cloned().unwrap_or_default() } else { vec![] };
            let saved: Vec<Placed> = saved.into_iter().filter(|p| exists(&p.item)).collect();
            let have: HashSet<ItemRef> = saved.iter().map(|p| p.item.clone()).collect();
            let mut rest = vec![];
            // A saved layout without a widget means the user removed it.
            if saved.is_empty() {
                let size = |w: i32| (w.min((d.cols / 4).max(1)), 1);
                rest.extend([(ItemRef::Widget(Widget::LastPlayed), size(2)), (ItemRef::Widget(Widget::Clock), size(2))]);
                rest.extend([Pod::Log, Pod::Picnic, Pod::Settings].map(|p| (ItemRef::Pod(p), (1, 1))));
            }
            rest.extend(ctx.folders.iter().map(|(f, _)| ItemRef::Folder(f.id)).chain(games.iter().map(|g| ItemRef::Game(g.id)))
                .filter(|i| !have.contains(i)).map(|i| (i, (1, 1))));
            (saved, rest)
        };
        self.cells = grid::pack(&saved, &rest, d.cols, d.rows);
        self.cur = keep.and_then(|k| self.cells.iter().position(|p| p.item == k)).unwrap_or(self.cur.min(self.cells.len().saturating_sub(1)));
        self.sync_lane(ctx);
        self.lift.retain(|k, _| self.cells.iter().any(|p| p.item == *k));
    }

    fn sync_lane(&mut self, ctx: &Ctx) {
        if let Some(p) = self.cells.get(self.cur) { self.lane = (p.page * ctx.cfg.density().cols + p.col, p.row) }
    }
    fn set_focus(&mut self, i: usize, ctx: &mut Ctx) {
        if i == self.cur { return }
        if self.focus_game(ctx).map(|g| g.id) != self.cells.get(i).and_then(|p| if let ItemRef::Game(id) = p.item { Some(id) } else { None }) { self.hero = 0. }
        self.cur = i;
        ctx.sfx(Sfx::Navigate);
    }

    fn turn_page(&mut self, by: i32, ctx: &mut Ctx) {
        let Some(c) = self.cells.get(self.cur) else { return };
        let to = if self.single(ctx) {
            Some((self.cur as i32 + by * 5).clamp(0, self.cells.len() as i32 - 1) as usize)
        } else {
            let (page, row, col) = (c.page + by, c.row, c.col);
            self.cells.iter().enumerate().filter(|(_, p)| p.page == page)
                .min_by_key(|(_, p)| (p.row - row).abs() * 10 + (p.col - col).abs()).map(|(i, _)| i)
        };
        if let Some(i) = to { self.set_focus(i, ctx); self.sync_lane(ctx) }
    }

    fn activate(&mut self, ctx: &mut Ctx) -> Nav {
        let Some(item) = self.focus().cloned() else { return Nav::Stay };
        match item {
            ItemRef::Game(id) => { ctx.sfx(Sfx::Launch); ctx.send(AppCmd::Launch(id)); Nav::Stay }
            ItemRef::Folder(id) => { ctx.sfx(Sfx::FolderOpen); Nav::Push(Box::new(Home::folder(id))) }
            ItemRef::Widget(w) => widgets::activate(w, ctx),
            ItemRef::Pod(p) => {
                ctx.sfx(Sfx::Select);
                Nav::Push(match p {
                    Pod::Log => Box::new(pods::LogPod::default()) as Box<dyn Screen>,
                    Pod::Picnic => Box::new(pods::PicnicPod::default()),
                    Pod::Settings => Box::new(Settings::default()),
                })
            }
        }
    }

    fn edit_action(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        let d = ctx.cfg.density();
        match a {
            Action::Move(dir, _) if self.held.is_some() => {
                let Some((item, base)) = &self.held else { return Nav::Stay };
                let Some(p) = self.cells.iter().find(|p| p.item == *item).cloned() else { return Nav::Stay };
                let mut n = p.clone();
                match dir { Dir::Left => n.col -= 1, Dir::Right => n.col += 1, Dir::Up => n.row -= 1, Dir::Down => n.row += 1 }
                if n.col < 0 && n.page > 0 { n.page -= 1; n.col = d.cols - n.w }
                // One page past the end is allowed, so a new page can be started.
                let last = base.iter().map(|p| p.page).max().unwrap_or(0);
                if n.col + n.w > d.cols && n.page <= last { n.page += 1; n.col = 0 }
                let item = item.clone();
                self.cells = grid::place(base, n, d.cols, d.rows);
                self.cur = self.cells.iter().position(|p| p.item == item).unwrap_or(0);
                ctx.sfx(Sfx::Navigate);
            }
            Action::Move(..) => return self.navigate(a, ctx),
            Action::A => match self.held.take() {
                Some(_) => { ctx.sfx(Sfx::Pop); self.sync_lane(ctx) }
                None => if let Some(i) = self.focus().cloned() { ctx.sfx(Sfx::Select); self.held = Some((i, self.cells.clone())) },
            },
            Action::Y => if let Some(p) = self.cells.get(self.cur).cloned() {
                let s = item_sizes(&p.item);
                let i = s.iter().position(|s| *s == (p.w, p.h)).map_or(0, |i| (i + 1) % s.len());
                let item = p.item.clone();
                self.cells = grid::place(&self.cells, Placed { w: s[i].0, h: s[i].1, ..p }, d.cols, d.rows);
                self.cur = self.cells.iter().position(|p| p.item == item).unwrap_or(0);
                if let Some((_, base)) = &mut self.held { *base = self.cells.clone() }
                ctx.sfx(Sfx::Pop);
            },
            Action::X if matches!(self.focus(), Some(ItemRef::Widget(_) | ItemRef::Pod(_))) => {
                self.held = None;
                self.cells.remove(self.cur);
                self.cur = self.cur.min(self.cells.len().saturating_sub(1));
                ctx.sfx(Sfx::Pop);
            }
            Action::Lb => self.turn_page(-1, ctx),
            Action::Rb => self.turn_page(1, ctx),
            Action::B | Action::Start => {
                if let Some((_, base)) = self.held.take() && a == Action::B { self.cells = base; self.cur = self.cur.min(self.cells.len().saturating_sub(1)); return Nav::Stay }
                self.edit = false;
                let zoom = ctx.cfg.zoom;
                if ctx.layouts.len() <= zoom { ctx.layouts.resize(zoom + 1, vec![]) }
                ctx.layouts[zoom] = self.cells.clone();
                ctx.send(AppCmd::SaveLayout(zoom, self.cells.clone()));
                if ctx.cfg.sort != Sort::Manual { ctx.config(|c| c.sort = Sort::Manual) }
                ctx.sfx(Sfx::Select);
            }
            _ => {}
        }
        Nav::Stay
    }

    fn navigate(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        let Action::Move(dir, _) = a else { return Nav::Stay };
        if self.single(ctx) {
            let to = match dir { Dir::Left if self.cur > 0 => self.cur - 1, Dir::Right if self.cur + 1 < self.cells.len() => self.cur + 1, _ => self.cur };
            self.set_focus(to, ctx);
            self.sync_lane(ctx);
        } else {
            let mut lane = self.lane;
            if let Some(i) = grid::step(&self.cells, ctx.cfg.density().cols, self.cur, dir, &mut lane) { self.lane = lane; self.set_focus(i, ctx) }
        }
        Nav::Stay
    }

    // Drawing

    fn sheet(&self, ctx: &Ctx) -> Rect {
        let top = (H * ctx.cfg.hero_split).max(112.);
        Rect::new(20., top, W - 40., H - top - BAR)
    }

    /// Tile rect in sheet space, before scrolling.
    fn tile_rect(p: &Placed, inner: Rect, d: crate::config::Density, page_pitch: f32) -> Rect {
        let (cw, ch) = (inner.w / d.cols as f32, inner.h / d.rows as f32);
        let (tw, th) = if d.rows == 1 { (cw - 28., ch) } else { let s = cw.min(ch) - 22.; (s, s) };
        Rect::new(inner.x + p.page as f32 * page_pitch + p.col as f32 * cw + (cw - tw) / 2., inner.y + p.row as f32 * ch + (ch - th) / 2.,
            cw * (p.w - 1) as f32 + tw, ch * (p.h - 1) as f32 + th)
    }

    fn draw_hero(&self, dl: &mut DrawList, ctx: &Ctx, area: Rect) {
        let a = self.hero;
        let ink = on_backdrop(ctx, self.backdrop(ctx).is_some());
        let shift = (1. - a) * 24.;
        let Some(g) = self.focus_game(ctx) else {
            let (title, sub) = match self.focus() {
                Some(ItemRef::Folder(id)) => ctx.folders.iter().find(|(f, _)| f.id == *id).map_or((String::new(), String::new()), |(f, g)| (f.name.clone(), format!("{} games", g.len()))),
                Some(ItemRef::Pod(Pod::Log)) => ("Log".into(), "Playtime and statistics".into()),
                Some(ItemRef::Pod(Pod::Picnic)) => ("Picnic".into(), "Screenshots by game".into()),
                Some(ItemRef::Pod(Pod::Settings)) => ("Settings".into(), String::new()),
                _ => return,
            };
            dl.text(Rect::new(area.x + 24. - shift, area.y + area.h - 190., 1100., 90.), title, 64., Weight::Bold, ink.alpha(a), Align::Left);
            dl.text(Rect::new(area.x + 24. - shift, area.y + area.h - 108., 1100., 44.), sub, 28., Weight::Medium, ink.alpha(0.8 * a), Align::Left);
            return;
        };
        let top = area.y + 100.;
        let logo = Rect::new(area.x + 24. - shift, top, 640., (area.y + area.h - 92. - top).max(0.));
        if let Some(l) = g.art.logo.as_ref().filter(|_| logo.h > 90.) {
            dl.push(Cmd::Image { r: logo, radius: 0., path: Arc::new(l.clone()), fit: Fit::Contain, alpha: a, yaw: 0. });
        } else {
            dl.push(Cmd::Text { r: Rect::new(logo.x, logo.y + logo.h - 170., 1000., 160.), text: g.title.as_str().into(), size: 60., weight: Weight::Bold,
                color: ink.alpha(a), align: Align::Left, lines: 2 });
        }
        let (mut x, y) = (area.x + 24., area.y + area.h - 74.);
        let fade = |f: Fill| Fill(f.0.alpha(a), f.1.alpha(a));
        let mut badge = |icon, label: &str, color: &str| x += pill(dl, x, y, icon, label, fade(folder_fill(color))) + 12.;
        if g.favorite { badge(Icon::Star, "Favorite", "sunflower") }
        if g.playtime_s >= 60 { badge(Icon::Clock, &fmt_play(g.playtime_s), "breeze") }
        if let Some(s) = g.meta.hltb_main_s { badge(Icon::Trophy, &format!("{}h to beat", (s + 1800) / 3600), "wisteria") }
        badge(Icon::Gamepad, &platform_label(g), "mint");
    }

    fn draw_tile(&self, dl: &mut DrawList, ctx: &Ctx, p: &Placed, r: Rect, yaw: f32, sel: bool) -> bool {
        let t = &ctx.theme;
        let radius = (r.w.min(r.h) * 0.16).min(34.);
        match &p.item {
            ItemRef::Game(id) => {
                let Some(g) = ctx.game(*id) else { return false };
                game_tile(dl, ctx, g, r, radius, yaw);
                if let Some(s) = &self.select {
                    let c = Rect::new(r.x + r.w - 52., r.y + 10., 42., 42.);
                    dl.rect(c, 21., if s.contains(id) { t.accent } else { Color::BLACK.alpha(0.45).into() });
                    if s.contains(id) { dl.icon(c.inset(8.), Icon::Check, Color::WHITE) }
                } else if ctx.playing == Some(*id) {
                    let c = Rect::new(r.x + r.w - 52., r.y + 10., 42., 42.);
                    dl.rect(c, 21., t.accent);
                    dl.icon(c.inset(9.), Icon::Play, Color::WHITE);
                }
                false
            }
            ItemRef::Folder(id) => {
                if let Some((f, games)) = ctx.folders.iter().find(|(f, _)| f.id == *id) { folder_tile(dl, ctx, f, games, r, radius) }
                false
            }
            ItemRef::Pod(p) => {
                let (icon, color) = match p { Pod::Log => (Icon::Clock, "breeze"), Pod::Picnic => (Icon::Camera, "mint"), Pod::Settings => (Icon::Settings, "slate") };
                frame(dl, ctx, r, radius, folder_fill(color));
                dl.icon(r.scaled(0.52), icon, Color::WHITE);
                false
            }
            ItemRef::Widget(w) => widgets::draw(*w, (p.w, p.h), r, dl, ctx) && sel,
        }
    }
}

pub fn platform_label(g: &Game) -> String {
    match g.source {
        Source::Steam => "Steam".into(), Source::Xbox => "Xbox".into(), Source::Epic => "Epic Games".into(), Source::Gog => "GOG".into(),
        Source::Port => "Port".into(), Source::Local => "PC".into(), Source::Rom => g.platform.to_uppercase(),
    }
}

/// The thick bordered tile every icon sits in.
fn frame(dl: &mut DrawList, ctx: &Ctx, r: Rect, radius: f32, fill: Fill) {
    let b = (r.w.min(r.h) * 0.035).clamp(4., 9.);
    let shadow = Some(Shadow { blur: 18., dy: 6., color: ctx.theme.shadow });
    if ctx.cfg.glass_on_tiles && ctx.cfg.material == crate::config::Material::Glass {
        dl.push(Cmd::Glass { r, radius, fill: ctx.theme.tile_border.into(), glass: ctx.cfg.glass(), shadow });
        dl.rect(r.inset(b), radius - b * 0.6, fill);
    } else {
        dl.push(Cmd::Rect { r, radius, fill, border: b, border_fill: ctx.theme.tile_border.into(), shadow });
    }
}

pub fn game_tile(dl: &mut DrawList, ctx: &Ctx, g: &Game, r: Rect, radius: f32, yaw: f32) {
    let b = (r.w.min(r.h) * 0.035).clamp(4., 9.);
    let inner = r.inset(b);
    let tall = r.h > r.w * 1.15;
    let art = if tall { [&g.art.grid, &g.art.icon, &g.art.hero] } else if r.w > r.h * 1.4 { [&g.art.hero, &g.art.grid, &g.art.icon] } else { [&g.art.icon, &g.art.grid, &g.art.hero] };
    let art = art.into_iter().flatten().next();
    if yaw.abs() < 0.01 {
        // Placeholder: a stable colour per title, visible until art loads.
        let names = ["breeze", "coral", "dawn", "mint", "wisteria", "orchid", "stormy", "slate"];
        let h = g.title.bytes().fold(7usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize));
        frame(dl, ctx, r, radius, folder_fill(names[h % names.len()]));
        if art.is_none() {
            let text = r.inset(b + r.w * 0.05);
            let longest = g.title.split_whitespace().max_by_key(|w| w.chars().count()).unwrap_or_default();
            let size = fit_size(longest, (r.w * 0.13).clamp(20., 40.), text.w * 0.96, 12.);
            // Text with several lines starts at the top, so a title that fits on one line is centred as one.
            let lines = if text_w(&g.title, size) <= text.w { 1 } else { ((text.h / (size * 1.3)) as u32).max(2) };
            dl.push(Cmd::Text { r: text, text: g.title.as_str().into(), size, weight: Weight::Bold, color: Color::WHITE, align: Align::Center, lines });
        }
    }
    if let Some(a) = art {
        dl.push(Cmd::Image { r: if yaw.abs() < 0.01 { inner } else { r }, radius: (radius - b * 0.6).max(4.), path: Arc::new(a.clone()), fit: Fit::Cover, alpha: 1., yaw });
    } else if yaw.abs() >= 0.01 {
        let r = Rect::new(r.x + r.w * 0.2, r.y, r.w * 0.6, r.h);
        frame(dl, ctx, r, radius, ctx.theme.tile.into());
        dl.push(Cmd::Text { r: r.inset(16.), text: g.title.as_str().into(), size: 24., weight: Weight::Bold, color: ctx.theme.text, align: Align::Center, lines: 4 });
    }
}

fn folder_tile(dl: &mut DrawList, ctx: &Ctx, f: &Folder, games: &[GameId], r: Rect, radius: f32) {
    let key = match &f.rule {
        Some(SmartRule::Favorites) => "favorites".into(), Some(SmartRule::Recent) => "recent".into(), Some(SmartRule::MostPlayed) => "most_played".into(),
        Some(SmartRule::Unplayed) => "unplayed".into(), Some(SmartRule::NewlyAdded) => "newly_added".into(),
        Some(SmartRule::Platform(p)) => format!("by_platform/{p}"), _ => String::new(),
    };
    if let Some(p) = ctx.theme.smart_folders.get(&key).map(|d| d.join("icon.png")) { return dl.image(r, radius, &p, Fit::Contain) }
    let fill = folder_fill(&f.color);
    let back = Fill(fill.1, fill.1.lerp(Color::BLACK, 0.08));
    let tab = r.h * 0.12;
    dl.push(Cmd::Rect { r: Rect::new(r.x, r.y, r.w * 0.5, r.h * 0.5), radius: radius * 0.8, fill: back, border: 0., border_fill: Color::CLEAR.into(), shadow: None });
    dl.push(Cmd::Rect { r: Rect::new(r.x, r.y + tab, r.w, r.h - tab), radius, fill, border: 0., border_fill: Color::CLEAR.into(), shadow: Some(Shadow { blur: 18., dy: 6., color: ctx.theme.shadow }) });
    let icon = match f.icon.as_deref().unwrap_or(match &f.rule {
        Some(SmartRule::Favorites) => "star", Some(SmartRule::Recent) => "clock", Some(SmartRule::MostPlayed) => "trophy", Some(SmartRule::Unplayed) => "play",
        Some(SmartRule::NewlyAdded) => "plus", Some(SmartRule::Source(Source::Port)) => "chip", Some(SmartRule::Platform(_)) => "gamepad", _ => "folder",
    }) {
        "star" => Icon::Star, "clock" => Icon::Clock, "trophy" => Icon::Trophy, "play" => Icon::Play, "plus" => Icon::Plus, "chip" => Icon::Chip,
        "handheld" => Icon::Handheld, "cartridge" => Icon::Cartridge, "disc" => Icon::Disc, "monitor" => Icon::Monitor, "gamepad" => Icon::Gamepad, _ => Icon::Folder,
    };
    let s = r.w.min(r.h);
    if s < 150. {
        dl.icon(Rect::new(r.x + r.w / 2. - s * 0.24, r.y + r.h * 0.56 - s * 0.24, s * 0.48, s * 0.48), icon, Color::WHITE);
    } else {
        dl.icon(Rect::new(r.x + r.w / 2. - s * 0.2, r.y + r.h * 0.44 - s * 0.2, s * 0.4, s * 0.4), icon, Color::WHITE);
        dl.text(Rect::new(r.x + 10., r.y + r.h * 0.70, r.w - 20., 30.), f.name.as_str(), fit_size(&f.name, 22., r.w - 24., 17.), Weight::Bold, Color::WHITE, Align::Center);
        dl.text(Rect::new(r.x + 10., r.y + r.h * 0.70 + 28., r.w - 20., 26.), games.len().to_string(), 20., Weight::SemiBold, Color::WHITE.alpha(0.8), Align::Center);
    }
}

impl Screen for Home {
    fn update(&mut self, ctx: &mut Ctx) {
        let key = (ctx.rev, ctx.cfg.zoom);
        if self.held.is_none() && !self.edit && self.built != Some(key) {
            let zoomed = self.built.is_some_and(|b| b.1 != key.1);
            self.rebuild(ctx);
            self.built = Some(key);
            if zoomed { self.ring = None; self.scroll = f32::NAN }
        }
        if self.folder.is_some() { return }
        match ctx.grid_req.take() {
            Some(GridReq::Edit) => self.edit = true,
            Some(GridReq::Select) => self.select = Some(HashSet::new()),
            Some(GridReq::Focus(id)) => if let Some(i) = self.cells.iter().position(|p| p.item == ItemRef::Game(id)) { self.set_focus(i, ctx); self.sync_lane(ctx) },
            Some(GridReq::Add(item)) if !self.cells.iter().any(|p| p.item == item) => {
                let d = ctx.cfg.density();
                self.cells = grid::pack(&self.cells, &[(item.clone(), item_sizes(&item)[0])], d.cols, d.rows);
                self.cur = self.cells.iter().position(|p| p.item == item).unwrap_or(0);
                self.edit = true;
            }
            _ => {}
        }
    }

    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        if self.edit { return self.edit_action(a, ctx) }
        match a {
            Action::Move(..) => return self.navigate(a, ctx),
            Action::Lb => self.turn_page(-1, ctx),
            Action::Rb => self.turn_page(1, ctx),
            Action::Scroll(d) => self.turn_page(if d > 0. { -1 } else { 1 }, ctx),
            Action::Lt | Action::Rt => {
                // Zoom out shows more. densities run from closest to widest.
                let z = if a == Action::Lt { ctx.cfg.zoom + 1 } else { ctx.cfg.zoom.wrapping_sub(1) };
                if z < ctx.cfg.densities.len() { ctx.config(|c| c.zoom = z); ctx.sfx(if a == Action::Lt { Sfx::GridZoomOut } else { Sfx::GridZoomIn }) }
            }
            Action::Click(x, y) => if let Some(&(i, _)) = self.hits.iter().rev().find(|(_, r)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h) {
                if i == self.cur { return self.handle(Action::A, ctx) }
                self.set_focus(i, ctx);
                self.sync_lane(ctx);
            },
            Action::A => match (&mut self.select, self.cells.get(self.cur).map(|p| &p.item)) {
                (Some(s), Some(ItemRef::Game(id))) => { if !s.remove(id) { s.insert(*id); } ctx.sfx(Sfx::Pop) }
                (Some(_), _) => ctx.sfx(Sfx::Error),
                _ => return self.activate(ctx),
            },
            Action::X => {
                if let Some(s) = &self.select {
                    if s.is_empty() { ctx.sfx(Sfx::Error); return Nav::Stay }
                    ctx.sfx(Sfx::Select);
                    let ids = s.iter().copied().collect();
                    self.select = None;
                    return Nav::Push(Box::new(menus::bulk(ids, self.folder, ctx)));
                }
                match self.focus() {
                    Some(ItemRef::Game(id)) => { ctx.sfx(Sfx::Select); return Nav::Push(Box::new(Info::new(*id, self.folder))) }
                    Some(ItemRef::Folder(id)) => { ctx.sfx(Sfx::Select); return Nav::Push(Box::new(menus::folder(*id, ctx))) }
                    _ => {}
                }
            }
            Action::Y => { ctx.sfx(Sfx::Select); return Nav::Push(Box::new(menus::Search::new())) }
            Action::Start => { ctx.sfx(Sfx::Pop); return Nav::Push(Box::new(menus::start(ctx))) }
            Action::View => { ctx.sfx(Sfx::Pop); return Nav::Push(Box::new(chrome::QuickSettings::default())) }
            Action::B => {
                if self.select.take().is_some() { ctx.sfx(Sfx::Back) }
                else if self.folder.is_some() { ctx.sfx(Sfx::FolderClose); return Nav::Pop }
                else if self.cur != 0 { self.set_focus(0, ctx); self.sync_lane(ctx) }
            }
            Action::Char(_) => {}
        }
        Nav::Stay
    }

    fn backdrop(&self, ctx: &Ctx) -> Option<PathBuf> {
        if !ctx.cfg.backdrop_follows_focus { return None }
        let g = self.focus_game(ctx)?;
        g.art.hero.clone().or_else(|| g.art.screenshots.first().cloned())
    }

    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        let d = ctx.cfg.density();
        let sheet = self.sheet(ctx);
        let inner = sheet.inset(PAD);
        let inner = if d.rows == 1 && ctx.cfg.show_labels { Rect { h: inner.h - 34., ..inner } } else { inner };
        let mut busy = approach(&mut self.hero, 1., 9., ctx.dt);
        let hero = Rect::new(20., 0., W - 40., sheet.y);
        if hero.h > 260. {
            if !ctx.cfg.backdrop_follows_focus && let Some(h) = self.focus_game(ctx).and_then(|g| g.art.hero.as_ref()) {
                let r = Rect::new(20., 20., W - 40., hero.h - 36.);
                dl.push(Cmd::Image { r, radius: RADIUS, path: Arc::new(h.clone()), fit: Fit::Cover, alpha: self.hero, yaw: 0. });
            }
            self.draw_hero(dl, ctx, hero);
        }
        panel(dl, ctx, sheet, 36.);
        self.hits.clear();
        if self.cells.is_empty() {
            let (a, b) = if self.folder.is_some() { ("This folder is empty", "Select games on Home, then choose Add to folder") }
                else { ("No games yet", "Open Settings, then Library & Data, to add folders or scan again") };
            dl.text(Rect { y: sheet.y + sheet.h / 2. - 60., h: 60., ..sheet }, a, 36., Weight::Bold, ctx.theme.text, Align::Center);
            dl.text(Rect { y: sheet.y + sheet.h / 2., h: 44., ..sheet }, b, 26., Weight::Medium, ctx.theme.text2, Align::Center);
            return busy;
        }
        self.cur = self.cur.min(self.cells.len() - 1);
        dl.push(Cmd::PushClip(sheet));
        if self.single(ctx) {
            if !self.scroll.is_finite() { self.scroll = self.cur as f32 }
            // Pixel scroll left over from the grid would make the row fly past.
            self.scroll = self.scroll.clamp(self.cur as f32 - 8., self.cur as f32 + 8.);
            busy |= approach(&mut self.scroll, self.cur as f32, 13., ctx.dt);
            let flow = ctx.cfg.row_style == RowStyle::CoverFlow;
            let (th, tw) = (inner.h * 0.92, (inner.h * 0.92 * 0.72).min(380.));
            let (cx, cy) = inner.center();
            let mut order: Vec<usize> = (0..self.cells.len()).filter(|i| (*i as f32 - self.scroll).abs() < 9.).collect();
            order.sort_by(|a, b| (*b as f32 - self.scroll).abs().total_cmp(&(*a as f32 - self.scroll).abs()));
            for i in order {
                let o = i as f32 - self.scroll;
                let near = o.abs().min(1.);
                let (x, scale, yaw) = if flow { (o.signum() * (near * 0.95 + (o.abs() - near) * 0.42) * tw, 1. - near * 0.16, -o.clamp(-1., 1.) * 0.95) }
                    else { (o * (tw + 34.) * (1. - near * 0.02), 1. - o.abs().min(3.) * 0.11, 0.) };
                let r = Rect::new(cx + x - tw / 2., cy - th / 2., tw, th).scaled(scale);
                let p = self.cells[i].clone();
                if i == self.cur { ring(dl, ctx, r, (r.w * 0.16).min(34.), 1. - near) }
                busy |= self.draw_tile(dl, ctx, &p, r, yaw, i == self.cur);
                self.hits.push((i, r));
            }
        } else {
            let paged = ctx.cfg.page_mode;
            let pitch = if paged { sheet.w } else { inner.w };
            let c = &self.cells[self.cur];
            let target = if paged { c.page as f32 * pitch } else {
                let r = Self::tile_rect(c, inner, d, pitch);
                let end = self.cells.iter().map(|p| { let r = Self::tile_rect(p, inner, d, pitch); r.x + r.w }).fold(0., f32::max);
                (r.center().0 - sheet.center().0).clamp(0., (end - inner.x - inner.w).max(0.))
            };
            if !self.scroll.is_finite() { self.scroll = target }
            busy |= approach(&mut self.scroll, target, 14., ctx.dt);
            let goal = Self::tile_rect(c, inner, d, pitch);
            let ring_r = self.ring.get_or_insert(goal);
            for (v, t) in [(&mut ring_r.x, goal.x), (&mut ring_r.y, goal.y), (&mut ring_r.w, goal.w), (&mut ring_r.h, goal.h)] { busy |= approach(v, t, 24., ctx.dt) }
            let ring_r = ring_r.offset(-self.scroll, 0.);
            // The focused tile goes last so its lift overlaps its neighbours.
            let order = (0..self.cells.len()).filter(|i| *i != self.cur).chain([self.cur]);
            for i in order {
                let p = self.cells[i].clone();
                let r = Self::tile_rect(&p, inner, d, pitch).offset(-self.scroll, 0.);
                if !r.inset(-40.).intersects(sheet) { continue }
                let sel = i == self.cur;
                let held = self.held.as_ref().is_some_and(|(h, _)| *h == p.item);
                let l = self.lift.entry(p.item.clone()).or_insert(0.);
                busy |= approach(l, if held { 1.8 } else if sel { 1. } else { 0. }, 18., ctx.dt);
                let r = r.scaled(1. + *l * 0.05);
                let radius = (r.w.min(r.h) * 0.16).min(34.);
                if sel { ring(dl, ctx, ring_r.scaled(1.05), radius, 1.) }
                busy |= self.draw_tile(dl, ctx, &p, r, 0., sel);
                self.hits.push((i, r));
            }
        }
        dl.push(Cmd::PopClip);
        if d.rows == 1 && ctx.cfg.show_labels && let Some(g) = self.focus_game(ctx) {
            dl.text(Rect::new(sheet.x, sheet.y + sheet.h - 50., sheet.w, 40.), g.title.as_str(), 26., Weight::SemiBold, ctx.theme.text, Align::Center);
        }
        let pages = self.cells.iter().map(|p| p.page).max().unwrap_or(0) + 1;
        if ctx.cfg.page_mode && pages > 1 && !self.single(ctx) {
            let page = self.cells[self.cur].page;
            let ink = on_backdrop(ctx, self.backdrop(ctx).is_some());
            if pages <= 16 {
                let mut x = 40.;
                for i in 0..pages {
                    let w = if i == page { 40. } else { 14. };
                    dl.rect(Rect::new(x, H - 55., w, 14.), 7., if i == page { ctx.theme.accent } else { ink.alpha(0.5).into() });
                    x += w + 12.;
                }
            } else {
                dl.text(Rect::new(40., H - 70., 300., 44.), format!("{} / {pages}", page + 1), 26., Weight::SemiBold, ink, Align::Left);
            }
        }
        busy
    }

    fn hints(&self, ctx: &Ctx) -> Vec<(Button, String)> {
        let h = |v: &[(Button, &str)]| v.iter().map(|(b, s)| (*b, s.to_string())).collect();
        if self.edit {
            let mut v: Vec<(Button, String)> = if self.held.is_some() { h(&[(Button::A, "Place"), (Button::Y, "Resize"), (Button::B, "Undo")]) } else { h(&[(Button::A, "Pick up"), (Button::Y, "Resize"), (Button::B, "Done")]) };
            if matches!(self.focus(), Some(ItemRef::Widget(_) | ItemRef::Pod(_))) { v.insert(2, (Button::X, "Remove".into())) }
            return v;
        }
        if let Some(s) = &self.select { return vec![(Button::A, "Select".into()), (Button::X, format!("Actions ({})", s.len())), (Button::B, "Cancel".into())] }
        let mut v: Vec<(Button, String)> = match self.focus() {
            Some(ItemRef::Game(id)) => h(&[(Button::A, if ctx.playing == Some(*id) { "Return to game" } else { "Play" }), (Button::X, "Info")]),
            Some(ItemRef::Folder(_)) => h(&[(Button::A, "Open"), (Button::X, "Options")]),
            Some(_) => h(&[(Button::A, "Open")]),
            None => vec![],
        };
        v.push((Button::Y, "Search".into()));
        if self.folder.is_some() { v.push((Button::B, "Back".into())) }
        v.push((Button::Start, "Menu".into()));
        v
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{db::Db, theme::Theme};

    pub fn ctx(n: usize) -> Ctx {
        let mut db = Db::memory().unwrap();
        let v: Vec<Found> = (0..n).map(|i| Found { source: Source::Local, source_key: format!("/g/{i}"), title: format!("Game {i}"), platform: "windows".into(), install_dir: None,
            launch: LaunchSpec { target: LaunchTarget::Exe("/x".into()), args: vec![], cwd: None, pre: None, post: None, track_dir: None, env: vec![] } }).collect();
        db.upsert_scan(&v, &[], &[]).unwrap();
        db.add_folder("F", "mint", None, None).unwrap();
        let mut c = Ctx::new(Config { setup_done: true, ..Default::default() }, Theme::builtin(true));
        c.games = db.games().unwrap();
        c.folders = db.folders().unwrap().into_iter().map(|f| (f, c.games.iter().take(3).map(|g| g.id).collect())).collect();
        c
    }

    /// Random input through every screen this file and its menus can reach, with the library changing underneath.
    #[test]
    fn random_input_never_panics_or_empties_the_stack() {
        for (seed, n) in [(1u64, 0usize), (2, 1), (3, 40), (4, 400)] {
            let mut c = ctx(n);
            let all = c.games.clone();
            let mut stack: Vec<Box<dyn Screen>> = vec![Box::new(Home::default())];
            if n == 40 { let id = all[0].id; c.playing = Some(id); stack.push(Box::new(menus::in_game(&c, id))) }
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut rnd = |m: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x % m };
            for i in 0..4000 {
                c.dt = 0.008;
                c.t += 0.008;
                let dir = [Dir::Up, Dir::Down, Dir::Left, Dir::Right][rnd(4) as usize];
                let a = match rnd(22) { 0..=8 => Action::Move(dir, rnd(2) == 0), 9 | 10 => Action::A, 11 | 12 => Action::B, 13 => Action::X, 14 => Action::Y, 15 => Action::Lb, 16 => Action::Rb,
                    17 => Action::Lt, 18 => Action::Rt, 19 => Action::Start, 20 => Action::Char('1'), _ => Action::Click(rnd(1920) as f32, rnd(1080) as f32) };
                if i % 97 == 0 { c.games = if rnd(3) == 0 { vec![] } else { all.clone() }; c.rev += 1 }
                if i % 331 == 0 { let r = [1, 2, 4][rnd(3) as usize]; let s = [RowStyle::Standard, RowStyle::Carousel, RowStyle::CoverFlow][rnd(3) as usize]; c.config(|c| { c.densities[1].rows = r; c.row_style = s; c.page_mode = r != 2 }) }
                for s in &mut stack { s.update(&mut c) }
                match stack.last_mut().unwrap().handle(a, &mut c) {
                    Nav::Stay => {}
                    Nav::Push(s) => if stack.len() < 12 { stack.push(s) },
                    Nav::Pop => if stack.len() > 1 { stack.pop(); },
                    Nav::Replace(s) => { stack.pop(); stack.push(s) }
                    Nav::Home => stack = vec![Box::new(Home::default())],
                }
                c.cmds.clear();
                let mut dl = DrawList::default();
                for s in &mut stack { s.draw(&mut dl, &c); s.hints(&c); }
                let depth = dl.cmds.iter().fold(0, |d, c| match c { Cmd::PushClip(_) => d + 1, Cmd::PopClip => d - 1, _ => d });
                assert_eq!(depth, 0);
            }
        }
    }

    #[test]
    fn dropping_an_edit_saves_a_manual_layout() {
        let mut c = ctx(6);
        let mut h = Home::default();
        c.grid_req = Some(GridReq::Edit);
        h.update(&mut c);
        let first = h.cells[0].item.clone();
        for a in [Action::A, Action::Move(Dir::Right, false), Action::A, Action::B] { h.handle(a, &mut c); }
        assert_eq!(c.cfg.sort, Sort::Manual);
        h.update(&mut c);
        assert_eq!(h.cells.iter().find(|p| p.item == first).unwrap().col, 1);
        assert!(c.cmds.iter().any(|c| matches!(c, AppCmd::SaveLayout(1, _))));
    }

    #[test]
    fn games_in_a_folder_leave_home_but_smart_folders_do_not_take_them() {
        let mut c = ctx(5);
        let count = |c: &Ctx| { let mut h = Home::default(); h.rebuild(c); h.cells.iter().filter(|p| matches!(p.item, ItemRef::Game(_))).count() };
        assert_eq!(count(&c), 2);
        c.folders[0].0.rule = Some(SmartRule::Favorites);
        assert_eq!(count(&c), 5);
    }
}
