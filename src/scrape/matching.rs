//! Title matching. A wrong match is worse than none, so the threshold is high and numbers must agree.
use std::collections::HashMap;

pub const THRESHOLD: f32 = 0.85;

const ROMAN: [&str; 17] = ["ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "xi", "xii", "xiii", "xiv", "xv", "xvi", "xvii", "xviii", "xix"];
const ROMAN_VALUE: [u8; 17] = [2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 14, 15, 16, 17, 18, 19];
/// Only dropped in front of "edition": "Pokemon Gold" must keep its "gold".
const EDITIONS: [&str; 8] = ["definitive", "deluxe", "complete", "ultimate", "special", "enhanced", "gold", "anniversary"];
const SUFFIXES: [&str; 4] = [" game of year", " goty", " directors cut", " version"];

/// The letter below an accent, for lower-case letters.
pub fn unaccent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' | 'ā' => 'a',
        'è' | 'é' | 'ê' | 'ë' | 'ē' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' | 'ō' | 'ø' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        _ => c,
    }
}

/// Lower-case words without punctuation, region tags, "the" or edition suffixes; roman numerals as digits.
/// A lone "x" or "i" is left alone: "Mega Man X" is not "Mega Man 10".
pub fn normalise(title: &str) -> String {
    let mut plain = String::new();
    let mut depth = 0u32;
    for c in title.chars().flat_map(char::to_lowercase).map(unaccent) {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            '\'' | '’' | '™' | '®' | '©' => {}
            '&' => plain.push_str(" and "),
            c if c.is_alphanumeric() => plain.push(c),
            _ => plain.push(' '),
        }
    }
    let words: Vec<String> = plain.split_whitespace().filter(|w| *w != "the")
        .map(|w| ROMAN.iter().position(|r| *r == w).and_then(|i| ROMAN_VALUE.get(i)).map_or_else(|| w.to_owned(), u8::to_string))
        .collect();
    let mut s = words.join(" ");
    loop {
        let before = s.len();
        if let Some(rest) = s.strip_suffix(" edition") {
            let rest = EDITIONS.iter().find_map(|e| rest.strip_suffix(e)?.strip_suffix(' ')).unwrap_or(rest);
            s.truncate(rest.len());
        }
        if let Some(rest) = SUFFIXES.iter().find_map(|x| s.strip_suffix(x)) { s.truncate(rest.len()) }
        if s.len() == before { return s }
    }
}

fn numbers(s: &str) -> Vec<&str> {
    let mut v: Vec<&str> = s.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty()).collect();
    v.sort_unstable();
    v
}

/// 0..=1: bigram overlap of the normalised titles, zero if their numbers differ.
pub fn similarity(a: &str, b: &str) -> f32 {
    let (a, b) = (normalise(a), normalise(b));
    if a.is_empty() || b.is_empty() || numbers(&a) != numbers(&b) { return 0. }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().filter(|c| *c != ' ').collect(), b.chars().filter(|c| *c != ' ').collect());
    if a == b { return 1. }
    if a.len() < 2 || b.len() < 2 { return 0. }
    let mut seen: HashMap<(char, char), u32> = HashMap::new();
    for w in a.windows(2) { if let [x, y] = w { *seen.entry((*x, *y)).or_default() += 1 } }
    let mut shared = 0;
    for w in b.windows(2) {
        if let [x, y] = w && let Some(n) = seen.get_mut(&(*x, *y)) && *n > 0 { *n -= 1; shared += 1 }
    }
    2. * shared as f32 / (a.len() + b.len() - 2) as f32
}

/// The closest candidate at or above the threshold; the earliest wins a tie, keeping the source's ranking.
pub fn best<T>(wanted: &str, candidates: impl IntoIterator<Item = (T, String)>) -> Option<T> {
    let mut top: Option<(f32, T)> = None;
    for (item, name) in candidates {
        let score = similarity(wanted, &name);
        if score >= THRESHOLD && top.as_ref().is_none_or(|t| score > t.0) { top = Some((score, item)) }
    }
    top.map(|t| t.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_game_written_differently() {
        for (a, b) in [
            ("The Legend of Zelda: Ocarina of Time", "Legend of Zelda - Ocarina of Time (USA) [!]"),
            ("Final Fantasy VII", "FINAL FANTASY 7"),
            ("The Witcher 3: Wild Hunt - Game of the Year Edition", "The Witcher 3: Wild Hunt"),
            ("DARK SOULS™: Prepare To Die Edition", "Dark Souls: Prepare to Die"),
            ("Pokémon Emerald", "Pokemon - Emerald Version"),
            ("Ratchet & Clank", "Ratchet and Clank"),
        ] { assert!(similarity(a, b) >= THRESHOLD, "{a} / {b}: {}", similarity(a, b)) }
    }

    #[test]
    fn different_games_are_dropped() {
        for (a, b) in [("Portal", "Portal 2"), ("Final Fantasy VII", "Final Fantasy VIII"), ("Mega Man X", "Mega Man 10"),
            ("Doom", "Doom Eternal"), ("Pokemon Gold", "Pokemon"), ("Halo", "Hades"), ("", "Anything")] {
            assert!(similarity(a, b) < THRESHOLD, "{a} / {b}: {}", similarity(a, b));
        }
        assert_eq!(best("Celeste", [(1, "Celestial".to_owned()), (2, "Celeste".to_owned()), (3, "CELESTE".to_owned())]), Some(2));
        assert_eq!(best("Celeste", [(1, "Terraria".to_owned())]), None);
    }
}
