//! Text layout and the atlas that holds glyphs and icons.
//! Shaping and glyph rasterising are glyphon's; the quads go through the same batches as everything else,
//! because glyphon's own renderer cannot keep text in painter's order between other shapes without one renderer per run.
use super::{art, draw::{Align, Weight}, icons::Icon};
use glyphon::{Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent, Wrap,
    cosmic_text::{Align as TextAlign, Ellipsize, EllipsizeHeightLimit}, fontdb};
use std::{collections::HashMap, sync::{Arc, mpsc}};

pub const ATLAS: u32 = 2048;
pub const LINE: f32 = 1.35;
/// Frames a shaped run survives without being drawn.
const KEEP: u64 = 240;

/// Shelf packer with one pixel of space between cells.
struct Shelves { size: u32, shelves: Vec<(u32, u32, u32)>, bottom: u32 }
impl Shelves {
    fn new(size: u32) -> Self { Self { size, shelves: vec![], bottom: 0 } }
    fn alloc(&mut self, w: u32, h: u32) -> Option<[u32; 2]> {
        let (w, h) = (w + 1, h.div_ceil(8) * 8 + 1);
        if w > self.size { return None }
        let free = self.shelves.iter_mut().filter(|s| s.1 >= h && s.1 <= h + h / 2 && s.2 + w <= self.size).min_by_key(|s| s.1);
        if let Some(s) = free {
            s.2 += w;
            return Some([s.2 - w, s.0]);
        }
        if self.bottom + h > self.size { return None }
        self.shelves.push((self.bottom, h, w));
        self.bottom += h;
        Some([0, self.bottom - h])
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key { Glyph(CacheKey), Icon(Icon, u32) }

/// Atlas rectangle in pixels, plus the glyph's offset from its origin.
#[derive(Clone, Copy, Debug)]
pub struct Cell { pub uv: [f32; 4], pub offset: [f32; 2], pub color: bool }

/// The atlas ran out of space. It has been cleared; start the frame again.
#[derive(Debug)]
pub struct Full;

#[derive(Clone, PartialEq, Eq, Hash)]
struct RunKey { text: Arc<str>, size: u32, width: u32, lines: u32, weight: u16, align: u8 }
/// Glyph cells with their position relative to the box. Height is that of all lines.
struct Run { glyphs: Vec<([f32; 2], Cell)>, height: f32, last: u64 }

pub struct Text {
    pub texture: wgpu::Texture,
    shelves: Shelves,
    /// None: nothing to draw, such as a space.
    cells: HashMap<Key, Option<Cell>>,
    fonts: FontSystem,
    swash: SwashCache,
    buffer: Buffer,
    runs: HashMap<RunKey, Run>,
    frame: u64,
    system: System,
}

/// System fonts are only loaded once a character is missing from the bundled ones.
enum System { Unused, Loading(mpsc::Receiver<FontSystem>), Loaded }

fn bundled() -> [fontdb::Source; 3] {
    [&include_bytes!("../../assets/fonts/Poppins-Medium.ttf")[..], include_bytes!("../../assets/fonts/Poppins-SemiBold.ttf"),
        include_bytes!("../../assets/fonts/Poppins-Bold.ttf")].map(|b| fontdb::Source::Binary(Arc::new(b)))
}

/// Shape `text` for a box `width` wide. Returns glyph keys with positions, the height, and whether a glyph was missing.
fn shape(fonts: &mut FontSystem, buf: &mut Buffer, k: &RunKey) -> (Vec<(CacheKey, [f32; 2])>, f32, bool) {
    let size = k.size as f32 / 4.;
    let line = (size * LINE).round();
    let attrs = Attrs::new().family(Family::Name("Poppins")).weight(glyphon::Weight(k.weight));
    let align = match k.align { 0 => TextAlign::Left, 1 => TextAlign::Center, _ => TextAlign::Right };
    let flat;
    let text = if k.lines == 1 { flat = k.text.replace(['\n', '\r'], " "); &flat } else { &*k.text };
    let (mut out, mut used, mut missing) = (vec![], 0, false);
    let mut paragraphs = text.trim_end().lines().peekable();
    // The line limit applies to one paragraph at a time, so count across them here.
    while used < k.lines && let Some(p) = paragraphs.next() {
        let left = (k.lines - used) as usize;
        let mut lay = |p: &str| {
            buf.set_metrics_and_size(Metrics::new(size, line), Some(k.width as f32), None);
            buf.set_wrap(if k.lines == 1 { Wrap::None } else { Wrap::WordOrGlyph });
            buf.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(left)));
            buf.set_text(p, &attrs, Shaping::Advanced, Some(align));
            buf.shape_until_scroll(fonts, false);
            buf.layout_runs().count()
        };
        let mut n = lay(p);
        if n >= left && paragraphs.peek().is_some() && !p.ends_with('…') { n = lay(&format!("{p}…")) }
        for run in buf.layout_runs().take(left) {
            let y = (used as f32 * line + run.line_y).round();
            // The space a line was broken at can end up in front of an ellipsized line.
            let lead: f32 = run.glyphs.iter().take_while(|g| run.text.get(g.start..g.end).is_some_and(|t| t.trim().is_empty())).map(|g| g.w).sum();
            let shift = lead * match k.align { 0 => -1., 1 => -0.5, _ => 0. };
            for g in run.glyphs {
                let g = g.physical((shift, 0.), 1.);
                missing |= g.cache_key.glyph_id == 0;
                out.push((g.cache_key, [g.x as f32, g.y as f32 + y]));
            }
        }
        used += n.clamp(1, left) as u32;
    }
    (out, used as f32 * line, missing)
}

