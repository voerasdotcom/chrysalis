use crate::model::*;
use anyhow::Result;
use std::path::PathBuf;

/// Ok(vec![]) when the store is not installed.
#[cfg(windows)]
pub fn scan() -> Result<Vec<Found>> {
    use super::registry::*;
    const KEY: &str = r"SOFTWARE\WOW6432Node\GOG.com\Games";
    Ok(subkeys(HKEY_LOCAL_MACHINE, KEY)?.iter()
        .filter_map(|id| {
            let key = format!("{KEY}\\{id}");
            parse(id, |v| string(HKEY_LOCAL_MACHINE, &key, v))
        })
        .filter(|f| matches!(&f.launch.target, LaunchTarget::Exe(p) if p.is_file()))
        .collect())
}
/// Ok(vec![]) when the store is not installed.
#[cfg(not(windows))]
pub fn scan() -> Result<Vec<Found>> { Ok(vec![]) }

/// Splits a command line the way Windows programs do (quotes and backslash-escaped quotes).
fn split_args(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut started, mut slashes) = (vec![], String::new(), false, false, 0);
    for c in line.chars() {
        if c == '\\' { slashes += 1; started = true; continue }
        if c == '"' {
            cur.extend(std::iter::repeat_n('\\', slashes / 2));
            if slashes % 2 == 1 { cur.push('"') } else { quoted = !quoted }
            started = true;
        } else {
            cur.extend(std::iter::repeat_n('\\', slashes));
            if c.is_whitespace() && !quoted {
                if started { out.push(std::mem::take(&mut cur)); started = false }
            } else {
                cur.push(c);
                started = true;
            }
        }
        slashes = 0;
    }
    cur.extend(std::iter::repeat_n('\\', slashes));
    if started { out.push(cur) }
    out
}

/// One `Games\<id>` key. None for DLC and entries without a program.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse(id: &str, value: impl Fn(&str) -> Option<String>) -> Option<Found> {
    let get = |name: &str| value(name).filter(|s| !s.trim().is_empty());
    if get("dependsOn").is_some() { return None }
    let exe = PathBuf::from(get("exe")?);
    let dir = get("path").map(PathBuf::from);
    Some(Found {
        source: Source::Gog,
        source_key: id.to_owned(),
        title: get("gameName")?,
        platform: "windows".into(),
        launch: LaunchSpec {
            target: LaunchTarget::Exe(exe),
            args: get("launchParam").map(|s| split_args(&s)).unwrap_or_default(),
            cwd: get("workingDir").map(PathBuf::from).or_else(|| dir.clone()),
            pre: None, post: None,
            track_dir: dir.clone(),
            env: vec![],
        },
        install_dir: dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        let map = |pairs: &'static [(&str, &str)]| move |n: &str| pairs.iter().find(|p| p.0 == n).map(|p| p.1.to_owned());
        let f = parse("12", map(&[("gameName", "Witcher"), ("exe", r"C:\G\w.exe"), ("path", r"C:\G"), ("launchParam", r#"-a "b c" d\e"#)])).unwrap();
        assert_eq!(f.launch.args, ["-a", "b c", r"d\e"]);
        assert_eq!(f.launch.cwd, Some(PathBuf::from(r"C:\G")));
        assert!(parse("13", map(&[("gameName", "DLC"), ("exe", "x.exe"), ("dependsOn", "12")])).is_none());
        assert!(parse("14", map(&[("gameName", "No exe")])).is_none());
    }
}
