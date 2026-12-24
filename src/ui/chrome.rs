//! Status bar, controller hints, toasts, and the status panel (Quick Settings).
use super::{kit::*, settings::Settings, *};
use crate::{gfx::{draw::*, icons::Icon}, sys::status::{Radio, Set}};

const BLUE: Color = Color::rgb(0x4DA3FF);
const GREEN: Color = Color::rgb(0x35C98B);
const AMBER: Color = Color::rgb(0xFFB020);
const RED: Color = Color::rgb(0xFF4D5E);

pub(super) fn clock_text(t: chrono::NaiveTime, h24: bool) -> String {
    t.format(if h24 { "%H:%M" } else { "%-I:%M %p" }).to_string()
}

fn battery_color(pct: u8) -> Color { match pct { 0..10 => RED, 10..25 => AMBER, _ => GREEN } }

/// Top bar pills. `alpha` fades them out in fullscreen views.
pub fn status_bar(dl: &mut DrawList, ctx: &Ctx, alpha: f32) {
    if alpha <= 0.01 { return }
    let s = &ctx.status;
    let text = ctx.theme.text.alpha(alpha);
    // (icon, colour, label beside it)
    let mut items: Vec<(Option<Icon>, Color, String)> = vec![];
    if let Some((label, p)) = &ctx.busy {
        let mut l: String = label.chars().take(24).collect();
        if let Some(p) = p { l = format!("{l} {:.0}%", p.clamp(0., 1.) * 100.) }
        items.push((Some(Icon::Refresh), AMBER, l));
    }
    let radio = |r: Radio, on: Icon, off: Icon| match r {
        Radio::Absent => None,
        Radio::Off => Some((Some(off), ctx.theme.text2, String::new())),
        Radio::On | Radio::Connected => Some((Some(on), BLUE, String::new())),
    };
    items.extend(radio(s.wifi, Icon::Wifi, Icon::WifiOff));
    items.extend(radio(s.bluetooth, Icon::Bluetooth, Icon::Bluetooth));
    if let Some(p) = s.battery_pct {
        items.push((Some(if s.charging { Icon::BatteryCharging } else { Icon::Battery }), battery_color(p), format!("{p}%")));
    }
    items.push((None, text, clock_text(chrono::Local::now().time(), ctx.cfg.clock_24h)));

    let width = |i: &(Option<Icon>, Color, String)| {
        i.0.map_or(0., |_| if i.2.is_empty() { 36. } else { 44. }) + if i.2.is_empty() { 0. } else { text_w(&i.2, BODY) + 8. }
    };
    let w: f32 = 20. + 72. + items.iter().map(|i| width(i) + 18.).sum::<f32>() + 6.;
    let r = Rect::new(W - 20. - w, 20. - (1. - alpha) * 100., w, 72.);
    panel(dl, ctx, r, 26.);
    let cy = r.y + r.h / 2.;
    let mut x = r.x + 20.;
    x += keycap(dl, ctx, x, cy, Button::View) + 18.;
    for item in &items {
        let mut tx = x;
        if let Some(i) = item.0 { dl.icon(Rect::new(tx, cy - 18., 36., 36.), i, item.1.alpha(alpha)); tx += 44. }
        if !item.2.is_empty() { dl.text(Rect::new(tx, r.y, text_w(&item.2, BODY) + 8., r.h), item.2.as_str(), BODY, Weight::SemiBold, text, Align::Left) }
        x += width(item) + 18.;
    }
}

pub fn hints(dl: &mut DrawList, ctx: &Ctx, h: &[(Button, String)], alpha: f32) {
    if alpha <= 0.01 || h.is_empty() { return }
    let cap = |b: Button| match b { Button::A | Button::B | Button::X | Button::Y => 34., Button::Lb | Button::Rb | Button::Lt | Button::Rt => 46.,
        Button::Start | Button::View => 72., Button::Dpad => 85. };
    let w: f32 = 20. + h.iter().map(|(b, l)| cap(*b) + 10. + text_w(l, SMALL) + 24.).sum::<f32>();
    let r = Rect::new(W - 20. - w, H - 84. + (1. - alpha) * 100., w, 64.);
    panel(dl, ctx, r, 24.);
    let mut x = r.x + 20.;
    for (b, l) in h {
        x += keycap(dl, ctx, x, r.y + 32., *b) + 10.;
        let tw = text_w(l, SMALL);
        dl.text(Rect::new(x, r.y, tw + 8., r.h), l.as_str(), SMALL, Weight::SemiBold, ctx.theme.text.alpha(alpha), Align::Left);
        x += tw + 24.;
    }
}

