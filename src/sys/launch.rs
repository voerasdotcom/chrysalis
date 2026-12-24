//! Start a game, follow its process tree, report the session.
use crate::model::LaunchSpec;
use anyhow::Result;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The game's own process was seen (a launcher starting does not count).
    Started,
    /// Sent about every 30 s and used for crash-safe checkpoints. Only foreground time counts.
    Tick { active_s: i64 },
    Ended { active_s: i64 },
    Failed(String),
}

/// Blocks for the whole session; run on its own thread. Always finishes with `Ended` or `Failed`.
pub fn run(_spec: &LaunchSpec, _on: impl FnMut(Event)) -> Result<()> { super::unsupported() }
