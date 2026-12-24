//! UI sounds and background music. Silent when there is no output device.
use crate::{config::Config, theme::Theme, ui::Sfx};
pub struct Audio;
impl Audio {
    pub fn new() -> Self { Self }
    pub fn configure(&mut self, _theme: &Theme, _cfg: &Config) {}
    pub fn play(&mut self, _s: Sfx) {}
    /// Called when a game starts or the window is hidden. Releases the device.
    pub fn suspend(&mut self) {}
    pub fn resume(&mut self) {}
}
impl Default for Audio { fn default() -> Self { Self::new() } }