pub fn toasts(dl: &mut DrawList, ctx: &Ctx, t: &[Toast]) {
    let mut y = H - 180.;
    for toast in t.iter().rev().filter(|t| t.until > ctx.t).take(4) {
        let w = (text_w(&toast.text, SMALL) + 110.).min(1400.);
        let r = Rect::new((W - w) / 2., y, w, 68.);
        panel(dl, ctx, r, 34.);
        let (icon, color) = if toast.error { (Icon::Warning, ctx.theme.warning) } else { (Icon::Check, ctx.theme.success) };
        if toast.error { dl.push(Cmd::Rect { r, radius: 34., fill: Color::CLEAR.into(), border: 3., border_fill: color.into(), shadow: None }) }
        dl.icon(Rect::new(r.x + 24., r.y + 17., 34., 34.), icon, color);
        dl.text(Rect::new(r.x + 72., r.y, r.w - 96., r.h), toast.text.as_str(), SMALL, Weight::SemiBold, ctx.theme.text, Align::Left);
        y -= 80.;
    }
}

#[derive(Clone, Copy)]
enum Quick { Wifi, Bluetooth, Dnd, Volume, Brightness, Refresh, Settings }

/// Next entry of `options` from `cur`, `step` places away, wrapping.
pub(super) fn cycle<T: PartialEq + Copy>(options: &[T], cur: Option<T>, step: i32) -> Option<T> {
    let i = cur.and_then(|c| options.iter().position(|o| *o == c));
    let n = options.len() as i32;
    if n == 0 { return None }
    options.get(match i { Some(i) => (i as i32 + step).rem_euclid(n), None => 0 } as usize).copied()
}

/// Step the refresh rate and show it until the next status reading replaces it.
pub(super) fn step_refresh(ctx: &mut Ctx, step: i32) {
    if let Some(hz) = cycle(&ctx.status.refresh_options, ctx.status.refresh_hz, step) {
        ctx.status.refresh_hz = Some(hz);
        ctx.send(AppCmd::SetStatus(Set::Refresh(hz)));
    }
}

/// Overlay opened with View from Home.
#[derive(Default)]
pub struct QuickSettings { list: List, slide: f32 }

impl QuickSettings {
    fn rows(ctx: &Ctx) -> Vec<(Row, Quick)> {
        let s = &ctx.status;
        let on = |r: Radio| matches!(r, Radio::On | Radio::Connected);
        let mut v = vec![];
        if s.wifi != Radio::Absent { v.push((Row::new("Wi-Fi", Value::Toggle(on(s.wifi))).icon(Icon::Wifi), Quick::Wifi)) }
        if s.bluetooth != Radio::Absent { v.push((Row::new("Bluetooth", Value::Toggle(on(s.bluetooth))).icon(Icon::Bluetooth), Quick::Bluetooth)) }
        if ctx.windows { v.push((match s.dnd {
            Some(d) => Row::new("Do Not Disturb", Value::Toggle(d)).icon(Icon::BellOff),
            None => Row::new("Do Not Disturb", Value::Chevron).detail("Open Windows notification settings").icon(Icon::BellOff),
        }, Quick::Dnd)) }
        if let Some(x) = s.volume {
            let icon = if s.muted { Icon::VolumeMute } else { Icon::Volume };
            v.push((Row::new("Volume", Value::Slider(x, format!("{:.0}%", x * 100.))).icon(icon), Quick::Volume));
        }
        if let Some(b) = s.brightness { v.push((Row::new("Brightness", Value::Slider(b as f32 / 100., format!("{b}%"))).icon(Icon::Sun), Quick::Brightness)) }
        if !s.refresh_options.is_empty() {
            let hz = s.refresh_hz.map_or("Unknown".into(), |h| format!("{h} Hz"));
            v.push((Row::new("Refresh rate", Value::Choice(hz)).icon(Icon::Monitor), Quick::Refresh));
        }
        v.push((Row::new("Settings", Value::Chevron).icon(Icon::Settings), Quick::Settings));
        v
    }

