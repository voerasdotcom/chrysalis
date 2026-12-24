//! Metadata and artwork. Source priority and wanted art kinds come from Config.
//! Worker threads do the network; only the calling thread writes the database.
//!
//! "howlongtobeat" has no public API and its robots.txt forbids automated retrieval, so that entry
//! takes time-to-beat from IGDB's `game_time_to_beats` and needs the IGDB keys.
use crate::{config::Config, db::Db, library::{platforms, ports::Installed, recomp}, model::*};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc},
    time::Duration,
};

pub(crate) mod http;
pub(crate) use http::agent;
mod igdb;
mod matching;
pub(crate) use matching::{THRESHOLD, normalise, similarity, unaccent};
mod screenscraper;
mod steamgriddb;

pub struct Job<'a> {
    pub games: Vec<Game>,
    pub force: bool,
    pub cfg: &'a Config,
    /// Looks up an API key: steamgriddb, screenscraper_user, screenscraper_pass, igdb_id, igdb_secret,
    /// and optionally screenscraper_devid, screenscraper_devpassword, screenscraper_softname.
    pub key: &'a dyn Fn(&str) -> Option<String>,
    /// Images are cached under <cache>/<game id>/.
    pub cache: &'a Path,
}

const WORKERS: usize = 4;
const MAX_SCREENSHOTS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Provider { SteamGridDb, ScreenScraper, Igdb, TimeToBeat }

impl Provider {
    fn origin(self) -> &'static str {
        match self { Self::SteamGridDb => "steamgriddb", Self::ScreenScraper => "screenscraper", Self::Igdb | Self::TimeToBeat => "igdb" }
    }
    fn label(self) -> &'static str {
        match self { Self::SteamGridDb => "SteamGridDB", Self::ScreenScraper => "ScreenScraper", Self::Igdb => "IGDB", Self::TimeToBeat => "IGDB time to beat" }
    }
}

/// What one source knows about one game. `art` holds candidate URLs, best first.
#[derive(Default, Debug)]
pub(crate) struct Hit { pub art: Vec<(ArtKind, String)>, pub meta: Metadata }

#[derive(Debug)]
pub(crate) struct Fail {
    pub msg: String,
    /// Bad key or exhausted quota: stop asking this source.
    pub fatal: bool,
}
impl Fail {
    pub fn soft(msg: impl Into<String>) -> Self { Self { msg: msg.into(), fatal: false } }
    pub fn fatal(msg: impl Into<String>) -> Self { Self { msg: msg.into(), fatal: true } }
}

struct Shared {
    sources: Vec<(Provider, AtomicBool)>,
    sgdb: String,
    igdb: igdb::Client,
    ss: screenscraper::Client,
    platforms: Vec<platforms::Platform>,
    kinds: Vec<ArtKind>,
    force: bool,
    cache: PathBuf,
    cancel: Arc<AtomicBool>,
}

