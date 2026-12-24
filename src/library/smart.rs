use crate::model::*;
use std::cmp::Reverse;
use std::collections::HashSet;

const RECENT_LIMIT: usize = 50;
const NEW_FOR_S: i64 = 30 * 24 * 60 * 60;

/// Game ids matching the rule, already in the order the folder shows them. Hidden and missing games never match.
pub fn eval(rule: &SmartRule, games: &[Game], now: i64) -> Vec<GameId> {
    let mut live: Vec<&Game> = games.iter().filter(|g| !g.hidden && !g.missing).collect();
    live.sort_by(|a, b| a.sort_title.cmp(&b.sort_title).then(a.id.cmp(&b.id)));
    select(rule, &live, now).iter().map(|g| g.id).collect()
}

/// `live` is in title order.
fn select<'a>(rule: &SmartRule, live: &[&'a Game], now: i64) -> Vec<&'a Game> {
    let keep = |f: &dyn Fn(&Game) -> bool| live.iter().copied().filter(|g| f(g)).collect::<Vec<_>>();
    match rule {
        SmartRule::Favorites => keep(&|g| g.favorite),
        SmartRule::Unplayed => keep(&|g| g.play_count == 0),
        SmartRule::Platform(p) => keep(&|g| g.platform.eq_ignore_ascii_case(p)),
        SmartRule::Genre(want) => keep(&|g| g.meta.genre.as_deref()
            .is_some_and(|all| all.split([',', '/', ';']).any(|one| one.trim().to_lowercase() == want.trim().to_lowercase()))),
        SmartRule::Source(s) => keep(&|g| g.source == *s),
        SmartRule::TitleContains(t) => { let t = t.to_lowercase(); keep(&|g| g.title.to_lowercase().contains(&t)) }
        SmartRule::Recent => {
            let mut v = keep(&|g| g.last_played.is_some());
            v.sort_by_key(|g| Reverse(g.last_played));
            v.truncate(RECENT_LIMIT);
            v
        }
        SmartRule::MostPlayed => {
            let mut v = keep(&|g| g.playtime_s > 0);
            v.sort_by_key(|g| Reverse(g.playtime_s));
            v
        }
        SmartRule::NewlyAdded => {
            let mut v = keep(&|g| g.added_at >= now.saturating_sub(NEW_FOR_S));
            v.sort_by_key(|g| Reverse(g.added_at));
            v
        }
        SmartRule::All(rules) => {
            // An ordering rule among the parts decides the order.
            let lead = rules.iter().position(|r| matches!(r, SmartRule::Recent | SmartRule::MostPlayed | SmartRule::NewlyAdded)).unwrap_or(0);
            let Some(first) = rules.get(lead) else { return vec![] };
            let mut out = select(first, live, now);
            for r in rules {
                let ids: HashSet<GameId> = select(r, live, now).iter().map(|g| g.id).collect();
                out.retain(|g| ids.contains(&g.id));
            }
            out
        }
        SmartRule::Any(rules) => {
            let ids: HashSet<GameId> = rules.iter().flat_map(|r| select(r, live, now)).map(|g| g.id).collect();
            keep(&|g| ids.contains(&g.id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: GameId, title: &str, last: Option<i64>, playtime: i64, added: i64) -> Game {
        let f = crate::library::exe_found(Source::Local, title, "x.exe", None);
        Game { id, source: f.source, source_key: f.source_key, title: title.into(), sort_title: title.to_lowercase(), platform: f.platform,
            launch: f.launch, install_dir: None, meta: Metadata { genre: Some("Action, RPG".into()), ..Default::default() },
            favorite: id == 2, hidden: false, missing: false, added_at: added, playtime_s: playtime,
            play_count: i64::from(last.is_some()), last_played: last, art: Art::default() }
    }

    #[test]
    fn rules() {
        let now = 100 * 86400;
        let mut games = vec![game(1, "Cee", Some(10), 500, 0), game(2, "Bee", Some(20), 100, now), game(3, "Ay", None, 0, now - 1)];
        let e = |r: SmartRule, g: &[Game]| eval(&r, g, now);
        use SmartRule::*;
        assert_eq!(e(Recent, &games), [2, 1]);
        assert_eq!(e(MostPlayed, &games), [1, 2]);
        assert_eq!(e(Unplayed, &games), [3]);
        assert_eq!(e(NewlyAdded, &games), [2, 3]);
        assert_eq!(e(Genre("rpg".into()), &games), [3, 2, 1]);
        assert_eq!(e(All(vec![]), &games), Vec::<GameId>::new());
        assert_eq!(e(All(vec![Source(crate::model::Source::Local), MostPlayed]), &games), [1, 2]);
        assert_eq!(e(Any(vec![Favorites, All(vec![Unplayed, TitleContains("a".into())])]), &games), [3, 2]);
        games[1].hidden = true;
        games[0].missing = true;
        assert_eq!(e(Any(vec![Recent, Unplayed]), &games), [3]);
    }
}
