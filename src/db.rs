//! SQLite store. One connection per thread; WAL lets the UI read while a scan writes.
use crate::model::*;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, Row, params};
use std::path::{Path, PathBuf};

const MIGRATIONS: &[&str] = &[include_str!("schema.sql"), "CREATE TABLE auto_folders (rule TEXT PRIMARY KEY) STRICT;"];

pub struct Db(pub Connection);

pub fn now() -> i64 { chrono::Utc::now().timestamp() }

pub fn sort_title(t: &str) -> String {
    let t = t.trim().to_lowercase();
    for a in ["the ", "a ", "an "] {
        if let Some(rest) = t.strip_prefix(a) { return rest.to_owned(); }
    }
    t
}

fn path_str(p: &Path) -> String { p.to_string_lossy().into_owned() }

impl Db {
    pub fn open(path: &Path) -> Result<Self> { Self::init(Connection::open(path).with_context(|| format!("open {}", path.display()))?) }
    pub fn memory() -> Result<Self> { Self::init(Connection::open_in_memory()?) }

    fn init(mut c: Connection) -> Result<Self> {
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let v: usize = tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? as usize;
        ensure!(v <= MIGRATIONS.len(), "library.db was created by a newer version (schema {v})");
        for m in &MIGRATIONS[v..] { tx.execute_batch(m)?; }
        tx.pragma_update(None, "user_version", MIGRATIONS.len() as i64)?;
        tx.commit()?;
        Ok(Self(c))
    }

