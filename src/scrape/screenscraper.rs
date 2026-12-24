//! ScreenScraper API v2 `jeuInfos.php`. Every URL carries credentials, so none is ever logged or stored.
use super::{Fail, Hit, http, matching};
use crate::{library::platforms::Platform, model::*};
use serde_json::Value;
use std::{io::Read, path::Path, sync::{Mutex, atomic::{AtomicBool, Ordering}}};

const API: &str = "https://api.screenscraper.fr/api2/jeuInfos.php";
/// shortcut: larger disc images are matched by name only, hash them in a background pass if that misses too much.
const MAX_HASH: u64 = 1 << 30;

pub struct Client {
    dev: (String, String),
    softname: String,
    user: (String, String),
    /// Free accounts get a single thread.
    one_at_a_time: Mutex<()>,
}

impl Client {
    pub fn new(dev: (String, String), softname: Option<String>, user: (String, String)) -> Self {
        Self { dev, softname: softname.unwrap_or_else(|| "Chrysalis".into()), user, one_at_a_time: Mutex::new(()) }
    }

    pub fn fetch(&self, game: &Game, platforms: &[Platform], cancel: &AtomicBool) -> Result<Hit, Fail> {
        if game.source != Source::Rom { return Ok(Hit::default()) }
        let Some(system) = platforms.iter().find(|p| p.id == game.platform).and_then(|p| p.screenscraper) else { return Ok(Hit::default()) };
        let path = Path::new(&game.source_key);
        // The program of a Wii U package has a name and contents that no ROM list knows.
        let package = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("rpx"));
        let Some(rom) = (if package { Some(game.title.as_str()) } else { path.file_name().and_then(|n| n.to_str()) }) else { return Ok(Hit::default()) };
        let system = system.to_string();
        let mut query = vec![
            ("devid", self.dev.0.as_str()), ("devpassword", &self.dev.1), ("softname", &self.softname),
            ("ssid", &self.user.0), ("sspassword", &self.user.1), ("output", "json"),
            ("systemeid", &system), ("romtype", "rom"), ("romnom", rom),
        ];
        let sum = crc32(path, cancel).filter(|_| !package).map(|(crc, len)| (format!("{crc:08X}"), len.to_string()));
        if let Some((crc, len)) = &sum { query.extend([("crc", crc.as_str()), ("romtaille", len.as_str())]) }
        let _turn = self.one_at_a_time.lock().map_err(|_| Fail::soft("internal error"))?;
        let reply = http::send(cancel, 8 << 20, || http::agent().get(API).query_pairs(query.iter().copied()).call())?;
        check(reply.0)?;
        let Some(v) = http::json(reply)? else { return Ok(Hit::default()) };
        Ok(parse(&v, &game.title, sum.as_ref().map(|s| s.0.as_str())).unwrap_or_default())
    }
}

/// ScreenScraper's own status codes; the rest are handled as for any API.
fn check(status: u16) -> Result<(), Fail> {
    Err(Fail::fatal(match status {
        401 => "closed to this account right now, the server is busy",
        403 => "the developer credentials were rejected",
        423 => "the service is closed",
        426 => "this program version is refused",
        430 => "today's request quota is used up",
        431 => "too many unknown ROMs today",
        _ => return Ok(()),
    }))
}

/// CRC-32 and size, or None for folders, unreadable or oversized files.
fn crc32(path: &Path, cancel: &AtomicBool) -> Option<(u32, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_HASH { return None }
    let mut table = [0u32; 256];
    for (i, t) in (0u32..).zip(table.iter_mut()) {
        *t = (0..8).fold(i, |c, _| if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 });
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = vec![0; 1 << 16];
    let (mut crc, mut len) = (!0u32, 0);
    loop {
        if cancel.load(Ordering::Relaxed) { return None }
        let n = file.read(&mut buf).ok()?;
        if n == 0 { return Some((!crc, len)) }
        len += n as u64;
        for &b in buf.iter().take(n) {
            crc = table.get(usize::from(crc as u8 ^ b)).copied().unwrap_or(0) ^ (crc >> 8);
        }
    }
}

