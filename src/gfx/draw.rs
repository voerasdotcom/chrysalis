//! Draw list: the only thing the UI produces and the only thing the renderer consumes.
//! Units are logical pixels on a 1920x1080 canvas; the renderer scales to the surface.
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self { Self { x, y, w, h } }
    pub fn inset(self, d: f32) -> Self { Self::new(self.x + d, self.y + d, self.w - 2. * d, self.h - 2. * d) }
    pub fn center(self) -> (f32, f32) { (self.x + self.w / 2., self.y + self.h / 2.) }
    /// Scale around the centre.
    pub fn scaled(self, s: f32) -> Self {
        let (cx, cy) = self.center();
        Self::new(cx - self.w * s / 2., cy - self.h * s / 2., self.w * s, self.h * s)
    }
    pub fn offset(self, dx: f32, dy: f32) -> Self { Self::new(self.x + dx, self.y + dy, self.w, self.h) }
    pub fn intersects(self, o: Self) -> bool { self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h }
}

/// Straight-alpha sRGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub [f32; 4]);

impl Color {
    pub const WHITE: Self = Self([1.; 4]);
    pub const BLACK: Self = Self([0., 0., 0., 1.]);
    pub const CLEAR: Self = Self([0.; 4]);
    pub const fn rgb(v: u32) -> Self {
        Self([((v >> 16) & 255) as f32 / 255., ((v >> 8) & 255) as f32 / 255., (v & 255) as f32 / 255., 1.])
    }
    pub const fn alpha(self, a: f32) -> Self { Self([self.0[0], self.0[1], self.0[2], self.0[3] * a]) }
    /// #RRGGBB or #AARRGGBB, as in theme.json.
    pub fn parse(s: &str) -> Option<Self> {
        let h = s.strip_prefix('#')?;
        if !h.is_ascii() { return None; }
        let v = u32::from_str_radix(h, 16).ok()?;
        match h.len() {
            6 => Some(Self::rgb(v)),
            8 => Some(Self::rgb(v & 0xFF_FFFF).alpha((v >> 24) as f32 / 255.)),
            _ => None,
        }
    }
    pub fn lerp(self, o: Self, t: f32) -> Self { Self(std::array::from_fn(|i| self.0[i] + (o.0[i] - self.0[i]) * t)) }
}

/// Vertical gradient, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill(pub Color, pub Color);
impl From<Color> for Fill { fn from(c: Color) -> Self { Self(c, c) } }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow { pub blur: f32, pub dy: f32, pub color: Color }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit { Cover, Contain }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align { Left, Center, Right }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight { Medium, SemiBold, Bold }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass { pub blur: f32, pub refraction: f32, pub tint: f32, pub rim: f32, pub highlight: bool }

#[derive(Clone, Debug)]
pub enum Cmd {
    /// Full-screen wallpaper crossfade. `t` runs 0 (from) to 1 (to). Always first when present.
    Backdrop { from: Option<Arc<PathBuf>>, to: Option<Arc<PathBuf>>, t: f32, gradient: Fill, dim: f32 },
    Rect { r: Rect, radius: f32, fill: Fill, border: f32, border_fill: Fill, shadow: Option<Shadow> },
    /// Frosted panel: samples everything drawn before the first Glass of the frame.
    Glass { r: Rect, radius: f32, fill: Fill, glass: Glass, shadow: Option<Shadow> },
    /// Nothing is drawn while the image is still loading, so draw a placeholder underneath.
    /// `yaw` in radians rotates around the vertical axis with perspective (Cover Flow).
    Image { r: Rect, radius: f32, path: Arc<PathBuf>, fit: Fit, alpha: f32, yaw: f32 },
    Icon { r: Rect, icon: super::icons::Icon, color: Color },
    /// `r` bounds wrapping and clipping; overflow ends in an ellipsis. Text is vertically centred when `lines` is 1.
    Text { r: Rect, text: Arc<str>, size: f32, weight: Weight, color: Color, align: Align, lines: u32 },
    PushClip(Rect),
    PopClip,
}

#[derive(Default, Debug)]
pub struct DrawList { pub cmds: Vec<Cmd> }

impl DrawList {
    pub fn push(&mut self, c: Cmd) { self.cmds.push(c) }
    pub fn rect(&mut self, r: Rect, radius: f32, fill: impl Into<Fill>) {
        self.push(Cmd::Rect { r, radius, fill: fill.into(), border: 0., border_fill: Color::CLEAR.into(), shadow: None })
    }
    pub fn image(&mut self, r: Rect, radius: f32, path: &std::path::Path, fit: Fit) {
        self.push(Cmd::Image { r, radius, path: Arc::new(path.to_owned()), fit, alpha: 1., yaw: 0. })
    }
    pub fn icon(&mut self, r: Rect, icon: super::icons::Icon, color: Color) { self.push(Cmd::Icon { r, icon, color }) }
    pub fn text(&mut self, r: Rect, text: impl Into<Arc<str>>, size: f32, weight: Weight, color: Color, align: Align) {
        self.push(Cmd::Text { r, text: text.into(), size, weight, color, align, lines: 1 })
    }
    pub fn paragraph(&mut self, r: Rect, text: impl Into<Arc<str>>, size: f32, color: Color, lines: u32) {
        self.push(Cmd::Text { r, text: text.into(), size, weight: Weight::Medium, color, align: Align::Left, lines })
    }
}
