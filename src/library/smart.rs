use crate::model::*;
/// Game ids matching the rule, already in the order the folder shows them. Hidden and missing games never match.
pub fn eval(_rule: &SmartRule, _games: &[Game], _now: i64) -> Vec<GameId> { vec![] }