enum Event {
    Start(String),
    Done { id: GameId, art: Vec<(ArtKind, PathBuf, &'static str)>, meta: Metadata, errors: Vec<String> },
}

/// Blocks; run on a worker. One source failing never stops the others. Returns user-facing errors.
pub fn run(job: &Job, db: &Db, progress: &mut dyn FnMut(&str, f32), cancel: &AtomicBool) -> Vec<String> {
    let key = |n: &str| (job.key)(n).filter(|v| !v.trim().is_empty()).map(|v| v.trim().to_owned());
    let mut errors = vec![];
    let stop = Arc::new(AtomicBool::new(false));
    let sgdb = key("steamgriddb");
    let igdb = key("igdb_id").zip(key("igdb_secret"));
    let ss_user = key("screenscraper_user").zip(key("screenscraper_pass"));
    let ss_dev = key("screenscraper_devid").zip(key("screenscraper_devpassword"));
    if ss_user.is_some() && ss_dev.is_none() && job.cfg.scraper_order.iter().any(|s| s == "screenscraper") {
        errors.push("ScreenScraper needs developer credentials (devid and devpassword) as well as your account; skipped".into());
    }
    let mut sources = vec![];
    for name in &job.cfg.scraper_order {
        let p = match name.as_str() {
            "steamgriddb" if sgdb.is_some() => Provider::SteamGridDb,
            "screenscraper" if ss_user.is_some() && ss_dev.is_some() => Provider::ScreenScraper,
            "igdb" if igdb.is_some() => Provider::Igdb,
            "howlongtobeat" if igdb.is_some() => Provider::TimeToBeat,
            _ => continue,
        };
        if !sources.iter().any(|(q, _)| *q == p) { sources.push((p, AtomicBool::new(false))) }
    }
    if sources.is_empty() {
        if errors.is_empty() { errors.push("No scraper has an API key yet. Add one in Settings.".into()) }
        return errors;
    }
    let (igdb_id, igdb_secret) = igdb.unwrap_or_default();
    let shared = Arc::new(Shared {
        sources,
        sgdb: sgdb.unwrap_or_default(),
        igdb: igdb::Client::new(igdb_id, igdb_secret),
        ss: screenscraper::Client::new(ss_dev.unwrap_or_default(), key("screenscraper_softname"), ss_user.unwrap_or_default()),
        // shortcut: built-in platform ids only, pass the user's platform folder in Job if custom ids must scrape.
        platforms: platforms::load(Path::new("")).0,
        kinds: job.cfg.scraper_art.clone(),
        force: job.force,
        cache: job.cache.to_owned(),
        cancel: stop.clone(),
    });

    let total = job.games.len();
    let queue = Arc::new(Mutex::new(job.games.iter().cloned().collect::<VecDeque<_>>()));
    let (tx, rx) = mpsc::channel();
    // Detached on purpose: a cancel returns at once and stragglers finish their current request unheard.
    for _ in 0..WORKERS.min(total) {
        let (queue, tx, shared) = (queue.clone(), tx.clone(), shared.clone());
        std::thread::spawn(move || {
            while !shared.cancel.load(Ordering::Relaxed) {
                let Some(game) = queue.lock().ok().and_then(|mut q| q.pop_front()) else { break };
                if tx.send(Event::Start(game.title.clone())).is_err() || tx.send(scrape_game(&shared, &game)).is_err() { break }
            }
        });
    }
    drop(tx);

    let mut done = 0;
    loop {
        if cancel.load(Ordering::Relaxed) { stop.store(true, Ordering::Relaxed); break }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Start(title)) => progress(&format!("Artwork: {title}"), done as f32 / total as f32),
            Ok(Event::Done { id, art, meta, errors: found }) => {
                for (kind, path, origin) in art {
                    if let Err(e) = db.add_art(id, kind, &path, origin) { errors.push(format!("Saving artwork: {e}")) }
                }
                if meta != Metadata::default() && let Err(e) = db.set_metadata(id, &meta, job.force) {
                    errors.push(format!("Saving details: {e}"));
                }
                errors.extend(found);
                done += 1;
                progress("Artwork", done as f32 / total as f32);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let mut seen = std::collections::HashSet::new();
    errors.retain(|e| seen.insert(e.clone()));
    errors
}

fn has_art(a: &Art, k: ArtKind) -> bool {
    match k {
        ArtKind::Grid => a.grid.is_some(), ArtKind::Hero => a.hero.is_some(), ArtKind::Logo => a.logo.is_some(),
        ArtKind::Icon => a.icon.is_some(), ArtKind::Screenshot => !a.screenshots.is_empty(),
    }
}

/// Take each field from `from` only where `into` has nothing.
fn fill(into: &mut Metadata, from: Metadata) {
    into.description = into.description.take().or(from.description);
    into.developer = into.developer.take().or(from.developer);
    into.publisher = into.publisher.take().or(from.publisher);
    into.release_date = into.release_date.take().or(from.release_date);
    into.genre = into.genre.take().or(from.genre);
    into.hltb_main_s = into.hltb_main_s.or(from.hltb_main_s);
    into.hltb_full_s = into.hltb_full_s.or(from.hltb_full_s);
}

fn needs_details(m: &Metadata) -> bool {
    m.description.is_none() || m.developer.is_none() || m.publisher.is_none() || m.release_date.is_none() || m.genre.is_none()
}

fn scrape_game(s: &Shared, game: &Game) -> Event {
    let mut wanted: Vec<ArtKind> = s.kinds.iter().copied().filter(|&k| s.force || !has_art(&game.art, k)).collect();
    let have = if s.force { Metadata::default() } else { game.meta.clone() };
    let mut meta = Metadata::default();
    let mut art = vec![];
    let mut errors = vec![];
    let mut igdb_id = None;
    for (provider, dead) in &s.sources {
        if s.cancel.load(Ordering::Relaxed) { break }
        if dead.load(Ordering::Relaxed) { continue }
        let mut known = have.clone();
        fill(&mut known, meta.clone());
        let need_times = known.hltb_main_s.is_none() || known.hltb_full_s.is_none();
        let useful = match provider {
            Provider::SteamGridDb => !wanted.is_empty(),
            Provider::ScreenScraper | Provider::Igdb => !wanted.is_empty() || needs_details(&known),
            Provider::TimeToBeat => need_times,
        };
        if !useful { continue }
        let found = match provider {
            Provider::SteamGridDb => steamgriddb::fetch(&s.sgdb, game, &wanted, &s.cancel),
            Provider::ScreenScraper => s.ss.fetch(game, &s.platforms, &s.cancel),
            Provider::Igdb => s.igdb.fetch(game, &s.platforms, &mut igdb_id, &s.cancel),
            Provider::TimeToBeat => s.igdb.time_to_beat(game, &s.platforms, &mut igdb_id, &s.cancel),
        };
        let hit = match found {
            Ok(h) => h,
            Err(f) => {
                if f.fatal { dead.store(true, Ordering::Relaxed) }
                errors.push(format!("{}: {}", provider.label(), f.msg));
                continue;
            }
        };
        fill(&mut meta, hit.meta);
        for kind in wanted.clone() {
            let max = if kind == ArtKind::Screenshot { MAX_SCREENSHOTS } else { 1 };
            let mut saved = 0;
            // A few tries past `max`, so one broken image does not lose the kind.
            for (_, url) in hit.art.iter().filter(|a| a.0 == kind).take(max + 2) {
                if saved == max || s.cancel.load(Ordering::Relaxed) { break }
                let dir = s.cache.join(game.id.to_string());
                let stem = if kind == ArtKind::Screenshot { format!("{}-{}-{saved}", kind.as_str(), provider.origin()) }
                    else { format!("{}-{}", kind.as_str(), provider.origin()) };
                match http::download_image(url, &dir, &stem, &s.cancel) {
                    Ok(path) => { art.push((kind, path, provider.origin())); saved += 1; }
                    Err(f) => errors.push(format!("{}: {}", provider.label(), f.msg)),
                }
            }
            if saved > 0 { wanted.retain(|&k| k != kind) }
        }
    }
    // With force off, only gaps are written: Db::set_metadata keeps what is there.
    Event::Done { id: game.id, art, meta, errors }
}

/// Titles to search for, in order. Ports are often only known to art sites by the original game.
pub(crate) fn search_titles(game: &Game) -> Vec<String> {
    let mut v = vec![game.title.clone()];
    if game.source == Source::Port {
        v.extend(recomp::art_title(&game.title).map(str::to_owned).or_else(|| Some(Installed::read(game.install_dir.as_deref()?)?.game)));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn game(source: Source, key: &str, title: &str, platform: &str) -> Game {
        Game {
            id: 1, source, source_key: key.into(), title: title.into(), sort_title: title.to_lowercase(), platform: platform.into(),
            launch: LaunchSpec { target: LaunchTarget::Exe(key.into()), args: vec![], cwd: None, pre: None, post: None, track_dir: None, env: vec![] },
            install_dir: None, meta: Default::default(), favorite: false, hidden: false, missing: false, added_at: 0,
            playtime_s: 0, play_count: 0, last_played: None, art: Default::default(),
        }
    }

    #[test]
    fn earlier_sources_keep_their_fields() {
        let mut m = Metadata { genre: Some("a".into()), ..Default::default() };
        fill(&mut m, Metadata { genre: Some("b".into()), developer: Some("d".into()), ..Default::default() });
        assert_eq!((m.genre.as_deref(), m.developer.as_deref()), (Some("a"), Some("d")));
    }

    #[test]
    fn missing_keys_give_one_message_and_no_network() {
        let db = Db::memory().unwrap();
        let cfg = Config::default();
        let cancel = AtomicBool::new(false);
        let run_with = |key: &dyn Fn(&str) -> Option<String>| {
            let job = Job { games: vec![game(Source::Rom, "a", "A", "snes")], force: false, cfg: &cfg, key, cache: Path::new("unused") };
            run(&job, &db, &mut |_, _| {}, &cancel)
        };
        assert_eq!(run_with(&|_| None).len(), 1);
        let errors = run_with(&|k| matches!(k, "screenscraper_user" | "screenscraper_pass").then(|| "x".into()));
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("developer credentials"));
    }
}
