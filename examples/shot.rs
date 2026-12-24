//! Renders sample scenes to PNG and times them: `cargo run --release --example shot -- <dir>`
use chrysalis::gfx::{draw::*, icons::Icon, renderer::Renderer};
use image::{Rgb, RgbImage, Rgba, RgbaImage};
use std::{f32::consts::TAU, path::{Path, PathBuf}, sync::Arc, time::Instant};

const W: f32 = 1920.;
const H: f32 = 1080.;
const TEXT: Color = Color::rgb(0xF4F4F6);
const TEXT2: Color = Color::rgb(0xB9B9C2);
const CARD: Fill = Fill(Color::rgb(0x323234), Color::rgb(0x262628));
const ACCENT: Fill = Fill(Color::rgb(0x72DA8A), Color::rgb(0x00CFB9));

type Pic = Arc<PathBuf>;

/// Hills under a sky, with fine lines that show shimmer and bad filtering.
fn picture(dir: &Path, name: &str, w: u32, h: u32, seed: f32) -> Pic {
    let path = dir.join(name);
    let hue = |k: f32| 0.5 + 0.5 * (TAU * (seed * 0.37 + k)).cos();
    let img = RgbImage::from_fn(w, h, |x, y| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let mut c = [hue(0.) * (1. - v * 0.5), hue(0.33) * (1. - v * 0.4), hue(0.67) * 0.6 + 0.4 * (1. - v)];
        if (u - 0.7).hypot((v - 0.3) * h as f32 / w as f32) < 0.09 { c = [1., 0.95, 0.8] }
        for i in 0..4 {
            let i = i as f32;
            if v > 0.45 + i * 0.13 + 0.06 * (u * (7. + i * 3.) + seed + i * 2.).sin() {
                c = [hue(0.1 * i) * 0.7 / (i + 1.), hue(0.33 + 0.1 * i) * 0.8 / (i + 1.), hue(0.67) * 0.8 / (i + 1.)];
                if (x + y) % 24 < 3 { c = c.map(|v| v + 0.12) }
            }
        }
        Rgb(c.map(|v| (v * 255.) as u8))
    });
    img.save(&path).expect("write sample image");
    Arc::new(path)
}

/// Transparent, soft-edged logo.
fn logo(dir: &Path) -> Pic {
    let path = dir.join("logo.png");
    RgbaImage::from_fn(900, 300, |x, y| {
        let (u, v) = (x as f32 / 100., y as f32 / 100. - 1.5);
        let d = (0..4).map(|i| ((u - 1.5 - 2. * i as f32).hypot(v) - 0.9).abs() - 0.22).fold(9., f32::min);
        Rgba([255, 235, 180, ((0.5 - d * 100.).clamp(0., 1.) * 255.) as u8])
    }).save(&path).expect("write sample image");
    Arc::new(path)
}

fn glass(dl: &mut DrawList, r: Rect, radius: f32) {
    dl.push(Cmd::Glass { r, radius, fill: CARD, glass: Glass { blur: 6., refraction: 0.25, tint: 0.55, rim: 0.5, highlight: true },
        shadow: Some(Shadow { blur: 24., dy: 6., color: Color::BLACK.alpha(0.45) }) });
}
fn ring(dl: &mut DrawList, r: Rect, radius: f32) {
    dl.push(Cmd::Rect { r: r.inset(-6.), radius: radius + 6., fill: Color::CLEAR.into(), border: 6., border_fill: ACCENT,
        shadow: Some(Shadow { blur: 26., dy: 0., color: Color::rgb(0x35D6A4).alpha(0.55) }) });
}

