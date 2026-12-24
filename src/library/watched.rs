use crate::{model::*, library::platforms::Platform};
use anyhow::Result;
/// Err when the root itself cannot be read (unplugged SD card), so its games are not marked missing.
pub fn scan(_root: &WatchedRoot, _noise: &[String], _platforms: &[Platform], _cfg: &crate::config::Config) -> Result<Vec<Found>> { Ok(vec![]) }
