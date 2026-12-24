//! Image textures: background decoding, mipmaps, LRU budget.
use super::draw::Fit;
use image::{DynamicImage, ImageReader, RgbaImage, imageops::FilterType};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc},
    time::Instant,
};

const BUDGET: usize = 256 << 20;
/// Bytes copied to the GPU per frame, so that a burst of arrivals does not cost a frame.
const UPLOAD: usize = 12 << 20;
const MAX_SIDE: u32 = 1920;
const FADE: f32 = 0.12;
const WORKERS: usize = 3;

struct Job { path: Arc<PathBuf>, w: f32, h: f32, fit: Fit }
/// Mip chain, premultiplied. `full` means a bigger request would not give more pixels.
struct Decoded { mips: Vec<RgbaImage>, full: bool }
type Done = (Arc<PathBuf>, Option<Decoded>);

#[derive(Default)]
struct Queue { jobs: VecDeque<Job>, closed: bool }
type Shared = (Mutex<Queue>, Condvar);
fn lock(s: &Shared) -> MutexGuard<'_, Queue> { s.0.lock().unwrap_or_else(PoisonError::into_inner) }

struct Texture { bind: wgpu::BindGroup, uid: u64, size: [f32; 2], bytes: usize, full: bool, born: Instant }
#[derive(Default)]
struct Entry { tex: Option<Texture>, failed: bool, inflight: bool, last: u64 }

pub enum Img { Pending, Failed, Ready { bind: wgpu::BindGroup, uid: u64, size: [f32; 2], alpha: f32 } }

pub struct Images {
    shared: Arc<Shared>,
    done: mpsc::Receiver<Done>,
    entries: HashMap<Arc<PathBuf>, Entry>,
    frame: u64,
    next_uid: u64,
    /// Something requested this frame is still loading or fading in.
    pub pending: bool,
    /// Skip the fade, for still captures.
    pub settle: bool,
}

/// Scale that makes `size` fit the box.
pub fn fit_scale(size: [f32; 2], w: f32, h: f32, fit: Fit) -> f32 {
    let (x, y) = (w / size[0].max(1.), h / size[1].max(1.));
    if fit == Fit::Cover { x.max(y) } else { x.min(y) }
}

fn decode(path: &Path, w: f32, h: f32, fit: Fit) -> anyhow::Result<Decoded> {
    let mut img = ImageReader::open(path)?.with_guessed_format()?.decode()?;
    let (iw, ih) = (img.width(), img.height());
    anyhow::ensure!(iw > 0 && ih > 0, "empty image");
    let cap = (MAX_SIDE as f32 / iw.max(ih) as f32).min(1.);
    let want = fit_scale([iw as f32, ih as f32], w, h, fit);
    let s = want.min(cap);
    let alpha = img.color().has_alpha();
    if alpha || s >= 1. {
        // Premultiply first, or transparent texels bleed into the edges when filtering.
        let mut px = img.into_rgba8();
        if alpha {
            for p in px.pixels_mut() {
                let a = p.0[3] as u16;
                for c in &mut p.0[..3] { *c = ((*c as u16 * a + 127) / 255) as u8 }
            }
        }
        img = px.into();
    }
    if s < 1. {
        let side = |v: u32| ((v as f32 * s).round() as u32).max(1);
        img = img.resize_exact(side(iw), side(ih), FilterType::CatmullRom);
    }
    let mut mips = vec![img.into_rgba8()];
    while let Some(m) = mips.last() && m.width().max(m.height()) > 8 {
        let (w, h) = ((m.width() / 2).max(1), (m.height() / 2).max(1));
        let half = DynamicImage::ImageRgba8(m.clone()).resize_exact(w, h, FilterType::Triangle);
        mips.push(half.into_rgba8());
    }
    Ok(Decoded { mips, full: want >= cap })
}