fn home(back: &[Pic; 2], t: f32, tiles: &[Pic], logo: &Pic, cols: usize) -> DrawList {
    let mut dl = DrawList::default();
    dl.push(Cmd::Backdrop { from: Some(back[0].clone()), to: Some(back[1].clone()), t, gradient: Fill(Color::rgb(0x3A3A3C), Color::rgb(0x161617)), dim: 0.35 });
    dl.push(Cmd::Image { r: Rect::new(80., 110., 620., 200.), radius: 0., path: logo.clone(), fit: Fit::Contain, alpha: 1., yaw: 0. });
    dl.text(Rect::new(80., 310., 900., 70.), "The Long Way Home: Definitive Edition", 48., Weight::Bold, TEXT, Align::Left);
    dl.paragraph(Rect::new(80., 385., 820., 110.), "A quiet adventure about a lighthouse keeper who sets out to find the last boat on the lake. \
        Travel through four seasons, talk to the people you meet, and decide what to take with you when the ice finally breaks.\nSecond paragraph.", 24., TEXT2, 3);
    let gap = 18.;
    let w = (W - 160. - gap * (cols as f32 - 1.)) / cols as f32;
    let h = w * 1.35;
    dl.push(Cmd::PushClip(Rect::new(0., 500., W, 480.)));
    for (i, p) in tiles.iter().enumerate() {
        let r = Rect::new(80. + (i % cols) as f32 * (w + gap), 530. + (i / cols) as f32 * (h + gap), w, h);
        let sel = i == 1;
        let r = if sel { r.scaled(1.06) } else { r };
        dl.push(Cmd::Rect { r, radius: 22., fill: Color::rgb(0x3A3A3E).into(), border: 4., border_fill: Color::rgb(0x2A2A2C).into(),
            shadow: Some(Shadow { blur: 14., dy: 5., color: Color::BLACK.alpha(0.4) }) });
        dl.push(Cmd::Image { r: r.inset(4.), radius: 18., path: p.clone(), fit: Fit::Cover, alpha: 1., yaw: 0. });
        if sel { ring(&mut dl, r, 22.) }
        dl.rect(Rect::new(r.x + 10., r.y + 10., 34., 34.), 17., Color::BLACK.alpha(0.5));
        dl.icon(Rect::new(r.x + 15., r.y + 15., 24., 24.), Icon::Star, Color::rgb(0xFFD36B));
        dl.text(Rect::new(r.x + 8., r.y + r.h - 40., r.w - 16., 32.), format!("Game number {i} with a name"), 18., Weight::SemiBold, TEXT, Align::Center);
    }
    dl.push(Cmd::PopClip);
    glass(&mut dl, Rect::new(40., 24., 330., 64.), 32.);
    dl.icon(Rect::new(62., 40., 32., 32.), Icon::Wifi, TEXT);
    dl.icon(Rect::new(110., 40., 32., 32.), Icon::BatteryCharging, TEXT);
    dl.text(Rect::new(156., 24., 200., 64.), "87%  21:45", 26., Weight::SemiBold, TEXT, Align::Left);
    glass(&mut dl, Rect::new(460., 990., 1000., 68.), 34.);
    for (i, (k, l)) in [("A", "Play"), ("X", "Favourite"), ("Y", "Info"), ("LB", "Page")].into_iter().enumerate() {
        let x = 500. + i as f32 * 240.;
        dl.rect(Rect::new(x, 1007., 44., 34.), 17., TEXT2);
        dl.text(Rect::new(x, 1007., 44., 34.), k, 18., Weight::Bold, CARD.0, Align::Center);
        dl.text(Rect::new(x + 56., 990., 170., 68.), l, 24., Weight::Medium, TEXT, Align::Left);
    }
    dl
}

fn overlay(dl: &mut DrawList) {
    dl.rect(Rect::new(0., 0., W, H), 0., Color::BLACK.alpha(0.45));
    glass(dl, Rect::new(460., 190., 1000., 640.), 28.);
    dl.text(Rect::new(500., 220., 900., 60.), "Overlay over glass", 40., Weight::Bold, TEXT, Align::Left);
    let samples = ["Left, much too long for its box and so it ends in an ellipsis somewhere around here, not later", "Pokémon Žluťoučký kůň ÅÄÖ ß — “quotes” 1234567890",
        "ゼルダの伝説 ブレス オブ ザ ワイルド", "원신 · 原神 · Ведьмак 3 · 🎮⭐"];
    for (i, s) in samples.into_iter().enumerate() {
        let y = 310. + i as f32 * 84.;
        if i == 0 { dl.push(Cmd::Rect { r: Rect::new(490., y, 940., 72.), radius: 20., fill: TEXT.alpha(0.08).into(), border: 4., border_fill: ACCENT, shadow: None }) }
        dl.text(Rect::new(520., y, 880., 72.), s, 26., Weight::SemiBold, TEXT, [Align::Left, Align::Center, Align::Right, Align::Left][i]);
    }
    glass(dl, Rect::new(1180., 700., 420., 220.), 40.);
    dl.text(Rect::new(1180., 700., 420., 220.), "Pill on top", 30., Weight::Bold, TEXT, Align::Center);
}

fn cover_flow(back: &Pic, tiles: &[Pic]) -> DrawList {
    let mut dl = DrawList::default();
    dl.push(Cmd::Backdrop { from: None, to: Some(back.clone()), t: 1., gradient: CARD, dim: 0.6 });
    for d in [-4i32, 4, -3, 3, -2, 2, -1, 1, 0] {
        let k = d.signum() as f32;
        let r = Rect::new(960. - 210. + d as f32 * 190. + k * 130., 250., 420., 560.);
        dl.push(Cmd::Image { r, radius: 24., path: tiles[(d + 4) as usize].clone(), fit: Fit::Cover, alpha: 1., yaw: -k * 1.05 });
    }
    dl.text(Rect::new(460., 860., 1000., 70.), "Cover Flow", 44., Weight::Bold, TEXT, Align::Center);
    dl
}

