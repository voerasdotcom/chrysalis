use crate::model::Found;
use anyhow::Result;
/// Ok(vec![]) when the store is not installed.
pub fn scan() -> Result<Vec<Found>> { Ok(vec![]) }
pub fn install_dir() -> Option<std::path::PathBuf> { None }
