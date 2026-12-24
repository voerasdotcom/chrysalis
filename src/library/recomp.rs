//! Fingerprints for native recompilations, decompilations and engine ports.
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// Clean title for display and scraping, e.g. "Ship of Harkinian".
    pub title: String,
    /// Title to search artwork for when the port itself has none, e.g. "The Legend of Zelda: Ocarina of Time".
    pub art_title: Option<String>,
    pub exe: PathBuf,
    /// 0..=100. Callers accept 60 and up.
    pub confidence: u8,
}

/// Look at one directory (not recursive beyond what a fingerprint needs).
pub fn identify(_dir: &Path) -> Option<Hit> { None }
/// Art title for a canonical port title.
pub fn art_title(_title: &str) -> Option<&'static str> { None }