    fn change(q: Quick, step: i32, ctx: &mut Ctx) -> Nav {
        let flip = |r: Radio| !matches!(r, Radio::On | Radio::Connected);
        let radio = |on| if on { Radio::On } else { Radio::Off };
        match q {
            Quick::Wifi => { let v = flip(ctx.status.wifi); ctx.status.wifi = radio(v); ctx.send(AppCmd::SetStatus(Set::Wifi(v))) }
            Quick::Bluetooth => { let v = flip(ctx.status.bluetooth); ctx.status.bluetooth = radio(v); ctx.send(AppCmd::SetStatus(Set::Bluetooth(v))) }
            Quick::Dnd => match ctx.status.dnd {
                Some(d) => { ctx.status.dnd = Some(!d); ctx.send(AppCmd::SetStatus(Set::Dnd(!d))) }
                None => ctx.send(AppCmd::OpenUri("ms-settings:notifications".into())),
            },
            Quick::Volume => if step != 0 && let Some(v) = ctx.status.volume {
                let v = ((v * 20.).round() + step as f32).clamp(0., 20.) / 20.;
                ctx.status.volume = Some(v);
                ctx.send(AppCmd::SetStatus(Set::Volume(v)));
            },
            Quick::Brightness => if step != 0 && let Some(b) = ctx.status.brightness {
                let b = (b as i32 + 5 * step).clamp(0, 100) as u8;
                ctx.status.brightness = Some(b);
                ctx.send(AppCmd::SetStatus(Set::Brightness(b)));
            },
            Quick::Refresh => step_refresh(ctx, if step == 0 { 1 } else { step }),
            Quick::Settings => if step == 0 { return Nav::Replace(Box::new(Settings::default())) },
        }
        Nav::Stay
    }
}

impl Screen for QuickSettings {
    fn handle(&mut self, a: Action, ctx: &mut Ctx) -> Nav {
        if matches!(a, Action::B | Action::View) { ctx.sfx(Sfx::Back); return Nav::Pop }
        let (rows, keys): (Vec<_>, Vec<_>) = Self::rows(ctx).into_iter().unzip();
        let (i, step) = match self.list.handle(&a, &rows, ctx) {
            ListEvent::None => return Nav::Stay,
            ListEvent::Activate(i) => (i, 0),
            ListEvent::Adjust(i, s) => (i, s),
        };
        keys.get(i).map_or(Nav::Stay, |k| Self::change(*k, step, ctx))
    }
    fn draw(&mut self, dl: &mut DrawList, ctx: &Ctx) -> bool {
        let moving = approach(&mut self.slide, 1., 14., ctx.dt);
        let r = Rect::new(W - 820. * self.slide, 20., 800., H - 130.);
        dl.rect(SCREEN, 0., Color::BLACK.alpha(0.35 * self.slide));
        panel(dl, ctx, r, RADIUS);
        dl.text(Rect::new(r.x + 40., r.y + 20., r.w - 80., 60.), "Quick Settings", TITLE, Weight::SemiBold, ctx.theme.accent.1, Align::Left);
        let rows: Vec<Row> = Self::rows(ctx).into_iter().map(|x| x.0).collect();
        self.list.draw(dl, ctx, Rect::new(r.x + 20., r.y + 100., r.w - 40., r.h - 120.), &rows) | moving
    }
    fn hints(&self, _: &Ctx) -> Vec<(Button, String)> { vec![(Button::A, "Select".into()), (Button::B, "Close".into())] }
    fn overlay(&self) -> bool { true }
}
