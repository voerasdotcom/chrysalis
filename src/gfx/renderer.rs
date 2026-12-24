//! Draws a DrawList with wgpu.
//!
//! Every shape is one instance of one pipeline, so painter's order is the instance order and a batch only ends where the
//! texture or the clip changes. Glass needs what is behind it: the commands before it are drawn a second time into a
//! half-size target, which is blurred and kept until those commands change.
use super::{draw::*, images::{Images, Img, fit_scale}, text::{ATLAS, Full, LINE, Text}};
use anyhow::{Context, Result};
use std::{ops::Range, sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}}};
use winit::window::Window;

const W: f32 = 1920.;
const H: f32 = 1080.;
/// Distance of the viewer for `yaw`, in logical pixels.
const VIEW: f32 = 1400.;
/// Uniform slots are this far apart: one for the screen, one for each capture.
const SLOT: u64 = 256;
const CAPTURES: usize = 2;
const MAX_LEVELS: usize = 5;

pub struct FrameInfo { pub images_pending: bool }

/// The GPU went away and could not be brought back. Rendering again tries once more.
#[derive(Debug)]
pub struct DeviceLost;
impl std::fmt::Display for DeviceLost {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("graphics device lost") }
}
impl std::error::Error for DeviceLost {}

/// Matches `Inst` in ui.wgsl. Positions are in physical pixels of the output.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Inst {
    rect: [f32; 4], uv: [f32; 4],
    radius: f32, border: f32, blur: f32, dy: f32,
    q: [f32; 4],
    fill: [[u8; 4]; 2], border_fill: [[u8; 4]; 2], shadow: [u8; 4],
    kind: u32,
}
const RECT: u32 = 0;
const GLYPH: u32 = 1;
const IMAGE: u32 = 2;
const GLASS: u32 = 3;

fn rgba(c: Color) -> [u8; 4] { c.0.map(|v| (v.clamp(0., 1.) * 255.).round() as u8) }

/// `tex` 0 means that any texture will do.
struct Batch { tex: u64, bind: Option<wgpu::BindGroup>, clip: [u32; 4], range: Range<u32> }

#[derive(Default)]
struct Frame { insts: Vec<Inst>, batches: Vec<Batch>, clip: [u32; 4], split: bool }
impl Frame {
    fn push(&mut self, i: Inst, tex: Option<(u64, wgpu::BindGroup)>) { let (id, bind) = tex.unzip(); self.add(i, id.unwrap_or(0), bind) }
    fn add(&mut self, i: Inst, tex: u64, bind: Option<wgpu::BindGroup>) {
        let n = self.insts.len() as u32;
        self.insts.push(i);
        if !self.split && let Some(b) = self.batches.last_mut() && b.clip == self.clip && (tex == 0 || b.tex == 0 || b.tex == tex) {
            if b.tex == 0 { (b.tex, b.bind) = (tex, bind) }
            b.range.end = n + 1;
            return;
        }
        self.split = false;
        self.batches.push(Batch { tex, bind, clip: self.clip, range: n..n + 1 });
    }
    /// Does a quad with this much around it touch the clip?
    fn visible(&self, r: [f32; 4], margin: f32) -> bool {
        let c = self.clip.map(|v| v as f32);
        r[2] > 0. && r[3] > 0. && c[2] > c[0] && c[3] > c[1]
            && r[0] - margin < c[2] && r[0] + r[2] + margin > c[0] && r[1] - margin < c[3] && r[1] + r[3] + margin > c[1]
    }
    /// Identity of everything drawn so far.
    fn hash(&self, seed: u64) -> u64 {
        let mix = |h: u64, w: u64| (h.rotate_left(5) ^ w).wrapping_mul(0x517c_c1b7_2722_0a95);
        let words = bytemuck::cast_slice::<Inst, u32>(&self.insts);
        let h = words.chunks(2).fold(seed, |h, w| mix(h, w.iter().fold(0, |a, &x| a << 32 | x as u64)));
        self.batches.iter().fold(h, |h, b| b.clip.iter().fold(mix(h, b.tex ^ (b.range.end as u64) << 40), |h, &c| mix(h, c as u64)))
    }
}

/// Uniform scale and offset that centre the canvas on a surface.
fn fit(w: u32, h: u32) -> (f32, f32, f32) {
    let s = (w as f32 / W).min(h as f32 / H);
    (s, ((w as f32 - W * s) / 2.).floor(), ((h as f32 - H * s) / 2.).floor())
}

