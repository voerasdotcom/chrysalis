//! Draws a DrawList with wgpu.
use super::draw::DrawList;
pub struct Renderer;
pub struct FrameInfo { pub images_pending: bool }
impl Renderer {
    pub fn for_window(_w: std::sync::Arc<winit::window::Window>) -> anyhow::Result<Self> { Ok(Self) }
    pub fn headless(_w: u32, _h: u32) -> anyhow::Result<Self> { Ok(Self) }
    pub fn resize(&mut self, _w: u32, _h: u32) {}
    pub fn render(&mut self, _dl: &DrawList) -> anyhow::Result<FrameInfo> { Ok(FrameInfo { images_pending: false }) }
    pub fn read_rgba(&mut self, _dl: &DrawList) -> anyhow::Result<image::RgbaImage> { anyhow::bail!("stub") }
    pub fn suspend(&mut self) {}
    pub fn resume(&mut self) {}
}
