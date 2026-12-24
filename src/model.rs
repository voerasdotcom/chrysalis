//! Types shared by every layer. No I/O here.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub type GameId = i64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source { Steam, Xbox, Epic, Gog, Rom, Port, Local }

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Steam => "steam", Self::Xbox => "xbox", Self::Epic => "epic", Self::Gog => "gog",
            Self::Rom => "rom", Self::Port => "port", Self::Local => "local",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [Self::Steam, Self::Xbox, Self::Epic, Self::Gog, Self::Rom, Self::Port, Self::Local]
            .into_iter().find(|v| v.as_str() == s)
    }
}

/// How to start a game and how to recognise its process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaunchSpec {
    pub target: LaunchTarget,
    #[serde(default)] pub args: Vec<String>,
    #[serde(default)] pub cwd: Option<PathBuf>,
    /// Script paths run before and after the game. Set only by the user, never by a scan.
    #[serde(default)] pub pre: Option<PathBuf>,
    #[serde(default)] pub post: Option<PathBuf>,
    /// Processes whose image lives under this directory count as the game (launcher-wrapped titles).
    #[serde(default)] pub track_dir: Option<PathBuf>,
    /// Extra environment variables.
    #[serde(default)] pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaunchTarget {
    Exe(PathBuf),
    /// steam://, com.epicgames.launcher://, or a .url/.lnk file handed to the shell
    Shell(String),
    /// Packaged app user model id
    Aumid(String),
}

/// What a scanner emits; `db::upsert_scan` merges it.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub source: Source,
    pub source_key: String,
    pub title: String,
    pub platform: String,
    pub launch: LaunchSpec,
    pub install_dir: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct Game {
    pub id: GameId,
    pub source: Source,
    pub source_key: String,
    pub title: String,
    pub sort_title: String,
    pub platform: String,
    pub launch: LaunchSpec,
    pub install_dir: Option<PathBuf>,
    pub meta: Metadata,
    pub favorite: bool,
    pub hidden: bool,
    pub missing: bool,
    pub added_at: i64,
    // Joined in by db::games
    pub playtime_s: i64,
    pub play_count: i64,
    pub last_played: Option<i64>,
    pub art: Art,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    pub description: Option<String>,
    pub developer: Option<String>,
    pub publisher: Option<String>,
    pub release_date: Option<String>,
    pub genre: Option<String>,
    pub hltb_main_s: Option<i64>,
    pub hltb_full_s: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Art {
    pub grid: Option<PathBuf>,
    pub hero: Option<PathBuf>,
    pub logo: Option<PathBuf>,
    pub icon: Option<PathBuf>,
    pub screenshots: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtKind { Grid, Hero, Logo, Icon, Screenshot }

impl ArtKind {
    pub fn as_str(self) -> &'static str {
        match self { Self::Grid => "grid", Self::Hero => "hero", Self::Logo => "logo", Self::Icon => "icon", Self::Screenshot => "screenshot" }
    }
}

#[derive(Clone, Debug)]
pub struct Session { pub id: i64, pub game_id: GameId, pub started_at: i64, pub ended_at: Option<i64>, pub active_s: i64 }

#[derive(Clone, Debug)]
pub struct Folder { pub id: i64, pub name: String, pub color: String, pub icon: Option<String>, pub rule: Option<SmartRule> }

/// Smart folder rules. Upstream does not document a syntax for "Custom", so `All`/`Any` are ours.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmartRule {
    Favorites, Recent, MostPlayed, Unplayed, NewlyAdded,
    Platform(String), Genre(String), Source(Source), TitleContains(String),
    All(Vec<SmartRule>), Any(Vec<SmartRule>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemRef { Game(GameId), Folder(i64), Widget(Widget), Pod(Pod) }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Widget { Clock, LastPlayed, RecentlyPlayed, RandomGame, Log, Picnic }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pod { Log, Picnic, Settings }

#[derive(Clone, Debug, PartialEq)]
pub struct Placed { pub item: ItemRef, pub page: i32, pub col: i32, pub row: i32, pub w: i32, pub h: i32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanMode { OneGamePerSubfolder, Flat, RomPlatform }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WatchRule {
    pub mode: ScanMode,
    /// RomPlatform only. None = each subfolder name is a platform id.
    #[serde(default)] pub platform: Option<String>,
    /// Extra globs on top of config.noise, matched case-insensitively against the file name.
    #[serde(default)] pub ignore: Vec<String>,
    /// Subfolder name -> exe path relative to it, for when the scanner picks wrong.
    #[serde(default)] pub exe_override: std::collections::BTreeMap<String, PathBuf>,
}

#[derive(Clone, Debug)]
pub struct WatchedRoot { pub id: i64, pub path: PathBuf, pub rule: WatchRule }
