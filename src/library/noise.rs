/// Case-insensitive file-name glob (`*`, `?`) against any pattern.
pub fn is_noise(file_name: &str, patterns: &[String]) -> bool {
    let name: Vec<char> = file_name.to_lowercase().chars().collect();
    patterns.iter().any(|p| glob(&p.to_lowercase().chars().collect::<Vec<_>>(), &name))
}

/// Only the last `*` is ever retried, so there is no exponential backtracking.
fn glob(pat: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while let Some(&c) = name.get(n) {
        match pat.get(p) {
            Some('*') => { star = Some((p, n)); p += 1 }
            Some(&q) if q == '?' || q == c => { p += 1; n += 1 }
            _ => match star {
                Some((sp, sn)) => { star = Some((sp, sn + 1)); p = sp + 1; n = sn + 1 }
                None => return false,
            },
        }
    }
    pat.get(p..).is_some_and(|rest| rest.iter().all(|&c| c == '*'))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn globs() {
        let hit = |n: &str, p: &str| is_noise(n, &[p.into()]);
        assert!(hit("Unins000.EXE", "unins*.exe") && hit("vc_redist.x64.exe", "vc_redist*.exe") && hit("a.exe", "?.exe") && hit("abcbc", "*bc"));
        assert!(!hit("myconfig.exe", "config.exe") && !hit("config.exe.bak", "config.exe") && !hit("ab.exe", "?.exe"));
        assert!(!hit(&"a".repeat(5000), &format!("{}b", "*a".repeat(30))));
    }
}
