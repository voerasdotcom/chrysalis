//! Everything that touches the OS. Callers never see `cfg(windows)`: on other hosts each function
//! returns `unsupported()` or an empty reading, so the app still runs for development.
//! None of these may be called from the UI thread except `pad::poll`.
pub mod desktop;
pub mod hardware;
pub mod launch;
pub mod optimize;
pub mod pad;
pub mod rice;
pub mod secret;
pub mod status;

/// What the user knows it as.
pub const TRASH: &str = if cfg!(windows) { "Recycle Bin" } else { "trash" };

pub fn unsupported<T>() -> anyhow::Result<T> { Err(anyhow::anyhow!("Not available on this system")) }
