//! Screenshots for the Picnic Pod, matched to games by Steam appid or file name.
use crate::model::*;
use std::{collections::HashMap, path::{Path, PathBuf}, time::SystemTime};

const MAX: usize = 5000;

fn images(dir: &Path, out: &mut Vec<(PathBuf, SystemTime)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if out.len() >= MAX { return }
        let p = e.path();
        let ok = p.extension().is_some_and(|x| ["png", "jpg", "jpeg", "webp"].iter().any(|k| x.eq_ignore_ascii_case(k)));
        if ok && let Ok(t) = e.metadata().and_then(|m| m.modified()) { out.push((p, t)) }
    }
}

fn norm(s: &str) -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() }

/// `dirs` are plain folders (Game Bar captures, Pictures); `steam_userdata` is Steam's userdata folder.
pub fn collect(dirs: &[PathBuf], steam_userdata: Option<&Path>, games: &[Game]) -> Vec<(Option<GameId>, Vec<PathBuf>)> {
    let mut by: HashMap<Option<GameId>, Vec<(PathBuf, SystemTime)>> = HashMap::new();
    let steam: HashMap<&str, GameId> = games.iter().filter(|g| g.source == Source::Steam).map(|g| (g.source_key.as_str(), g.id)).collect();
    for user in steam_userdata.into_iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten() {
        for app in std::fs::read_dir(user.path().join("760/remote")).into_iter().flatten().flatten() {
            let Some(id) = app.file_name().to_str().and_then(|a| steam.get(a)).copied() else { continue };
            images(&app.path().join("screenshots"), by.entry(Some(id)).or_default());
        }
    }
    // Longest title first, so "Portal 2 ..." is not filed under "Portal".
    let mut names: Vec<(String, GameId)> = games.iter().map(|g| (norm(&g.title), g.id)).filter(|(n, _)| n.len() >= 3).collect();
    names.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
    for d in dirs {
        let mut v = vec![];
        images(d, &mut v);
        for (p, t) in v {
            let n = norm(&p.file_stem().unwrap_or_default().to_string_lossy());
            by.entry(names.iter().find(|(t, _)| n.starts_with(t)).map(|(_, id)| *id)).or_default().push((p, t));
        }
    }
    let mut out: Vec<_> = by.into_iter().filter(|(_, v)| !v.is_empty()).map(|(id, mut v)| { v.sort_by_key(|(_, t)| std::cmp::Reverse(*t)); (id, v) }).collect();
    out.sort_by_key(|(id, v)| (id.is_none(), std::cmp::Reverse(v[0].1)));
    out.into_iter().map(|(id, v)| (id, v.into_iter().map(|(p, _)| p).collect())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_appid_and_longest_title() {
        let mut db = crate::db::Db::memory().unwrap();
        let f = |k: &str, t: &str| Found { source: Source::Steam, source_key: k.into(), title: t.into(), platform: "windows".into(), install_dir: None,
            launch: LaunchSpec { target: LaunchTarget::Shell(String::new()), args: vec![], cwd: None, pre: None, post: None, track_dir: None, env: vec![] } };
        db.upsert_scan(&[f("400", "Portal"), f("620", "Portal 2")], &[Source::Steam], &[]).unwrap();
        let games = db.games().unwrap();
        let t = tempfile::tempdir().unwrap();
        let s = t.path().join("u/1/760/remote/400/screenshots");
        std::fs::create_dir_all(&s).unwrap();
        std::fs::create_dir_all(t.path().join("cap")).unwrap();
        for p in [s.join("a.jpg"), t.path().join("cap/Portal 2 12_1_2026.png"), t.path().join("cap/random.png"), t.path().join("cap/x.txt")] { std::fs::write(p, "x").unwrap() }
        let v = collect(&[t.path().join("cap")], Some(&t.path().join("u")), &games);
        let n = |title: &str| v.iter().find(|(id, _)| id.is_some_and(|i| games.iter().any(|g| g.id == i && g.title == title))).map_or(0, |(_, v)| v.len());
        assert_eq!((n("Portal"), n("Portal 2")), (1, 1));
        assert_eq!(v.last().unwrap().0, None);
    }
}