/// Part of an image that shows when it covers a box: origin and size in 0..1.
fn cover_uv(size: [f32; 2], w: f32, h: f32, zoom: f32) -> [f32; 4] {
    let s = fit_scale(size, w, h, Fit::Cover) * zoom;
    let (u, v) = (w / (size[0] * s), h / (size[1] * s));
    [(1. - u) / 2., (1. - v) / 2., u, v]
}

fn covers_canvas(r: &Rect) -> bool { r.x <= 0. && r.y <= 0. && r.x + r.w >= W && r.y + r.h >= H }

/// Commands whose Glass needs a fresh capture: the first one, and the first after the topmost full-screen layer.
fn captures(cmds: &[Cmd]) -> [Option<usize>; CAPTURES] {
    let glass = |c: &Cmd| matches!(c, Cmd::Glass { .. });
    let Some(first) = cmds.iter().position(glass) else { return [None; 2] };
    let Some(last) = cmds.iter().rposition(glass) else { return [Some(first), None] };
    let layer = cmds[first..last].iter().rposition(|c| matches!(c, Cmd::Rect { r, fill, .. } if covers_canvas(r) && fill.0.0[3].max(fill.1.0[3]) > 0.));
    let second = layer.and_then(|l| cmds[first + l..].iter().position(glass).map(|g| first + l + g));
    [Some(first), second]
}

/// Number of halvings and the sample spread for a blur setting of 0 to 10. No halvings means no blur.
fn blur_steps(blur: f32, scale: f32) -> (usize, f32) {
    let x = blur * scale * 3.;
    if x < 1. { return (0, 1.) }
    let n = (x.log2().floor() as usize).clamp(1, MAX_LEVELS);
    (n, (x / (1 << n) as f32).min(2.))
}

pub(super) fn bind_texture(dev: &wgpu::Device, layout: &wgpu::BindGroupLayout, tex: &wgpu::Texture) -> wgpu::BindGroup {
    dev.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None, layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tex.create_view(&Default::default())) }],
    })
}

fn target_texture(dev: &wgpu::Device, w: u32, h: u32, format: wgpu::TextureFormat, extra: wgpu::TextureUsages) -> wgpu::Texture {
    dev.create_texture(&wgpu::TextureDescriptor {
        label: Some("target"),
        size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | extra, view_formats: &[],
    })
}

/// Blur chain of one capture. Level 0 holds the capture and then the result.
struct Blurred { levels: Vec<(wgpu::TextureView, wgpu::BindGroup)>, size: [u32; 2], hash: u64 }

