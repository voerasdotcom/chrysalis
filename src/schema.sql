-- Version is tracked in PRAGMA user_version. Append migrations in db.rs; never edit a shipped one.
CREATE TABLE games (
  id            INTEGER PRIMARY KEY,
  source        TEXT NOT NULL,             -- steam|xbox|epic|gog|rom|port|local
  source_key    TEXT NOT NULL,             -- appid, AUMID, epic AppName, gog id, or absolute path
  title         TEXT NOT NULL,
  sort_title    TEXT NOT NULL,
  platform      TEXT NOT NULL DEFAULT 'windows', -- platform YAML id
  launch        TEXT NOT NULL,             -- JSON LaunchSpec
  install_dir   TEXT,
  description   TEXT, developer TEXT, publisher TEXT, release_date TEXT, genre TEXT,
  hltb_main_s   INTEGER, hltb_full_s INTEGER,
  favorite      INTEGER NOT NULL DEFAULT 0,
  hidden        INTEGER NOT NULL DEFAULT 0,
  missing       INTEGER NOT NULL DEFAULT 0, -- gone at last scan; kept so playtime survives a reinstall
  user_edited   INTEGER NOT NULL DEFAULT 0, -- scans and scrapes must not overwrite title/launch/metadata
  added_at      INTEGER NOT NULL,
  UNIQUE (source, source_key)
);
CREATE TABLE sessions (
  id          INTEGER PRIMARY KEY,
  game_id     INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
  started_at  INTEGER NOT NULL,
  ended_at    INTEGER,                     -- NULL while running or after a crash
  active_s    INTEGER NOT NULL DEFAULT 0   -- checkpointed during play
);
CREATE INDEX sessions_game ON sessions(game_id, started_at);
CREATE TABLE artwork (
  game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
  kind    TEXT NOT NULL,                   -- grid|hero|logo|icon|screenshot
  path    TEXT NOT NULL,
  origin  TEXT NOT NULL,                   -- steamgriddb|screenscraper|igdb|steam|user
  UNIQUE (game_id, kind, path)
);
CREATE TABLE folders (
  id     INTEGER PRIMARY KEY,
  name   TEXT NOT NULL,
  color  TEXT NOT NULL DEFAULT 'breeze',
  icon   TEXT,
  rule   TEXT                              -- JSON SmartRule; NULL = regular folder
);
CREATE TABLE folder_games (
  folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
  game_id   INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
  position  INTEGER NOT NULL,
  PRIMARY KEY (folder_id, game_id)
);
-- Each zoom level keeps its own arrangement.
CREATE TABLE layout (
  zoom INTEGER NOT NULL,
  item TEXT NOT NULL,                      -- JSON ItemRef
  page INTEGER NOT NULL, col INTEGER NOT NULL, row INTEGER NOT NULL,
  w INTEGER NOT NULL DEFAULT 1, h INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (zoom, item)
);
CREATE TABLE watched_roots (
  id     INTEGER PRIMARY KEY,
  path   TEXT NOT NULL UNIQUE,
  rule   TEXT NOT NULL                     -- JSON WatchRule
);