    /// Merge one scan. `scanned` lists the sources that completed: only their absent games become missing,
    /// so a failed or skipped scanner never hides a library. `under` narrows path-keyed sources to scanned roots.
    pub fn upsert_scan(&mut self, found: &[Found], scanned: &[Source], under: &[PathBuf]) -> Result<()> {
        let tx = self.0.transaction()?;
        {
            let mut old = tx.prepare("SELECT id, source, source_key FROM games WHERE missing = 0")?;
            let rows: Vec<(i64, String, String)> = old.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
            let seen: std::collections::HashSet<(&str, &str)> = found.iter().map(|f| (f.source.as_str(), f.source_key.as_str())).collect();
            for (id, source, key) in &rows {
                let Some(s) = Source::parse(source) else { continue };
                let by_path = matches!(s, Source::Rom | Source::Port | Source::Local);
                let covered = scanned.contains(&s) && (!by_path || under.iter().any(|r| Path::new(key).starts_with(r)));
                if covered && !seen.contains(&(source.as_str(), key.as_str())) {
                    tx.execute("UPDATE games SET missing = 1 WHERE id = ?1", [id])?;
                }
            }
            let mut up = tx.prepare(
                "INSERT INTO games (source, source_key, title, sort_title, platform, launch, install_dir, added_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT (source, source_key) DO UPDATE SET missing = 0, install_dir = excluded.install_dir,
                   title      = CASE user_edited WHEN 1 THEN title      ELSE excluded.title END,
                   sort_title = CASE user_edited WHEN 1 THEN sort_title ELSE excluded.sort_title END,
                   platform   = excluded.platform, -- users cannot edit it
                   launch     = CASE user_edited WHEN 1 THEN launch     ELSE excluded.launch END")?;
            for f in found {
                up.execute(params![f.source.as_str(), f.source_key, f.title, sort_title(&f.title), f.platform,
                    serde_json::to_string(&f.launch)?, f.install_dir.as_deref().map(path_str), now()])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn games(&self) -> Result<Vec<Game>> {
        let mut q = self.0.prepare(
            "SELECT g.*, COALESCE(s.t, 0) AS playtime, COALESCE(s.n, 0) AS plays, s.last AS last_played
             FROM games g LEFT JOIN (SELECT game_id, SUM(active_s) t, COUNT(*) n, MAX(started_at) last FROM sessions GROUP BY game_id) s
             ON s.game_id = g.id ORDER BY g.sort_title")?;
        let mut games: Vec<Game> = q.query_map([], game_row)?.collect::<Result<_, _>>()?;
        let at: std::collections::HashMap<i64, usize> = games.iter().enumerate().map(|(i, g)| (g.id, i)).collect();
        // User picks win over scraped art of the same kind.
        let mut q = self.0.prepare("SELECT game_id, kind, path FROM artwork ORDER BY origin = 'user', rowid")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let Some(&i) = at.get(&r.get::<_, i64>(0)?) else { continue };
            let (kind, path): (String, String) = (r.get(1)?, r.get(2)?);
            let (art, path) = (&mut games[i].art, PathBuf::from(path));
            match kind.as_str() {
                "grid" => art.grid = Some(path),
                "hero" => art.hero = Some(path),
                "logo" => art.logo = Some(path),
                "icon" => art.icon = Some(path),
                _ => art.screenshots.push(path),
            }
        }
        Ok(games)
    }

    pub fn set_favorite(&self, id: GameId, v: bool) -> Result<()> { self.0.execute("UPDATE games SET favorite=?2 WHERE id=?1", params![id, v])?; Ok(()) }
    pub fn set_hidden(&self, id: GameId, v: bool) -> Result<()> { self.0.execute("UPDATE games SET hidden=?2 WHERE id=?1", params![id, v])?; Ok(()) }

    /// A manual edit. Later scans and scrapes leave this row alone.
    pub fn edit_game(&self, id: GameId, title: &str, launch: &LaunchSpec) -> Result<()> {
        self.0.execute("UPDATE games SET title=?2, sort_title=?3, launch=?4, user_edited=1 WHERE id=?1",
            params![id, title, sort_title(title), serde_json::to_string(launch)?])?;
        Ok(())
    }

    /// Fill gaps only, unless `force`. Never touches user-edited rows.
    pub fn set_metadata(&self, id: GameId, m: &Metadata, force: bool) -> Result<()> {
        let set = |c: &str, n: usize| if force { format!("{c}=COALESCE(?{n},{c})") } else { format!("{c}=COALESCE({c},?{n})") };
        let cols = ["description", "developer", "publisher", "release_date", "genre", "hltb_main_s", "hltb_full_s"];
        let sql = format!("UPDATE games SET {} WHERE id=?1 AND user_edited=0",
            cols.iter().enumerate().map(|(i, c)| set(c, i + 2)).collect::<Vec<_>>().join(","));
        self.0.execute(&sql, params![id, m.description, m.developer, m.publisher, m.release_date, m.genre, m.hltb_main_s, m.hltb_full_s])?;
        Ok(())
    }

    pub fn add_art(&self, id: GameId, kind: ArtKind, path: &Path, origin: &str) -> Result<()> {
        if kind != ArtKind::Screenshot {
            self.0.execute("DELETE FROM artwork WHERE game_id=?1 AND kind=?2 AND origin=?3", params![id, kind.as_str(), origin])?;
        }
        self.0.execute("INSERT OR REPLACE INTO artwork VALUES (?1,?2,?3,?4)", params![id, kind.as_str(), path_str(path), origin])?;
        Ok(())
    }

    pub fn start_session(&self, game: GameId) -> Result<i64> {
        self.0.execute("INSERT INTO sessions (game_id, started_at) VALUES (?1,?2)", params![game, now()])?;
        Ok(self.0.last_insert_rowid())
    }
    pub fn checkpoint_session(&self, id: i64, active_s: i64) -> Result<()> { self.0.execute("UPDATE sessions SET active_s=?2 WHERE id=?1", params![id, active_s])?; Ok(()) }
    pub fn end_session(&self, id: i64, active_s: i64) -> Result<()> {
        self.0.execute("UPDATE sessions SET active_s=?2, ended_at=?3 WHERE id=?1", params![id, active_s, now()])?;
        Ok(())
    }
    /// After a crash: close sessions left open, keeping their last checkpoint.
    pub fn close_orphan_sessions(&self) -> Result<()> { self.0.execute("UPDATE sessions SET ended_at = started_at + active_s WHERE ended_at IS NULL", [])?; Ok(()) }

    pub fn sessions(&self, game: Option<GameId>, since: i64) -> Result<Vec<Session>> {
        let mut q = self.0.prepare("SELECT id, game_id, started_at, ended_at, active_s FROM sessions
            WHERE (?1 IS NULL OR game_id = ?1) AND started_at >= ?2 ORDER BY started_at DESC")?;
        Ok(q.query_map(params![game, since], |r| Ok(Session { id: r.get(0)?, game_id: r.get(1)?, started_at: r.get(2)?, ended_at: r.get(3)?, active_s: r.get(4)? }))?
            .collect::<Result<_, _>>()?)
    }

    pub fn folders(&self) -> Result<Vec<Folder>> {
        let mut q = self.0.prepare("SELECT id, name, color, icon, rule FROM folders ORDER BY id")?;
        Ok(q.query_map([], |r| Ok(Folder {
            id: r.get(0)?, name: r.get(1)?, color: r.get(2)?, icon: r.get(3)?, rule: json_opt(r, 4)?,
        }))?.collect::<Result<_, _>>()?)
    }
    pub fn add_folder(&self, name: &str, color: &str, icon: Option<&str>, rule: Option<&SmartRule>) -> Result<i64> {
        let rule = rule.map(serde_json::to_string).transpose()?;
        self.0.execute("INSERT INTO folders (name, color, icon, rule) VALUES (?1,?2,?3,?4)", params![name, color, icon, rule])?;
        Ok(self.0.last_insert_rowid())
    }
    /// Once per rule, so a folder the user deleted does not come back.
    pub fn add_auto_folder(&self, name: &str, color: &str, rule: &SmartRule) -> Result<()> {
        let new = self.0.execute("INSERT OR IGNORE INTO auto_folders VALUES (?1)", [serde_json::to_string(rule)?])? == 1;
        if new && !self.folders()?.iter().any(|f| f.rule.as_ref() == Some(rule)) { self.add_folder(name, color, None, Some(rule))?; }
        Ok(())
    }
    pub fn delete_folder(&self, id: i64) -> Result<()> { self.0.execute("DELETE FROM folders WHERE id=?1", [id])?; Ok(()) }
    pub fn folder_games(&self, id: i64) -> Result<Vec<GameId>> {
        let mut q = self.0.prepare("SELECT game_id FROM folder_games WHERE folder_id=?1 ORDER BY position")?;
        Ok(q.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }
    /// Games may live in several folders at once.
    pub fn add_to_folder(&mut self, folder: i64, games: &[GameId]) -> Result<()> {
        let tx = self.0.transaction()?;
        for g in games {
            tx.execute("INSERT OR IGNORE INTO folder_games SELECT ?1, ?2, COALESCE(MAX(position), 0) + 1 FROM folder_games WHERE folder_id=?1", [folder, *g])?;
        }
        Ok(tx.commit()?)
    }
    pub fn remove_from_folder(&mut self, folder: i64, games: &[GameId]) -> Result<()> {
        let tx = self.0.transaction()?;
        for g in games { tx.execute("DELETE FROM folder_games WHERE folder_id=?1 AND game_id=?2", [folder, *g])?; }
        Ok(tx.commit()?)
    }

    pub fn layout(&self, zoom: i32) -> Result<Vec<Placed>> {
        let mut q = self.0.prepare("SELECT item, page, col, row, w, h FROM layout WHERE zoom=?1 ORDER BY page, row, col")?;
        let rows = q.query_map([zoom], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
        let mut out = vec![];
        for r in rows {
            let (item, page, col, row, w, h) = r?;
            if let Ok(item) = serde_json::from_str(&item) { out.push(Placed { item, page, col, row, w, h }) }
        }
        Ok(out)
    }
    pub fn save_layout(&mut self, zoom: i32, items: &[Placed]) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.execute("DELETE FROM layout WHERE zoom=?1", [zoom])?;
        for p in items {
            tx.execute("INSERT INTO layout VALUES (?1,?2,?3,?4,?5,?6,?7)", params![zoom, serde_json::to_string(&p.item)?, p.page, p.col, p.row, p.w, p.h])?;
        }
        Ok(tx.commit()?)
    }

    pub fn watched_roots(&self) -> Result<Vec<WatchedRoot>> {
        let mut q = self.0.prepare("SELECT id, path, rule FROM watched_roots ORDER BY id")?;
        Ok(q.query_map([], |r| Ok(WatchedRoot { id: r.get(0)?, path: PathBuf::from(r.get::<_, String>(1)?),
            rule: json_opt(r, 2)?.ok_or(rusqlite::Error::InvalidQuery)? }))?.collect::<Result<_, _>>()?)
    }
    pub fn set_watched_root(&self, path: &Path, rule: &WatchRule) -> Result<()> {
        self.0.execute("INSERT INTO watched_roots (path, rule) VALUES (?1,?2) ON CONFLICT (path) DO UPDATE SET rule=excluded.rule",
            params![path_str(path), serde_json::to_string(rule)?])?;
        Ok(())
    }
    pub fn remove_watched_root(&self, id: i64) -> Result<()> { self.0.execute("DELETE FROM watched_roots WHERE id=?1", [id])?; Ok(()) }
}

fn json_opt<T: serde::de::DeserializeOwned>(r: &Row, i: usize) -> rusqlite::Result<Option<T>> {
    let s: Option<String> = r.get(i)?;
    s.map(|s| serde_json::from_str(&s)).transpose()
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e)))
}

fn game_row(r: &Row) -> rusqlite::Result<Game> {
    let source: String = r.get("source")?;
    let launch: String = r.get("launch")?;
    Ok(Game {
        id: r.get("id")?,
        source: Source::parse(&source).unwrap_or(Source::Local),
        source_key: r.get("source_key")?, title: r.get("title")?, sort_title: r.get("sort_title")?, platform: r.get("platform")?,
        launch: serde_json::from_str(&launch).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?,
        install_dir: r.get::<_, Option<String>>("install_dir")?.map(Into::into),
        meta: Metadata {
            description: r.get("description")?, developer: r.get("developer")?, publisher: r.get("publisher")?,
            release_date: r.get("release_date")?, genre: r.get("genre")?, hltb_main_s: r.get("hltb_main_s")?, hltb_full_s: r.get("hltb_full_s")?,
        },
        favorite: r.get("favorite")?, hidden: r.get("hidden")?, missing: r.get("missing")?, added_at: r.get("added_at")?,
        playtime_s: r.get("playtime")?, play_count: r.get("plays")?, last_played: r.get("last_played")?, art: Art::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn found(source: Source, key: &str, title: &str) -> Found {
        Found { source, source_key: key.into(), title: title.into(), platform: "windows".into(), install_dir: None,
            launch: LaunchSpec { target: LaunchTarget::Exe(key.into()), args: vec![], cwd: None, pre: None, post: None, track_dir: None, env: vec![] } }
    }

    #[test]
    fn a_library_from_the_first_version_opens() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("library.db");
        let c = Connection::open(&p).unwrap();
        c.execute_batch(&format!("{} PRAGMA user_version=1; INSERT INTO folders (name, color) VALUES ('Mine', 'dawn');", MIGRATIONS[0])).unwrap();
        drop(c);
        for _ in 0..2 {
            let db = Db::open(&p).unwrap();
            db.add_auto_folder("N64", "dawn", &SmartRule::Platform("n64".into())).unwrap();
            assert_eq!(db.folders().unwrap().iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Mine", "N64"]);
        }
    }
    #[test]
    fn rescan_keeps_edits_playtime_and_unscanned_sources() {
        let mut db = Db::memory().unwrap();
        db.upsert_scan(&[found(Source::Steam, "1", "The One"), found(Source::Epic, "e", "Epic"), found(Source::Port, "/a/x", "X"), found(Source::Port, "/b/y", "Y")],
            &[Source::Steam, Source::Epic, Source::Port], &["/a".into(), "/b".into()]).unwrap();
        let one = db.games().unwrap().into_iter().find(|g| g.source == Source::Steam).unwrap();
        assert_eq!(one.sort_title, "one");
        let s = db.start_session(one.id).unwrap();
        db.end_session(s, 90).unwrap();
        db.edit_game(one.id, "Mine", &one.launch).unwrap();
        // Steam vanished, Epic scanner did not run, only root /a was reachable.
        db.upsert_scan(&[], &[Source::Steam, Source::Port], &["/a".into()]).unwrap();
        let missing = |t: &str| db.games().unwrap().iter().find(|g| g.title == t).unwrap().missing;
        assert!(missing("Mine") && missing("X"));
        assert!(!missing("Epic") && !missing("Y"));
        db.upsert_scan(&[found(Source::Steam, "1", "The One")], &[Source::Steam], &[]).unwrap();
        let g = db.games().unwrap().into_iter().find(|g| g.source == Source::Steam).unwrap();
        assert_eq!((g.title.as_str(), g.playtime_s, g.play_count, g.missing), ("Mine", 90, 1, false));
    }

    #[test]
    fn crash_keeps_checkpoint_and_layouts_are_per_zoom() {
        let mut db = Db::memory().unwrap();
        db.upsert_scan(&[found(Source::Steam, "1", "A")], &[Source::Steam], &[]).unwrap();
        let id = db.games().unwrap()[0].id;
        let s = db.start_session(id).unwrap();
        db.checkpoint_session(s, 30).unwrap();
        db.close_orphan_sessions().unwrap();
        let s = &db.sessions(Some(id), 0).unwrap()[0];
        assert_eq!(s.ended_at, Some(s.started_at + 30));
        let p = Placed { item: ItemRef::Game(id), page: 0, col: 1, row: 2, w: 2, h: 1 };
        db.save_layout(1, std::slice::from_ref(&p)).unwrap();
        assert_eq!(db.layout(1).unwrap(), vec![p]);
        assert!(db.layout(0).unwrap().is_empty());
    }

    #[test]
    fn metadata_fills_gaps_unless_forced() {
        let mut db = Db::memory().unwrap();
        db.upsert_scan(&[found(Source::Steam, "1", "A")], &[Source::Steam], &[]).unwrap();
        let id = db.games().unwrap()[0].id;
        let m = |d: &str| Metadata { description: Some(d.into()), ..Default::default() };
        db.set_metadata(id, &m("first"), false).unwrap();
        db.set_metadata(id, &m("second"), false).unwrap();
        assert_eq!(db.games().unwrap()[0].meta.description.as_deref(), Some("first"));
        db.set_metadata(id, &m("third"), true).unwrap();
        assert_eq!(db.games().unwrap()[0].meta.description.as_deref(), Some("third"));
    }
}