enum Target { Surface(wgpu::Surface<'static>), Offscreen(wgpu::Texture) }

struct Pipelines { quad: wgpu::RenderPipeline, down: wgpu::RenderPipeline, up: wgpu::RenderPipeline }

pub struct Renderer {
    window: Option<Arc<Window>>,
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    dev: wgpu::Device,
    queue: wgpu::Queue,
    lost: Arc<AtomicBool>,
    failures: u32,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    /// None while suspended, and until the next frame after that.
    target: Option<Target>,
    configured: bool,
    suspended: bool,
    pipes: Pipelines,
    tex_layout: wgpu::BindGroupLayout,
    globals: wgpu::Buffer,
    base: wgpu::BindGroup,
    blank: wgpu::BindGroup,
    insts: wgpu::Buffer,
    glass: [Option<Blurred>; CAPTURES],
    frame: Frame,
    /// For each capture: index in `glass`, instances before it, halvings, and the hash of what it shows.
    plan: Vec<(usize, u32, usize, u64)>,
    images: Images,
    text: Text,
}

fn instance_buffer(dev: &wgpu::Device, n: usize) -> wgpu::Buffer {
    dev.create_buffer(&wgpu::BufferDescriptor {
        label: Some("instances"), size: (n * size_of::<Inst>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
    })
}

impl Renderer {
    pub fn for_window(window: Arc<Window>) -> Result<Self> {
        let s = window.inner_size();
        Self::new(Some(window), [s.width, s.height])
    }

    pub fn headless(width: u32, height: u32) -> Result<Self> { Self::new(None, [width, height]) }

    fn new(window: Option<Arc<Window>>, size: [u32; 2]) -> Result<Self> {
        let start = std::time::Instant::now();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: if cfg!(windows) { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = window.as_ref().map(|w| instance.create_surface(w.clone())).transpose().context("creating the surface")?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower, compatible_surface: surface.as_ref(), ..Default::default()
        })).context("no usable graphics adapter")?;
        // Blending happens on sRGB values, so the target must not convert.
        let format = match &surface {
            None => wgpu::TextureFormat::Rgba8Unorm,
            Some(s) => {
                let caps = s.get_capabilities(&adapter);
                [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm].into_iter().find(|f| caps.formats.contains(f))
                    .context("the display has no 8-bit format")?
            }
        };
        let (dev, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            memory_hints: wgpu::MemoryHints::MemoryUsage, ..Default::default()
        })).context("opening the graphics device")?;
        let device = start.elapsed();
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        dev.set_device_lost_callback(move |why, msg| {
            if why != wgpu::DeviceLostReason::Destroyed { log::error!("graphics device lost: {msg}") }
            flag.store(true, Relaxed);
        });
        let flag = lost.clone();
        let reported = std::sync::atomic::AtomicU32::new(0);
        dev.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            // A broken state fails again on every frame, which would fill the disk.
            if reported.fetch_add(1, Relaxed) < 20 { log::error!("graphics: {e}") }
            // Starting over is the only way to give memory back in bulk.
            if matches!(e, wgpu::Error::OutOfMemory { .. }) { flag.store(true, Relaxed) }
        }));

        let scope = dev.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = dev.create_shader_module(wgpu::include_wgsl!("ui.wgsl"));
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding, visibility: wgpu::ShaderStages::FRAGMENT, count: None,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        };
        let base_layout = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, count: None,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: wgpu::BufferSize::new(16) },
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, count: None, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                },
                texture_entry(2),
            ],
        });
        let tex_layout = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[texture_entry(0)] });
        let layout = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None, bind_group_layouts: &[Some(&base_layout), Some(&tex_layout)], immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
            4 => Unorm8x4, 5 => Unorm8x4, 6 => Unorm8x4, 7 => Unorm8x4, 8 => Unorm8x4, 9 => Uint32];
        let quads = [Some(wgpu::VertexBufferLayout { array_stride: size_of::<Inst>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &attributes })];
        let pipeline = |vs, fs, strip: bool| dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(fs), layout: Some(&layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some(vs), compilation_options: Default::default(), buffers: if strip { &quads } else { &[] } },
            primitive: wgpu::PrimitiveState {
                topology: if strip { wgpu::PrimitiveTopology::TriangleStrip } else { wgpu::PrimitiveTopology::TriangleList }, ..Default::default()
            },
            depth_stencil: None, multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader, entry_point: Some(fs), compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format, blend: strip.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None, cache: None,
        });
        let pipes = Pipelines { quad: pipeline("vs", "fs", true), down: pipeline("vs_full", "fs_down", false), up: pipeline("vs_full", "fs_up", false) };
        if let Some(e) = pollster::block_on(scope.pop()) { return Err(anyhow::Error::from(e).context("compiling the shaders")) }
        log::info!("graphics: {}, device {device:.0?}, shaders {:.0?}", adapter.get_info().name, start.elapsed() - device);

        let text = Text::new(&dev);
        let globals = dev.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"), size: SLOT * (1 + CAPTURES as u64), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        let linear = wgpu::FilterMode::Linear;
        let sampler = dev.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: linear, min_filter: linear, mipmap_filter: wgpu::MipmapFilterMode::Linear, anisotropy_clamp: 4, ..Default::default()
        });
        let base = dev.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None, layout: &base_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &globals, offset: 0, size: wgpu::BufferSize::new(16) }) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&text.texture.create_view(&Default::default())) },
            ],
        });
        let blank = bind_texture(&dev, &tex_layout, &target_texture(&dev, 1, 1, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::TEXTURE_BINDING));
        Ok(Self {
            insts: instance_buffer(&dev, 4096), images: Images::new()?, target: surface.map(Target::Surface),
            window, instance, adapter, dev, queue, lost, failures: 0, format, size, configured: false, suspended: false,
            pipes, tex_layout, globals, base, blank, glass: [None, None], frame: Frame::default(), plan: vec![], text,
        })
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        if self.size == [w, h] { return }
        self.size = [w, h];
        self.configured = false;
        self.glass = [None, None];
        if self.window.is_none() { self.target = None }
    }

    /// A game is running: give back everything that is not needed to come back quickly.
    pub fn suspend(&mut self) {
        self.suspended = true;
        self.images.clear();
        self.glass = [None, None];
        self.target = None;
        // These hold references to image textures.
        self.frame.batches.clear();
        if let Err(e) = self.dev.poll(wgpu::PollType::wait_indefinitely()) { log::warn!("suspend: {e}") }
    }

    pub fn resume(&mut self) { self.suspended = false }

    pub fn render(&mut self, dl: &DrawList) -> Result<FrameInfo> {
        if self.suspended || self.size.contains(&0) { return Ok(FrameInfo { images_pending: false }) }
        if self.lost.load(Relaxed) { self.rebuild()? }
        let pending = self.build(dl);
        let (view, shown) = match self.acquire()? {
            Acquired::Frame(v, s) => (v, s),
            Acquired::Skip { retry } => return Ok(FrameInfo { images_pending: retry }),
        };
        self.encode(&view, None);
        if let Some(s) = shown {
            if let Some(w) = &self.window { w.pre_present_notify() }
            self.queue.present(s);
        }
        Ok(FrameInfo { images_pending: pending })
    }

    /// Draws offscreen and reads the result back. Waits until every image and font has loaded.
    pub fn read_rgba(&mut self, dl: &DrawList) -> Result<image::RgbaImage> {
        let [w, h] = self.size;
        anyhow::ensure!(w > 0 && h > 0, "empty target");
        self.images.settle = true;
        while self.build(dl) { std::thread::sleep(std::time::Duration::from_millis(2)) }
        self.images.settle = false;
        let tex = target_texture(&self.dev, w, h, self.format, wgpu::TextureUsages::COPY_SRC);
        let stride = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buf = self.dev.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: stride as u64 * h as u64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        self.encode(&tex.create_view(&Default::default()), Some((&tex, &buf, stride)));
        buf.map_async(wgpu::MapMode::Read, .., |_| {});
        self.dev.poll(wgpu::PollType::wait_indefinitely())?;
        let data = buf.get_mapped_range(..)?;
        let mut px: Vec<u8> = data.chunks_exact(stride as usize).flat_map(|r| r[..w as usize * 4].iter().copied()).collect();
        if self.format == wgpu::TextureFormat::Bgra8Unorm { px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2)) }
        image::RgbaImage::from_raw(w, h, px).context("size mismatch")
    }

    /// New device and everything on it, for the same window.
    fn rebuild(&mut self) -> Result<()> {
        let window = self.window.clone().ok_or(DeviceLost)?;
        // A window can only have one swapchain, so the old one has to go first.
        self.target = None;
        self.frame.batches.clear();
        let _ = self.dev.poll(wgpu::PollType::wait_indefinitely());
        let new = Self::new(Some(window), self.size).map_err(|e| { log::error!("graphics: {e:#}"); DeviceLost })?;
        *self = Self { failures: self.failures, ..new };
        Ok(())
    }

    fn acquire(&mut self) -> Result<Acquired> {
        let [w, h] = self.size;
        for _ in 0..3 {
            let target = match self.target.take() {
                Some(t) => t,
                None => {
                    self.configured = false;
                    match &self.window {
                        Some(win) => match self.instance.create_surface(win.clone()) {
                            Ok(s) => Target::Surface(s),
                            Err(e) => { log::warn!("surface: {e}"); continue }
                        },
                        None => Target::Offscreen(target_texture(&self.dev, w, h, self.format, wgpu::TextureUsages::empty())),
                    }
                }
            };
            let surface = match self.target.insert(target) {
                Target::Offscreen(t) => return Ok(Acquired::Frame(t.create_view(&Default::default()), None)),
                Target::Surface(s) => s,
            };
            if !self.configured {
                let caps = surface.get_capabilities(&self.adapter);
                let mailbox = caps.present_modes.contains(&wgpu::PresentMode::Mailbox);
                surface.configure(&self.dev, &wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT, format: self.format, color_space: Default::default(), width: w, height: h,
                    present_mode: if mailbox { wgpu::PresentMode::Mailbox } else { wgpu::PresentMode::Fifo },
                    desired_maximum_frame_latency: 1, alpha_mode: wgpu::CompositeAlphaMode::Auto, view_formats: vec![],
                });
                self.configured = true;
            }
            use wgpu::CurrentSurfaceTexture as T;
            match surface.get_current_texture() {
                T::Success(t) => { self.failures = 0; return Ok(Acquired::Frame(t.texture.create_view(&Default::default()), Some(t))) }
                T::Suboptimal(t) => {
                    // Good enough for this frame; configure again before the next one.
                    self.configured = false;
                    return Ok(Acquired::Frame(t.texture.create_view(&Default::default()), Some(t)));
                }
                T::Timeout => return Ok(Acquired::Skip { retry: true }),
                T::Occluded => return Ok(Acquired::Skip { retry: false }),
                T::Outdated | T::Validation => self.configured = false,
                T::Lost => self.target = None,
            }
        }
        // The surface keeps failing: replace the device on the next frame, a few times at most.
        self.failures += 1;
        self.lost.store(true, Relaxed);
        if self.failures > 3 { self.failures = 0; return Err(DeviceLost.into()) }
        Ok(Acquired::Skip { retry: true })
    }

    /// Turn the draw list into instances and batches. Returns whether something is still loading or fading in.
    fn build(&mut self, dl: &DrawList) -> bool {
        self.images.begin(&self.dev, &self.queue, &self.tex_layout);
        self.text.begin();
        // The second attempt starts with an empty atlas.
        if self.list(dl).is_err() && self.list(dl).is_err() { log::warn!("too many different glyphs in one frame") }
        self.images.end();
        self.images.pending || self.text.loading_fonts()
    }

    /// Blur chain `k`, sized for the current surface.
    fn blurred(&mut self, k: usize, halvings: usize) -> wgpu::BindGroup {
        let size = if halvings == 0 { self.size } else { self.size.map(|v| v.div_ceil(2)) };
        if self.glass[k].as_ref().is_none_or(|b| b.size != size) {
            let levels = (0..=MAX_LEVELS).map(|i| {
                let t = target_texture(&self.dev, size[0] >> i, size[1] >> i, self.format, wgpu::TextureUsages::TEXTURE_BINDING);
                (t.create_view(&Default::default()), bind_texture(&self.dev, &self.tex_layout, &t))
            }).collect();
            self.glass[k] = Some(Blurred { levels, size, hash: 0 });
        }
        self.glass[k].as_ref().and_then(|b| b.levels.first()).map_or_else(|| self.blank.clone(), |l| l.1.clone())
    }

    fn list(&mut self, dl: &DrawList) -> Result<(), Full> {
        let [sw, sh] = self.size;
        let (s, ox, oy) = fit(sw, sh);
        let screen = [0., 0., sw as f32, sh as f32];
        let map = |r: &Rect| [r.x * s + ox, r.y * s + oy, r.w * s, r.h * s];
        let full = [0, 0, sw, sh];
        self.frame.insts.clear();
        self.frame.batches.clear();
        (self.frame.clip, self.frame.split) = (full, false);
        self.plan.clear();
        let mut clips = vec![];
        let captures = captures(&dl.cmds);
        let mut behind: Option<(u64, wgpu::BindGroup)> = None;
        let shade = |i: &mut Inst, sh: &Option<Shadow>| if let Some(sh) = sh {
            (i.shadow, i.blur, i.dy) = (rgba(sh.color), (sh.blur * s).max(0.01), sh.dy * s);
        };

        for (n, cmd) in dl.cmds.iter().enumerate() {
            match cmd {
                Cmd::Backdrop { from, to, t, gradient, dim } => {
                    let k = 1. - dim.clamp(0., 1.);
                    let dimmed = |c: Color| Color([c.0[0] * k, c.0[1] * k, c.0[2] * k, 1.]);
                    self.frame.push(Inst { rect: screen, fill: [rgba(dimmed(gradient.0)), rgba(dimmed(gradient.1))], ..Default::default() }, None);
                    let t = t.clamp(0., 1.);
                    // One slow zoom out over both halves of an image's life: 1.06 to 1.03 as `to`, then to 1.0 as `from`.
                    let mut get = |p: &Option<Arc<std::path::PathBuf>>| p.as_ref().map(|p| self.images.get(p, screen[2] * 1.06, screen[3] * 1.06, Fit::Cover));
                    let to = get(to);
                    let gone = match &to { Some(Img::Ready { alpha, .. }) => t * alpha >= 1., Some(Img::Pending) => false, _ => t >= 1. };
                    let from = if gone { None } else { get(from) };
                    let from_alpha = if matches!(to, None | Some(Img::Failed)) { 1. - t } else { 1. };
                    for (img, a, zoom) in [(from, from_alpha, 1.03 - 0.03 * t), (to, t, 1.06 - 0.03 * t)] {
                        if let Some(Img::Ready { bind, uid, size, alpha }) = img && a * alpha > 0. {
                            let fill = [rgba(Color([k, k, k, a * alpha])); 2];
                            self.frame.push(Inst { rect: screen, uv: cover_uv(size, screen[2], screen[3], zoom), fill, kind: IMAGE, ..Default::default() }, Some((uid, bind)));
                        }
                    }
                }
                Cmd::Rect { r, radius, fill, border, border_fill, shadow } => {
                    let plain = *radius <= 0. && *border <= 0. && shadow.is_none();
                    let mut i = Inst {
                        rect: if plain && covers_canvas(r) { screen } else { map(r) }, radius: radius * s, border: border * s,
                        fill: [rgba(fill.0), rgba(fill.1)], border_fill: [rgba(border_fill.0), rgba(border_fill.1)], kind: RECT, ..Default::default()
                    };
                    shade(&mut i, shadow);
                    if self.frame.visible(i.rect, i.blur + i.dy.abs() + 1.) { self.frame.push(i, None) }
                }
                Cmd::Glass { r, radius, fill, glass, shadow } => {
                    if let Some(k) = captures.iter().position(|c| *c == Some(n)) {
                        let (halvings, spread) = blur_steps(glass.blur, s);
                        behind = Some((u64::MAX - k as u64, self.blurred(k, halvings)));
                        // The capture must not depend on batches that already use its texture.
                        self.frame.split = true;
                        // The second capture shows glass made from the first one.
                        let seed = self.plan.last().map_or(0, |p| p.3);
                        let hash = self.frame.hash(seed ^ ((spread.to_bits() as u64) << 8 | halvings as u64));
                        self.plan.push((k, self.frame.insts.len() as u32, halvings, hash));
                        let shrink = if halvings == 0 { 1. } else { 0.5 };
                        let globals = [sw as f32 * shrink, sh as f32 * shrink, shrink, spread];
                        self.queue.write_buffer(&self.globals, SLOT * (k as u64 + 1), bytemuck::bytes_of(&globals));
                    }
                    let mut i = Inst {
                        rect: map(r), radius: radius * s, fill: [rgba(fill.0), rgba(fill.1)], kind: GLASS,
                        uv: [(radius.min(40.) * s).max(1.), 2. * s, 0., 0.],
                        q: [glass.refraction * 70. * s, glass.tint, glass.rim, glass.highlight as u32 as f32], ..Default::default()
                    };
                    shade(&mut i, shadow);
                    if self.frame.visible(i.rect, i.blur + i.dy.abs() + 1.) { self.frame.push(i, behind.clone()) }
                }
                Cmd::Image { r, radius, path, fit, alpha, yaw } => {
                    let mut b = map(r);
                    // Load a little ahead of what scrolls in.
                    let near = b[2] > 0. && b[3] > 0. && b[0] < screen[2] * 1.25 && b[0] + b[2] > screen[2] * -0.25 && b[1] < screen[3] * 1.25 && b[1] + b[3] > screen[3] * -0.25;
                    if !near { continue }
                    let Img::Ready { bind, uid, size, alpha: fade } = self.images.get(path, b[2], b[3], *fit) else { continue };
                    let mut uv = [0., 0., 1., 1.];
                    match fit {
                        Fit::Cover => uv = cover_uv(size, b[2], b[3], 1.),
                        Fit::Contain => {
                            let k = fit_scale(size, b[2], b[3], Fit::Contain);
                            let (w, h) = (size[0] * k, size[1] * k);
                            b = [b[0] + (b[2] - w) / 2., b[1] + (b[3] - h) / 2., w, h];
                        }
                    }
                    let (sin, cos) = yaw.sin_cos();
                    let margin = if sin == 0. { 1. } else { b[2].max(b[3]) };
                    if !self.frame.visible(b, margin) || alpha * fade <= 0. { continue }
                    let i = Inst { rect: b, uv, radius: radius * s, fill: [rgba(Color::WHITE.alpha(alpha * fade)); 2], q: [sin, cos, VIEW * s, 0.], kind: IMAGE, ..Default::default() };
                    self.frame.push(i, Some((uid, bind)));
                }
                Cmd::Icon { r, icon, color } => {
                    let b = map(r);
                    if !self.frame.visible(b, 1.) { continue }
                    let size = b[2].min(b[3]);
                    let c = self.text.icon(&self.queue, *icon, size)?;
                    // Pixel for pixel when the atlas has this exact size.
                    let side = if c.uv[2] == size.ceil() { c.uv[2] } else { size };
                    let at = [b[0] + (b[2] - side) / 2., b[1] + (b[3] - side) / 2.];
                    let at = if side == c.uv[2] { at.map(f32::round) } else { at };
                    self.frame.push(Inst { rect: [at[0], at[1], side, side], uv: c.uv.map(|v| v / ATLAS as f32), fill: [rgba(*color); 2], kind: GLYPH, ..Default::default() }, None);
                }
                Cmd::Text { r, text, size, weight, color, align, lines } => {
                    let b = map(r);
                    let px = size * s;
                    if text.is_empty() || !self.frame.visible(b, px) { continue }
                    let single = *lines <= 1;
                    let fitting = (b[3] / (px * LINE).round().max(1.) + 0.01) as u32;
                    let lines = if single { 1 } else { (*lines).min(fitting).max(1) };
                    let frame = &mut self.frame;
                    let fill = [rgba(*color); 2];
                    self.text.run(&self.queue, text, px, b[2], *weight, *align, lines, |height, p, c| {
                        let top = if single { b[1] + (b[3] - height) / 2. } else { b[1] };
                        let rect = [b[0].round() + p[0], top.round() + p[1], c.uv[2], c.uv[3]];
                        if frame.visible(rect, 0.) {
                            frame.push(Inst { rect, uv: c.uv.map(|v| v / ATLAS as f32), fill, q: [c.color as u32 as f32, 0., 0., 0.], kind: GLYPH, ..Default::default() }, None);
                        }
                    })?;
                }
                Cmd::PushClip(r) => {
                    let old = self.frame.clip;
                    clips.push(old);
                    let b = map(r);
                    self.frame.clip = [
                        (b[0].round().max(0.) as u32).max(old[0]), (b[1].round().max(0.) as u32).max(old[1]),
                        ((b[0] + b[2]).round().max(0.) as u32).min(old[2]), ((b[1] + b[3]).round().max(0.) as u32).min(old[3]),
                    ];
                }
                Cmd::PopClip => self.frame.clip = clips.pop().unwrap_or(full),
            }
        }
        Ok(())
    }

    fn draw(&self, enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, slot: usize, upto: u32) {
        let halved = slot > 0 && self.glass[slot - 1].as_ref().is_some_and(|b| b.size != self.size);
        let mut pass = begin(enc, view);
        pass.set_pipeline(&self.pipes.quad);
        pass.set_bind_group(0, &self.base, &[(SLOT * slot as u64) as u32]);
        pass.set_bind_group(1, &self.blank, &[]);
        pass.set_vertex_buffer(0, self.insts.slice(..));
        for b in &self.frame.batches {
            if b.range.start >= upto { break }
            let mut c = b.clip;
            if halved { c = [c[0] / 2, c[1] / 2, c[2].div_ceil(2), c[3].div_ceil(2)] }
            pass.set_scissor_rect(c[0], c[1], c[2] - c[0], c[3] - c[1]);
            if let Some(t) = &b.bind { pass.set_bind_group(1, t, &[]) }
            pass.draw(0..4, b.range.start..b.range.end.min(upto));
        }
    }

    fn encode(&mut self, view: &wgpu::TextureView, read: Option<(&wgpu::Texture, &wgpu::Buffer, u32)>) {
        let n = self.frame.insts.len();
        if (n * size_of::<Inst>()) as u64 > self.insts.size() { self.insts = instance_buffer(&self.dev, n.next_power_of_two()) }
        self.queue.write_buffer(&self.insts, 0, bytemuck::cast_slice(&self.frame.insts));
        let globals = [self.size[0] as f32, self.size[1] as f32, 1., 0.];
        self.queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));

        let mut enc = self.dev.create_command_encoder(&Default::default());
        for &(k, upto, halvings, hash) in &self.plan {
            let Some(b) = self.glass[k].as_ref().filter(|b| b.hash != hash) else { continue };
            self.draw(&mut enc, &b.levels[0].0, k + 1, upto);
            let steps = (0..halvings).map(|i| (i, i + 1, &self.pipes.down)).chain((0..halvings).rev().map(|i| (i + 1, i, &self.pipes.up)));
            for (src, dst, pipe) in steps {
                let mut pass = begin(&mut enc, &b.levels[dst].0);
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, &self.base, &[(SLOT * (k as u64 + 1)) as u32]);
                pass.set_bind_group(1, &b.levels[src].1, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.draw(&mut enc, view, 0, n as u32);
        if let Some((tex, buf, stride)) = read {
            enc.copy_texture_to_buffer(tex.as_image_copy(), wgpu::TexelCopyBufferInfo {
                buffer: buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            }, tex.size());
        }
        self.queue.submit([enc.finish()]);
        for &(k, .., hash) in &self.plan { if let Some(b) = &mut self.glass[k] { b.hash = hash } }
    }
}

