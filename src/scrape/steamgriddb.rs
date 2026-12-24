//! SteamGridDB API v2 (bearer key).
use super::{Fail, Hit, http, matching};
use crate::model::*;
use serde_json::Value;
use std::sync::atomic::AtomicBool;

const API: &str = "https://www.steamgriddb.com/api/v2";

fn get(key: &str, url: &str, query: &[(&str, &str)], cancel: &AtomicBool) -> Result<Option<Value>, Fail> {
    http::get_json(cancel, || {
        http::agent().get(url).header("Authorization", &format!("Bearer {key}")).query_pairs(query.iter().copied()).call()
    })
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

fn parse_search(v: &Value, title: &str) -> Option<i64> {
    matching::best(title, v["data"].as_array()?.iter().filter_map(|g| Some((g["id"].as_i64()?, g["name"].as_str()?.to_owned()))))
}

/// URLs in the site's order, with 600x900 grids moved ahead of square ones.
fn parse_assets(v: &Value) -> Vec<String> {
    let mut list: Vec<&Value> = v["data"].as_array().into_iter().flatten().collect();
    list.sort_by_key(|a| !(a["width"] == 600 && a["height"] == 900));
    list.iter().filter_map(|a| a["url"].as_str().map(String::from)).collect()
}

fn query(kind: ArtKind) -> Option<(&'static str, Vec<(&'static str, &'static str)>)> {
    let (path, extra) = match kind {
        ArtKind::Grid => ("grids", Some(("dimensions", "600x900,512x512,1024x1024"))),
        ArtKind::Hero => ("heroes", None),
        ArtKind::Logo => ("logos", None),
        ArtKind::Icon => ("icons", None),
        ArtKind::Screenshot => return None,
    };
    let mut q = vec![("types", "static"), ("nsfw", "false"), ("humor", "false")];
    q.extend(extra);
    Some((path, q))
}

pub fn fetch(key: &str, game: &Game, wanted: &[ArtKind], cancel: &AtomicBool) -> Result<Hit, Fail> {
    let appid = (game.source == Source::Steam && !game.source_key.is_empty() && game.source_key.bytes().all(|b| b.is_ascii_digit()))
        .then_some(&game.source_key);
    let target = match appid {
        Some(id) => format!("steam/{id}"),
        None => {
            let mut found = None;
            for title in super::search_titles(game) {
                let url = format!("{API}/search/autocomplete/{}", encode(&title));
                found = get(key, &url, &[], cancel)?.and_then(|v| parse_search(&v, &title));
                if found.is_some() { break }
            }
            let Some(id) = found else { return Ok(Hit::default()) };
            format!("game/{id}")
        }
    };
    let mut hit = Hit::default();
    for &kind in wanted {
        let Some((path, q)) = query(kind) else { continue };
        if let Some(v) = get(key, &format!("{API}/{path}/{target}"), &q, cancel)? {
            hit.art.extend(parse_assets(&v).into_iter().map(|u| (kind, u)));
        }
    }
    Ok(hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_and_grid_choice() {
        let search = serde_json::json!({"success": true, "data": [{"id": 9, "name": "Hades II"}, {"id": 7, "name": "Hades"}]});
        assert_eq!(parse_search(&search, "Hades"), Some(7));
        assert_eq!(parse_search(&search, "Bastion"), None);
        let grids = serde_json::json!({"data": [{"url": "https://x/square", "width": 512, "height": 512},
            {"url": "https://x/tall", "width": 600, "height": 900}]});
        assert_eq!(parse_assets(&grids), ["https://x/tall", "https://x/square"]);
        assert_eq!(encode("A/B ?"), "A%2FB%20%3F");
    }
}