/// From a list of `{region|langue, text}`, the first preferred one, else the first.
fn preferred<'a>(v: &'a Value, field: &str, order: &[&str]) -> Option<&'a str> {
    let list = v.as_array()?;
    order.iter().find_map(|want| list.iter().find(|x| x[field] == *want)).or_else(|| list.first())?["text"].as_str()
}

fn parse(v: &Value, title: &str, crc: Option<&str>) -> Option<Hit> {
    const REGIONS: &[&str] = &["wor", "us", "eu", "ss", "uk", "jp"];
    let game = &v["response"]["jeu"];
    // A hash match is proof; otherwise one of the regional names has to look like our title.
    let by_hash = crc.is_some_and(|c| game["rom"]["romcrc"].as_str().is_some_and(|r| r.eq_ignore_ascii_case(c)));
    let named = game["noms"].as_array().into_iter().flatten()
        .any(|n| n["text"].as_str().is_some_and(|n| matching::similarity(title, n) >= matching::THRESHOLD));
    if game["notgame"] == "true" || !(by_hash || named) { return None }
    let genre = game["genres"].as_array().into_iter().flatten()
        .filter_map(|g| preferred(&g["noms"], "langue", &["en"])).collect::<Vec<_>>().join(", ");
    let mut hit = Hit {
        art: vec![],
        meta: Metadata {
            description: preferred(&game["synopsis"], "langue", &["en"]).map(String::from),
            developer: game["developpeur"]["text"].as_str().map(String::from),
            publisher: game["editeur"]["text"].as_str().map(String::from),
            release_date: preferred(&game["dates"], "region", REGIONS).map(String::from),
            genre: (!genre.is_empty()).then_some(genre),
            ..Default::default()
        },
    };
    let medias: Vec<&Value> = game["medias"].as_array().into_iter().flatten().collect();
    for (kind, media) in [(ArtKind::Grid, "box-2D"), (ArtKind::Hero, "fanart"), (ArtKind::Logo, "wheel-hd"),
        (ArtKind::Logo, "wheel"), (ArtKind::Screenshot, "ss")] {
        let mut found: Vec<&&Value> = medias.iter().filter(|m| m["type"] == media).collect();
        found.sort_by_key(|m| REGIONS.iter().position(|r| m["region"] == *r).unwrap_or(REGIONS.len()));
        hit.art.extend(found.iter().filter_map(|m| m["url"].as_str()).map(|u| (kind, u.to_owned())));
    }
    Some(hit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_regions_and_rejects_strangers() {
        let v = json!({"response": {"jeu": {
            "noms": [{"region": "us", "text": "Super Metroid"}], "rom": {"romcrc": "d63ed5f8"},
            "synopsis": [{"langue": "fr", "text": "fr"}, {"langue": "en", "text": "en"}],
            "developpeur": {"id": "1", "text": "Nintendo R&D1"},
            "dates": [{"region": "jp", "text": "1994-03-19"}, {"region": "us", "text": "1994-04-18"}],
            "genres": [{"noms": [{"langue": "en", "text": "Action"}]}],
            "medias": [{"type": "box-2D", "region": "jp", "url": "https://x/jp"}, {"type": "box-2D", "region": "us", "url": "https://x/us"}]
        }}});
        let hit = parse(&v, "Super Metroid", None).unwrap();
        assert_eq!((hit.meta.description.as_deref(), hit.meta.release_date.as_deref()), (Some("en"), Some("1994-04-18")));
        assert_eq!(hit.meta.genre.as_deref(), Some("Action"));
        assert_eq!(hit.art[0].1, "https://x/us");
        assert!(parse(&v, "sm_hack_v2", Some("D63ED5F8")).is_some());
        assert!(parse(&v, "Contra III", Some("00000000")).is_none());
    }

    #[test]
    fn crc_matches_the_standard_check_value() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("r");
        std::fs::write(&p, "123456789").unwrap();
        assert_eq!(crc32(&p, &AtomicBool::new(false)), Some((0xCBF4_3926, 9)));
        assert!(check(430).unwrap_err().fatal && check(200).is_ok());
    }
}