const ICONS: [Icon; 46] = {
    use Icon::*;
    [Wifi, WifiOff, Bluetooth, Battery, BatteryCharging, Bell, BellOff, Sun, Volume, VolumeMute, Refresh, Power, Desktop, Settings, Search, Info,
        Trophy, Clock, Star, StarOutline, Play, Folder, Plus, Check, Close, ChevronLeft, ChevronRight, Dice, Camera, Chart, Gamepad, Handheld,
        Cartridge, Disc, Monitor, Chip, Bolt, Fan, Palette, Download, Edit, Trash, Lock, Warning, Memory, Layers]
};

fn icons() -> DrawList {
    let mut dl = DrawList::default();
    dl.rect(Rect::new(0., 0., W, H), 0., CARD);
    for (i, icon) in ICONS.into_iter().enumerate() {
        let (x, y) = (30. + (i % 10) as f32 * 188., 20. + (i / 10) as f32 * 210.);
        dl.icon(Rect::new(x, y, 110., 110.), icon, TEXT);
        dl.icon(Rect::new(x + 122., y + 8., 40., 40.), icon, ACCENT.0);
        dl.icon(Rect::new(x + 128., y + 68., 24., 24.), icon, TEXT2);
        dl.text(Rect::new(x, y + 118., 170., 40.), format!("{icon:?}"), 20., Weight::Medium, TEXT2, Align::Left);
    }
    dl
}

fn main() -> anyhow::Result<()> {
    let dir = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "target/shot".into()));
    let art = dir.join("art");
    std::fs::create_dir_all(&art)?;
    let back = [picture(&art, "back0.jpg", 2560, 1440, 1.), picture(&art, "back1.jpg", 1920, 1200, 4.2)];
    let tiles: Vec<Pic> = (0..60).map(|i| picture(&art, &format!("tile{i}.png"), 600, 900, i as f32 * 0.7)).collect();
    let logo = logo(&art);

    let t = Instant::now();
    let mut r = Renderer::headless(1920, 1080)?;
    println!("headless init: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now();
    r.render(&home(&back, 1., &tiles, &logo, 8))?;
    println!("first frame, images still loading: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);

    let mut over = home(&back, 1., &tiles[..16], &logo, 8);
    overlay(&mut over);
    for (name, dl) in [("home", home(&back, 1., &tiles[..24], &logo, 8)), ("fade", home(&back, 0.5, &tiles[..24], &logo, 8)), ("overlay", over),
        ("coverflow", cover_flow(&back[0], &tiles)), ("icons", icons())] {
        let t = Instant::now();
        r.read_rgba(&dl)?.save(dir.join(format!("{name}.png")))?;
        println!("{name}: {:.0} ms with loading and saving", t.elapsed().as_secs_f64() * 1e3);
    }

    // 60 tiles, all visible.
    let dense = home(&back, 1., &tiles, &logo, 20);
    r.read_rgba(&dense)?.save(dir.join("dense.png"))?;
    let (still, fading): (Vec<_>, Vec<_>) = (vec![dense], (0..100).map(|i| home(&back, i as f32 / 100., &tiles, &logo, 20)).collect());
    for (name, frames) in [("still", still), ("backdrop fading, blur redone", fading)] {
        for dl in &frames { r.read_rgba(dl)?; }
        let mut cpu = vec![];
        let wall = Instant::now();
        for i in 0..1000 {
            let t = Instant::now();
            r.render(&frames[i % frames.len()])?;
            cpu.push(t.elapsed().as_secs_f64() * 1e3);
        }
        r.read_rgba(&frames[0])?;
        let wall = wall.elapsed().as_secs_f64();
        cpu.sort_by(f64::total_cmp);
        println!("60 tiles, {name}: render() median {:.3} ms, p99 {:.3} ms; whole frame with GPU {:.3} ms", cpu[500], cpu[990], wall);
    }

    r.resize(1920, 1200);
    r.read_rgba(&home(&back, 1., &tiles[..16], &logo, 8))?.save(dir.join("16x10.png"))?;
    r.suspend();
    r.resume();
    r.resize(1280, 720);
    r.read_rgba(&cover_flow(&back[0], &tiles))?.save(dir.join("720p.png"))?;
    Ok(())
}