fn worker(shared: Arc<Shared>, tx: mpsc::Sender<Done>) {
    loop {
        let job = {
            let mut q = lock(&shared);
            loop {
                if q.closed { return }
                if let Some(j) = q.jobs.pop_front() { break j }
                q = shared.1.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let out = decode(&job.path, job.w, job.h, job.fit)
            .inspect_err(|e| log::warn!("image {}: {e}", job.path.display())).ok();
        if tx.send((job.path, out)).is_err() { return }
    }
}

/// Oldest entries to drop so that the total fits. Anything used in frame `now` stays.
fn evict<K: Clone>(items: impl Iterator<Item = (K, u64, usize)>, budget: usize, now: u64) -> Vec<K> {
    let mut v: Vec<_> = items.collect();
    let mut total: usize = v.iter().map(|i| i.2).sum();
    if total <= budget { return vec![] }
    v.sort_by_key(|i| i.1);
    v.into_iter().take_while(|i| i.1 < now).map_while(|i| {
        if total <= budget { return None }
        total -= i.2;
        Some(i.0)
    }).collect()
}

impl Images {
    pub fn new() -> anyhow::Result<Self> {
        let shared: Arc<Shared> = Default::default();
        let (tx, done) = mpsc::channel();
        for _ in 0..WORKERS {
            let (s, tx) = (shared.clone(), tx.clone());
            std::thread::Builder::new().name("image".into()).spawn(move || worker(s, tx))?;
        }
        Ok(Self { shared, done, entries: HashMap::new(), frame: 0, next_uid: 1, pending: false, settle: false })
    }

    /// Take finished images from the workers and upload them.
    pub fn begin(&mut self, dev: &wgpu::Device, queue: &wgpu::Queue, layout: &wgpu::BindGroupLayout) {
        self.frame += 1;
        self.pending = false;
        let (mut sent, mut arrived) = (0, false);
        while sent < UPLOAD && let Ok((path, out)) = self.done.try_recv() {
            // The entry is gone when the renderer was suspended in the meantime.
            let Some(e) = self.entries.get_mut(&path) else { continue };
            e.inflight = false;
            let Some(Decoded { mips, full }) = out else { e.failed = true; continue };
            let Some(size) = mips.first().map(|m| [m.width(), m.height()]) else { continue };
            let tex = dev.create_texture(&wgpu::TextureDescriptor {
                label: Some("image"),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: mips.len() as u32,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let mut bytes = 0;
            for (i, m) in mips.iter().enumerate() {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo { mip_level: i as u32, ..tex.as_image_copy() }, m,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(m.width() * 4), rows_per_image: None },
                    wgpu::Extent3d { width: m.width(), height: m.height(), depth_or_array_layers: 1 },
                );
                bytes += m.len();
            }
            sent += bytes;
            arrived = true;
            // A sharper version of something already visible does not fade again.
            let born = e.tex.as_ref().map_or_else(Instant::now, |t| t.born);
            let bind = super::renderer::bind_texture(dev, layout, &tex);
            e.tex = Some(Texture { bind, uid: self.next_uid, size: size.map(|v| v as f32), bytes, full, born });
            self.next_uid += 1;
        }
        self.pending |= sent >= UPLOAD;
        if arrived {
            let sizes = self.entries.iter().filter_map(|(k, e)| Some((k.clone(), e.last, e.tex.as_ref()?.bytes)));
            for k in evict(sizes, BUDGET, self.frame - 1) { self.entries.remove(&k); }
        }
    }

    /// Texture for `path`, big enough for a box of `w` x `h` physical pixels.
    pub fn get(&mut self, path: &Arc<PathBuf>, w: f32, h: f32, fit: Fit) -> Img {
        if !self.entries.contains_key(path) { self.entries.insert(path.clone(), Entry::default()); }
        let Some(e) = self.entries.get_mut(path) else { return Img::Pending };
        e.last = self.frame;
        if e.failed && e.tex.is_none() { return Img::Failed }
        let sharp = e.tex.as_ref().is_some_and(|t| t.full || fit_scale(t.size, w, h, fit) <= 1.02);
        if !sharp && !e.failed {
            self.pending = true;
            if !e.inflight {
                e.inflight = true;
                // Headroom, so that a tile growing when selected does not load again.
                lock(&self.shared).jobs.push_back(Job { path: path.clone(), w: w * 1.15, h: h * 1.15, fit });
                self.shared.1.notify_one();
            }
        }
        let Some(t) = &e.tex else { return Img::Pending };
        let alpha = if self.settle { 1. } else { (t.born.elapsed().as_secs_f32() / FADE).min(1.) };
        self.pending |= alpha < 1.;
        Img::Ready { bind: t.bind.clone(), uid: t.uid, size: t.size, alpha }
    }

    /// Forget queued work for images that were not asked for this frame, such as tiles scrolled past.
    pub fn end(&mut self) {
        let mut q = lock(&self.shared);
        q.jobs.retain(|j| {
            let Some(e) = self.entries.get_mut(&j.path) else { return false };
            if e.last != self.frame { e.inflight = false }
            e.inflight
        });
    }

    pub fn clear(&mut self) {
        lock(&self.shared).jobs.clear();
        self.entries.clear();
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        lock(&self.shared).closed = true;
        self.shared.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest_but_never_the_current_frame() {
        let items = [("a", 5, 40), ("b", 1, 40), ("c", 3, 40), ("d", 9, 40)];
        assert!(evict(items.into_iter(), 160, 9).is_empty());
        assert_eq!(evict(items.into_iter(), 100, 9), ["b", "c"]);
        assert_eq!(evict(items.into_iter(), 0, 9), ["b", "c", "a"]);
    }

    #[test]
    fn decodes_to_needed_size_with_mips() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.png");
        RgbaImage::from_pixel(400, 200, image::Rgba([200, 100, 0, 128])).save(&p).unwrap();
        let d = decode(&p, 100., 100., Fit::Cover).unwrap();
        assert_eq!((d.mips[0].dimensions(), d.full), ((200, 100), false));
        assert_eq!(d.mips[0].get_pixel(50, 50).0, [100, 50, 0, 128]);
        assert_eq!(decode(&p, 100., 100., Fit::Contain).unwrap().mips[0].dimensions(), (100, 50));
        let d = decode(&p, 900., 900., Fit::Cover).unwrap();
        assert_eq!((d.mips[0].dimensions(), d.full), ((400, 200), true));
        std::fs::write(&p, b"not an image").unwrap();
        assert!(decode(&p, 10., 10., Fit::Cover).is_err());
    }

    #[test]
    fn gif_shows_its_first_frame() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.gif");
        let mut enc = image::codecs::gif::GifEncoder::new(std::fs::File::create(&p).unwrap());
        for c in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            enc.encode_frame(image::Frame::new(RgbaImage::from_pixel(16, 16, image::Rgba(c)))).unwrap();
        }
        drop(enc);
        assert_eq!(decode(&p, 16., 16., Fit::Cover).unwrap().mips[0].get_pixel(8, 8).0, [255, 0, 0, 255]);
    }
}