impl Text {
    pub fn new(dev: &wgpu::Device) -> Self {
        let mut db = fontdb::Database::new();
        for s in bundled() { db.load_font_source(s); }
        let texture = dev.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d { width: ATLAS, height: ATLAS, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        Self {
            texture, shelves: Shelves::new(ATLAS), cells: HashMap::new(),
            fonts: FontSystem::new_with_locale_and_db("en-US".into(), db),
            swash: SwashCache::new(), buffer: Buffer::new_empty(Metrics::new(16., 20.)),
            runs: HashMap::new(), frame: 0, system: System::Unused,
        }
    }

    pub fn loading_fonts(&self) -> bool { matches!(self.system, System::Loading(_)) }

    pub fn begin(&mut self) {
        self.frame += 1;
        if self.frame.is_multiple_of(KEEP) { self.runs.retain(|_, r| r.last + KEEP > self.frame) }
        if let System::Loading(rx) = &self.system {
            match rx.try_recv() {
                Ok(f) => {
                    self.fonts = f;
                    self.system = System::Loaded;
                    // Font ids belong to one database.
                    self.clear();
                }
                Err(mpsc::TryRecvError::Disconnected) => self.system = System::Loaded,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    fn clear(&mut self) {
        self.shelves = Shelves::new(ATLAS);
        self.cells.clear();
        self.runs.clear();
    }

    fn put(&mut self, queue: &wgpu::Queue, size: [u32; 2], offset: [f32; 2], color: bool, rgba: &[u8]) -> Result<Cell, Full> {
        let Some([x, y]) = self.shelves.alloc(size[0], size[1]) else { self.clear(); return Err(Full) };
        // One transparent row and column after the cell, as the atlas is reused without clearing the texture.
        let (w, h) = ((size[0] + 1).min(ATLAS - x), (size[1] + 1).min(ATLAS - y));
        let mut px = vec![0; (w * h * 4) as usize];
        for (d, s) in px.chunks_exact_mut(w as usize * 4).zip(rgba.chunks_exact(size[0] as usize * 4)) {
            let n = d.len().min(s.len());
            d[..n].copy_from_slice(&s[..n]);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x, y, z: 0 }, ..self.texture.as_image_copy() }, &px,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        Ok(Cell { uv: [x, y, size[0], size[1]].map(|v| v as f32), offset, color })
    }

    pub fn icon(&mut self, queue: &wgpu::Queue, icon: Icon, size: f32) -> Result<Cell, Full> {
        // Large icons come in steps, so that an animated size does not fill the atlas.
        let px = (size.ceil() as u32).clamp(1, 512);
        let px = if px > 64 { px.next_multiple_of(8) } else { px };
        let key = Key::Icon(icon, px);
        if let Some(Some(c)) = self.cells.get(&key) { return Ok(*c) }
        let rgba: Vec<u8> = art::raster(icon, px).into_iter().flat_map(|a| [a; 4]).collect();
        let cell = self.put(queue, [px, px], [0.; 2], false, &rgba)?;
        self.cells.insert(key, Some(cell));
        Ok(cell)
    }

    fn glyph(&mut self, queue: &wgpu::Queue, key: CacheKey) -> Result<Option<Cell>, Full> {
        if let Some(c) = self.cells.get(&Key::Glyph(key)) { return Ok(*c) }
        let cell = match self.swash.get_image_uncached(&mut self.fonts, key) {
            Some(img) if img.placement.width > 0 && img.placement.height > 0 && img.placement.width < 1024 && img.placement.height < 1024 => {
                let color = img.content == SwashContent::Color;
                let rgba: Vec<u8> = if color {
                    img.data.chunks_exact(4).flat_map(|p| [0, 1, 2, 3].map(|i| if i == 3 { p[3] } else { (p[i] as u16 * p[3] as u16 / 255) as u8 })).collect()
                } else {
                    img.data.iter().flat_map(|&a| [a; 4]).collect()
                };
                let p = img.placement;
                Some(self.put(queue, [p.width, p.height], [p.left as f32, -p.top as f32], color, &rgba)?)
            }
            _ => None,
        };
        self.cells.insert(Key::Glyph(key), cell);
        Ok(cell)
    }

    /// Lay out `text` with a font size and width in physical pixels, and call `f` with each glyph's position and cell.
    /// Positions are relative to the box; the height of all lines comes first.
    pub fn run(&mut self, queue: &wgpu::Queue, text: &Arc<str>, size: f32, width: f32, weight: Weight, align: Align, lines: u32,
        mut f: impl FnMut(f32, [f32; 2], Cell)) -> Result<(), Full> {
        let key = RunKey {
            text: text.clone(), size: (size * 4.).round().clamp(4., 2048.) as u32, width: width.round().max(1.) as u32, lines: lines.max(1),
            weight: match weight { Weight::Medium => 500, Weight::SemiBold => 600, Weight::Bold => 700 },
            align: align as u8,
        };
        if !self.runs.contains_key(&key) {
            let (shaped, height, missing) = shape(&mut self.fonts, &mut self.buffer, &key);
            if missing && matches!(self.system, System::Unused) { self.load_system_fonts() }
            let mut glyphs = Vec::with_capacity(shaped.len());
            for (k, p) in shaped {
                if let Some(c) = self.glyph(queue, k)? { glyphs.push(([p[0] + c.offset[0], p[1] + c.offset[1]], c)) }
            }
            self.runs.insert(key.clone(), Run { glyphs, height, last: 0 });
        }
        if let Some(r) = self.runs.get_mut(&key) {
            r.last = self.frame;
            for &(p, c) in &r.glyphs { f(r.height, p, c) }
        }
        Ok(())
    }

    fn load_system_fonts(&mut self) {
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("fonts".into()).spawn(move || { let _ = tx.send(FontSystem::new_with_fonts(bundled())); });
        self.system = if spawned.is_ok() { System::Loading(rx) } else { System::Loaded };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelves_do_not_overlap_and_report_full() {
        let mut s = Shelves::new(256);
        let mut got: Vec<[u32; 4]> = vec![];
        for i in 0.. {
            let (w, h) = (10 + i * 7 % 23, 8 + i * 5 % 31);
            let Some([x, y]) = s.alloc(w, h) else { break };
            assert!(x + w <= 256 && y + h <= 256);
            assert!(got.iter().all(|o| x >= o[0] + o[2] || o[0] >= x + w || y >= o[1] + o[3] || o[1] >= y + h));
            got.push([x, y, w, h]);
        }
        assert!(got.len() > 60, "{}", got.len());
        assert!(s.alloc(300, 4).is_none());
    }

    #[test]
    fn wraps_and_limits_lines() {
        let mut db = fontdb::Database::new();
        for s in bundled() { db.load_font_source(s); }
        let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        let mut buf = Buffer::new_empty(Metrics::new(16., 20.));
        let mut go = |text: &str, width, lines| {
            let k = RunKey { text: text.into(), size: 80, width, lines, weight: 500, align: 0 };
            let (g, h, missing) = shape(&mut fonts, &mut buf, &k);
            (g.len(), h / 27., g.iter().map(|g| g.1[0]).fold(0., f32::max), missing)
        };
        assert_eq!(go("Hi", 500, 1).1, 1.);
        let long = "The quick brown fox jumps over the lazy dog and keeps running";
        let (n, lines, right, _) = go(long, 200, 1);
        assert!(n < 25 && lines == 1. && right < 200., "{n} {lines} {right}");
        assert_eq!(go(long, 200, 2).1, 2.);
        assert_eq!(go("a\nb\nc\nd", 200, 3).1, 3.);
        // Cut between paragraphs: the last visible one gets an ellipsis.
        assert_eq!(go("a\nb\nc\nd", 200, 3).0, 4);
        assert_eq!(go("two\nlines", 500, 1).1, 1.);
        assert!(go("ゼルダ", 500, 1).3);
        let k = RunKey { text: long.into(), size: 80, width: 200, lines: 2, weight: 500, align: 0 };
        let glyphs = shape(&mut fonts, &mut buf, &k).0;
        let below: Vec<_> = glyphs.iter().filter(|g| g.1[1] > 27.).map(|g| g.1[0]).collect();
        assert!(below.contains(&0.) && below.iter().any(|x| *x < 0.), "the space hangs out on the left: {below:?}");
    }
}