enum Acquired { Frame(wgpu::TextureView, Option<wgpu::SurfaceTexture>), Skip { retry: bool } }

fn begin<'e>(enc: &'e mut wgpu::CommandEncoder, view: &wgpu::TextureView) -> wgpu::RenderPass<'e> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view, depth_slice: None, resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glass(r: Rect) -> Cmd {
        Cmd::Glass { r, radius: 0., fill: Color::WHITE.into(), glass: Glass { blur: 5., refraction: 0., tint: 0., rim: 0., highlight: false }, shadow: None }
    }

    #[test]
    fn fits_the_canvas_to_any_surface() {
        assert_eq!(fit(1920, 1080), (1., 0., 0.));
        assert_eq!(fit(1920, 1200), (1., 0., 60.));
        assert_eq!(fit(1280, 720).0, 2. / 3.);
        assert_eq!(fit(2560, 1080), (1., 320., 0.));
    }

    #[test]
    fn cover_crops_the_longer_side() {
        assert_eq!(cover_uv([200., 100.], 50., 50., 1.), [0.25, 0., 0.5, 1.]);
        assert_eq!(cover_uv([100., 200.], 50., 50., 1.), [0., 0.25, 1., 0.5]);
        assert_eq!(cover_uv([100., 100.], 50., 50., 2.), [0.25, 0.25, 0.5, 0.5]);
        assert_eq!(fit_scale([200., 100.], 50., 50., Fit::Contain), 0.25);
    }

    #[test]
    fn batches_keep_order_and_end_only_at_texture_or_clip() {
        let mut f = Frame { clip: [0, 0, 9, 9], ..Default::default() };
        let add = |f: &mut Frame, tex| f.add(Inst::default(), tex, None);
        for t in [0, 0, 7, 0, 7, 8, 0] { add(&mut f, t) }
        let got = |f: &Frame| f.batches.iter().map(|b| (b.tex, b.range.clone())).collect::<Vec<_>>();
        assert_eq!(got(&f), [(7, 0..5), (8, 5..7)]);
        f.clip = [0, 0, 5, 5];
        add(&mut f, 0);
        f.split = true;
        add(&mut f, 0);
        assert_eq!(got(&f)[2..], [(0, 7..8), (0, 8..9)]);
        let h = f.hash(0);
        assert_eq!(h, f.hash(0));
        f.insts[3].rect[0] = 1.;
        assert_ne!(h, f.hash(0));
    }

    #[test]
    fn recaptures_after_the_topmost_full_layer_only() {
        let mut dl = DrawList::default();
        let small = Rect::new(10., 10., 50., 50.);
        dl.rect(Rect::new(0., 0., W, H), 0., Color::BLACK);
        assert_eq!(captures(&dl.cmds), [None, None]);
        dl.push(glass(small));
        dl.rect(small, 0., Color::BLACK);
        dl.push(glass(small));
        assert_eq!(captures(&dl.cmds), [Some(1), None]);
        for _ in 0..2 {
            dl.rect(Rect::new(0., 0., W, H), 0., Color::BLACK.alpha(0.5));
            dl.push(glass(small));
            dl.push(glass(small));
        }
        assert_eq!(captures(&dl.cmds), [Some(1), Some(8)]);
    }

    #[test]
    fn blur_grows_without_jumps() {
        assert_eq!(blur_steps(0., 1.).0, 0);
        let radius = |b: f32| { let (n, s) = blur_steps(b, 1.); (1 << n) as f32 * s };
        for i in 4..100 {
            let (a, b) = (radius(i as f32 / 10.), radius((i + 1) as f32 / 10.));
            assert!(b >= a && b - a < 0.6, "{i}: {a} {b}");
        }
        assert!(blur_steps(10., 2.).0 <= MAX_LEVELS);
    }

    /// Needs a display, so it only runs on request: `cargo test --lib window -- --ignored`
    #[test]
    #[ignore]
    #[cfg(target_os = "linux")]
    #[allow(deprecated)]
    fn window_survives_resize_suspend_and_device_loss() {
        use winit::platform::x11::EventLoopBuilderExtX11;
        let el = winit::event_loop::EventLoop::builder().with_x11().with_any_thread(true).build().unwrap();
        let win = Arc::new(el.create_window(Window::default_attributes().with_visible(false).with_inner_size(winit::dpi::PhysicalSize::new(960, 540))).unwrap());
        let mut r = Renderer::for_window(win).unwrap();
        let mut dl = DrawList::default();
        dl.rect(Rect::new(0., 0., W, H), 0., Color::WHITE);
        dl.push(glass(Rect::new(10., 10., 500., 500.)));
        dl.text(Rect::new(10., 10., 500., 50.), "Hello", 30., Weight::Bold, Color::BLACK, Align::Left);
        let shows = |r: &mut Renderer| {
            r.render(&dl).unwrap();
            assert!(r.configured && r.failures == 0 && !r.lost.load(Relaxed));
        };
        for _ in 0..5 { shows(&mut r) }
        r.resize(800, 600);
        shows(&mut r);
        r.suspend();
        assert!(r.target.is_none() && !r.render(&DrawList::default()).unwrap().images_pending);
        r.resume();
        shows(&mut r);
        r.dev.destroy();
        r.lost.store(true, Relaxed);
        for _ in 0..5 { shows(&mut r) }
    }
}
