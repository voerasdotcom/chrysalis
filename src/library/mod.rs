//! Finding games. Scanners return `Found`; nothing here writes to the database.
use crate::{config::Config, model::*};
use std::path::PathBuf;

pub mod epic;
pub mod gog;
pub mod noise;
pub mod platforms;
pub mod recomp;
pub mod shots;
pub mod smart;
pub mod steam;
pub mod watched;
pub mod xbox;

#[derive(Default, Debug)]
pub struct Scan {
    pub found: Vec<Found>,
    /// Sources that finished without error. See `Db::upsert_scan`.
    pub scanned: Vec<Source>,
    /// Watched roots that were reachable.
    pub under: Vec<PathBuf>,
    /// Shown to the user, one line each.
    pub errors: Vec<String>,
}

pub fn scan_all(_cfg: &Config, _roots: &[WatchedRoot], _platforms: &[platforms::Platform], _progress: &mut dyn FnMut(&str)) -> Scan { Scan::default() }
