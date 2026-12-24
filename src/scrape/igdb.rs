//! IGDB v4 through Twitch client credentials.
use super::{Fail, Hit, http, matching};
use crate::{library::platforms::Platform, model::*};
use serde_json::Value;
use std::{
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

const API: &str = "https://api.igdb.com/v4";
const IMAGES: &str = "https://images.igdb.com/igdb/image/upload";
const FIELDS: &str = "fields name, alternative_names.name, summary, first_release_date, genres.name, \
    involved_companies.company.name, involved_companies.developer, involved_companies.publisher, \
    cover.image_id, artworks.image_id, screenshots.image_id;";
/// Steam's id in external_game_sources.
const STEAM: u8 = 1;
/// Slightly over 1/4 s to stay inside 4 requests per second.
const SPACING: Duration = Duration::from_millis(260);

/// Shared by every run so the token and the rate limit outlive one scrape.
static TOKEN: Mutex<Option<(String, String, Instant)>> = Mutex::new(None);
static NEXT: Mutex<Option<Instant>> = Mutex::new(None);

pub struct Client { id: String, secret: String }

/// Outer None: not looked up yet. Inner None: looked up, no match.
pub type Found = Option<Option<Value>>;

impl Client {
    pub fn new(id: String, secret: String) -> Self { Self { id, secret } }

    fn token(&self, cancel: &AtomicBool) -> Result<String, Fail> {
        let mut slot = TOKEN.lock().map_err(|_| Fail::soft("internal error"))?;
        if let Some((id, token, until)) = slot.as_ref() && *id == self.id && Instant::now() < *until { return Ok(token.clone()) }
        let reply = http::send(cancel, 1 << 16, || {
            http::agent().post("https://id.twitch.tv/oauth2/token")
                .send_form([("client_id", self.id.as_str()), ("client_secret", self.secret.as_str()), ("grant_type", "client_credentials")])
        })?;
        if matches!(reply.0, 400 | 401 | 403) { return Err(Fail::fatal("the Twitch client id or secret was rejected")) }
        let v = http::json(reply)?.unwrap_or_default();
        let token = v["access_token"].as_str().ok_or_else(|| Fail::fatal("Twitch gave no token"))?.to_owned();
        let life = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60);
        *slot = Some((self.id.clone(), token.clone(), Instant::now() + Duration::from_secs(life)));
        Ok(token)
    }

    fn query(&self, endpoint: &str, body: &str, cancel: &AtomicBool) -> Result<Value, Fail> {
        let token = self.token(cancel)?;
        let wait = {
            let mut next = NEXT.lock().map_err(|_| Fail::soft("internal error"))?;
            let now = Instant::now();
            let slot = next.map_or(now, |n| n.max(now));
            *next = Some(slot + SPACING);
            slot - now
        };
        if !http::pause(wait, cancel) { return Err(Fail::soft("cancelled")) }
        let v = http::get_json(cancel, || {
            http::agent().post(format!("{API}/{endpoint}")).header("Client-ID", &self.id)
                .header("Authorization", &format!("Bearer {token}")).send(body)
        });
        if v.as_ref().is_err_and(|f| f.fatal) && let Ok(mut t) = TOKEN.lock() { *t = None }
        Ok(v?.unwrap_or_default())
    }

    fn lookup<'a>(&self, game: &Game, platforms: &[Platform], cache: &'a mut Found, cancel: &AtomicBool) -> Result<Option<&'a Value>, Fail> {
        if cache.is_none() { *cache = Some(self.find(game, platforms, cancel)?) }
        Ok(cache.as_ref().and_then(Option::as_ref))
    }

    fn find(&self, game: &Game, platforms: &[Platform], cancel: &AtomicBool) -> Result<Option<Value>, Fail> {
        if game.source == Source::Steam && !game.source_key.is_empty() && game.source_key.bytes().all(|b| b.is_ascii_digit()) {
            let q = format!("fields game; where external_game_source = {STEAM} & uid = \"{}\"; limit 1;", game.source_key);
            if let Some(id) = self.query("external_games", &q, cancel)?[0]["game"].as_i64() {
                let v = self.query("games", &format!("{FIELDS} where id = {id};"), cancel)?;
                if v[0].is_object() { return Ok(Some(v[0].clone())) }
            }
        }
        let platform = (game.source == Source::Rom).then(|| platforms.iter().find(|p| p.id == game.platform)?.igdb).flatten();
        let filter = platform.map(|p| format!(" where platforms = ({p});")).unwrap_or_default();
        for title in super::search_titles(game) {
            let term = title.replace(['"', '\\', ';'], " ");
            let v = self.query("games", &format!("search \"{term}\"; {FIELDS}{filter} limit 20;"), cancel)?;
            if let Some(g) = pick(&v, &title) { return Ok(Some(g.clone())) }
        }
        Ok(None)
    }

    pub fn fetch(&self, game: &Game, platforms: &[Platform], cache: &mut Found, cancel: &AtomicBool) -> Result<Hit, Fail> {
        Ok(self.lookup(game, platforms, cache, cancel)?.map(parse_game).unwrap_or_default())
    }

    pub fn time_to_beat(&self, game: &Game, platforms: &[Platform], cache: &mut Found, cancel: &AtomicBool) -> Result<Hit, Fail> {
        let Some(id) = self.lookup(game, platforms, cache, cancel)?.and_then(|g| g["id"].as_i64()) else { return Ok(Hit::default()) };
        let v = self.query("game_time_to_beats", &format!("fields hastily, normally, completely; where game_id = {id};"), cancel)?;
        Ok(Hit { art: vec![], meta: parse_times(&v) })
    }
}

