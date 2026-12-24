//! Metadata and artwork. Source priority and wanted art kinds come from Config.
use crate::{config::Config, db::Db, model::*};
use std::path::Path;

pub struct Job<'a> {
    pub games: Vec<Game>,
    pub force: bool,
    pub cfg: &'a Config,
    /// Looks up an API key: steamgriddb, screenscraper_user, screenscraper_pass, igdb_id, igdb_secret.
    pub key: &'a dyn Fn(&str) -> Option<String>,
    /// Images are cached under <cache>/<game id>/.
    pub cache: &'a Path,
}

/// Blocks; run on a worker. One source failing never stops the others. Returns user-facing errors.
pub fn run(_job: &Job, _db: &Db, _progress: &mut dyn FnMut(&str, f32), _cancel: &std::sync::atomic::AtomicBool) -> Vec<String> { vec![] }
