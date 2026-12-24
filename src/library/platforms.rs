//! Platform YAML in Cocoon's schema (KansoMirai/CocoonFE, tools/platforms.py) with Windows players:
//! `exe:` + `args:` instead of `app:` + intents. Upstream files load too; their Android players are skipped.
use crate::config::Config;
use crate::model::LaunchSpec;
use anyhow::Result;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Player { pub id: String, pub name: String, /// Key into Config::emulators
    pub emulator: String, pub args: Vec<String>, pub files: Vec<String> }

#[derive(Clone, Debug, PartialEq)]
pub struct Platform {
    pub id: String, pub name: String, pub folders: Vec<String>, pub ignore: Vec<String>,
    pub icon: Option<String>, pub color: String,
    pub screenscraper: Option<u32>, pub igdb: Option<u32>,
    pub players: Vec<Player>,
}

/// Built-ins first, then every *.yaml in `user_dir`, which override by id. Bad files are reported, not fatal.
pub fn load(_user_dir: &Path) -> (Vec<Platform>, Vec<String>) { (vec![], vec![]) }
/// Preferred player whose emulator path is configured and which accepts the file.
pub fn launch_for(_p: &Platform, _rom: &Path, _cfg: &Config) -> Result<LaunchSpec> { anyhow::bail!("No emulator configured") }
pub fn find_emulators() -> std::collections::BTreeMap<String, std::path::PathBuf> { Default::default() }