fn pick<'a>(v: &'a Value, title: &str) -> Option<&'a Value> {
    let names = v.as_array()?.iter().flat_map(|g| {
        std::iter::once(&g["name"]).chain(g["alternative_names"].as_array().into_iter().flatten().map(|a| &a["name"]))
            .filter_map(move |n| Some((g, n.as_str()?.to_owned())))
    });
    matching::best(title, names)
}

fn parse_game(g: &Value) -> Hit {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let images = |v: &Value, size: &str| -> Vec<String> {
        let one = std::slice::from_ref(v);
        v.as_array().map_or(one, Vec::as_slice).iter().filter_map(|x| x["image_id"].as_str()).filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .map(|id| format!("{IMAGES}/t_{size}/{id}.jpg")).collect()
    };
    let company = |role: &str| list(&g["involved_companies"]).iter().find(|c| c[role] == true)
        .and_then(|c| c["company"]["name"].as_str().map(String::from));
    let genre = list(&g["genres"]).iter().filter_map(|x| x["name"].as_str().map(String::from)).collect::<Vec<_>>().join(", ");
    let mut hit = Hit {
        art: vec![],
        meta: Metadata {
            description: g["summary"].as_str().map(String::from),
            developer: company("developer"),
            publisher: company("publisher"),
            release_date: g["first_release_date"].as_i64()
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.format("%Y-%m-%d").to_string()),
            genre: (!genre.is_empty()).then_some(genre),
            ..Default::default()
        },
    };
    let heroes = images(&g["artworks"], "1080p").into_iter().chain(images(&g["screenshots"], "1080p"));
    hit.art.extend(images(&g["cover"], "cover_big_2x").into_iter().map(|u| (ArtKind::Grid, u)));
    hit.art.extend(heroes.map(|u| (ArtKind::Hero, u)));
    hit.art.extend(images(&g["screenshots"], "screenshot_huge").into_iter().map(|u| (ArtKind::Screenshot, u)));
    hit
}

/// "hastily" is closest to a main-story time, "completely" to a completionist one.
fn parse_times(v: &Value) -> Metadata {
    let get = |k: &str| v[0][k].as_i64().filter(|s| *s > 0);
    Metadata { hltb_main_s: get("hastily").or_else(|| get("normally")), hltb_full_s: get("completely"), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_game_and_times() {
        let v = json!([
            {"id": 1, "name": "Portal 2"},
            {"id": 2, "name": "Portal: Still", "alternative_names": [{"name": "Portal"}], "summary": "s", "first_release_date": 1191974400,
             "genres": [{"name": "Puzzle"}, {"name": "Platform"}],
             "involved_companies": [{"company": {"name": "Pub"}, "publisher": true, "developer": false},
                                    {"company": {"name": "Dev"}, "publisher": false, "developer": true}],
             "cover": {"image_id": "co1x"}, "screenshots": [{"image_id": "sc1"}, {"image_id": "../bad"}]}
        ]);
        let hit = parse_game(pick(&v, "Portal").unwrap());
        let m = &hit.meta;
        assert_eq!((m.developer.as_deref(), m.publisher.as_deref()), (Some("Dev"), Some("Pub")));
        assert_eq!((m.release_date.as_deref(), m.genre.as_deref()), (Some("2007-10-10"), Some("Puzzle, Platform")));
        assert_eq!(hit.art.iter().map(|a| a.0).collect::<Vec<_>>(), [ArtKind::Grid, ArtKind::Hero, ArtKind::Screenshot]);
        assert!(hit.art[0].1.ends_with("/t_cover_big_2x/co1x.jpg"));
        let t = parse_times(&json!([{"normally": 500, "completely": 900}]));
        assert_eq!((t.hltb_main_s, t.hltb_full_s), (Some(500), Some(900)));
        assert_eq!(parse_times(&json!([])), Metadata::default());
    }
}
