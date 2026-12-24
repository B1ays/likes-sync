//! Finding words in the text read from pictures. The reader makes mistakes and drops
//! spaces, so a phrase is looked for letter by letter and a few wrong letters are allowed.

use std::ops::Range;

/// Japanese, Chinese and Korean: written without spaces between words.
pub fn is_wide(c: char) -> bool {
    matches!(c, '\u{3005}'..='\u{3007}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}')
}

struct Letter {
    c: char,
    /// Where it stands in the original text.
    at: Range<usize>,
    /// A word may start here.
    start: bool,
}

/// Letters and digits only, small, without the differences nobody types.
fn letters(text: &str) -> Vec<Letter> {
    let mut out: Vec<Letter> = Vec::new();
    let mut start = true;
    for (i, c) in text.char_indices() {
        // full-width Latin letters and digits
        let c0 = if ('\u{ff01}'..='\u{ff5e}').contains(&c) {
            char::from_u32(c as u32 - 0xfee0).unwrap_or(c)
        } else {
            c
        };
        let wide = is_wide(c0);
        if matches!(c0, '\'' | '’' | '`') {
            continue; // "let's" is found as "lets"
        }
        // the long vowel mark is part of a word, though not a letter
        if !c0.is_alphanumeric() && !wide {
            start = true;
            continue;
        }
        for l in c0.to_lowercase() {
            let l = plain(l);
            out.push(Letter { c: l, at: i..i + c.len_utf8(), start: start || wide });
            start = false;
        }
        start = wide;
    }
    out
}

/// Letters with accents without them.
fn plain(c: char) -> char {
    match c {
        'à'..='å' | 'ā' => 'a',
        'ç' | 'č' | 'ć' => 'c',
        'è'..='ë' | 'ē' | 'ę' => 'e',
        'ì'..='ï' | 'ī' => 'i',
        'ñ' | 'ń' => 'n',
        'ò'..='ö' | 'ō' => 'o',
        'ù'..='ü' | 'ū' => 'u',
        'ý' | 'ÿ' => 'y',
        'š' | 'ś' => 's',
        'ž' | 'ź' | 'ż' => 'z',
        'ё' => 'е',
        c => c,
    }
}

/// How many wrong, missing or extra letters are forgiven.
fn slack(query: &[Letter]) -> usize {
    if query.iter().any(|l| is_wide(l.c)) {
        return usize::from(query.len() >= 5);
    }
    match query.len() {
        0..=5 => 0,
        6..=10 => 1,
        11..=16 => 2,
        _ => 3,
    }
}

/// The text has something to search for.
pub fn searchable(query: &str) -> bool {
    !letters(query).is_empty()
}

/// Where `text` has `query`, as a range of bytes. Words are found by their beginning,
/// long ones also inside a word, as the reader glues words together.
pub fn find(text: &str, query: &str) -> Option<Range<usize>> {
    let q = letters(query);
    if q.is_empty() {
        return None;
    }
    let t = letters(text);
    let range = |a: usize, b: usize| t[a].at.start..t[b - 1].at.end;
    let mut exact =
        t.windows(q.len()).enumerate().filter(|(_, w)| w.iter().zip(&q).all(|(a, b)| a.c == b.c));
    let at_start = exact.clone().find(|(_, w)| w[0].start);
    let anywhere = if q.len() >= 5 { exact.next() } else { None };
    if let Some((i, _)) = at_start.or(anywhere) {
        return Some(range(i, i + q.len()));
    }
    let slack = slack(&q);
    if slack == 0 {
        return None;
    }
    let mut best: Option<(usize, usize, usize)> = None;
    // the first letter has to be right: "hungry" is not "angry"
    for i in (0..t.len()).filter(|&i| t[i].start && t[i].c == q[0].c) {
        let window = &t[i..(i + q.len() + slack).min(t.len())];
        // edit distance from the query to every beginning of the window
        let mut row: Vec<usize> = (0..=window.len()).collect();
        for (qi, ql) in q.iter().enumerate() {
            let mut diagonal = std::mem::replace(&mut row[0], qi + 1);
            for (ti, tl) in window.iter().enumerate() {
                let cost = diagonal + usize::from(ql.c != tl.c);
                diagonal = row[ti + 1];
                row[ti + 1] = cost.min(diagonal + 1).min(row[ti] + 1);
            }
        }
        // of equally good ends, the one at the end of a word
        let word_end = |n: usize| i + n >= t.len() || t[i + n].start;
        let end = (1..row.len()).min_by_key(|&n| (row[n], !word_end(n), n.abs_diff(q.len())));
        if let Some(n) = end.filter(|&n| row[n] <= slack && best.is_none_or(|b| row[n] < b.0)) {
            best = Some((row[n], i, i + n));
        }
    }
    best.map(|(_, a, b)| range(a, b))
}

/// One line of `text` around what `query` finds, and the found part in it.
pub fn snippet(text: &str, query: &str) -> Option<(String, Range<usize>)> {
    const BEFORE: usize = 12;
    const AFTER: usize = 60;
    let hit = find(text, query)?;
    let line = text[..hit.start].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[line..hit.start];
    let mut from = line;
    if before.chars().count() > BEFORE {
        let cut = before.char_indices().rev().nth(BEFORE - 1).map_or(0, |(i, _)| i);
        // not in the middle of a word when there is a space to cut at
        from += before[cut..].find(' ').map_or(cut, |i| cut + i + 1);
    }
    let to = text[hit.end..].char_indices().nth(AFTER).map_or(text.len(), |(i, _)| hit.end + i);
    let mark = if from > line { "…" } else { "" };
    let shown = format!("{mark}{}", text[from..to].replace('\n', " "));
    let start = mark.len() + hit.start - from;
    Some((shown, start..start + hit.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit<'a>(text: &'a str, q: &str) -> Option<&'a str> {
        find(text, q).map(|r| &text[r])
    }

    #[test]
    fn finds_words_whatever_their_case() {
        let t = "SO HUNGRY, LET'S GO EAT\nBut we just had lunch...";
        assert_eq!(hit(t, "hungry"), Some("HUNGRY"));
        assert_eq!(hit(t, "hungry lets"), Some("HUNGRY, LET'S"));
        assert_eq!(hit(t, "hun"), Some("HUN"));
        assert_eq!(hit(t, "Lunch"), Some("lunch"));
        assert_eq!(hit(t, "eat but"), Some("EAT\nBut"));
        assert_eq!(hit(t, "ungry"), Some("UNGRY"));
        assert_eq!(hit(t, "unch"), None);
        assert_eq!(hit(t, ""), None);
        assert_eq!(hit(t, "?!"), None);
        assert_eq!(hit("", "a"), None);
    }

    #[test]
    fn forgives_reading_mistakes() {
        assert_eq!(hit("so hungery now", "hungry"), Some("hungery"));
        assert_eq!(hit("so hunqry now", "hungry"), Some("hunqry"));
        assert_eq!(hit("let'sgoeat", "goeat"), Some("goeat"));
        assert_eq!(hit("do not reuploadmy art", "reupload my art"), Some("reuploadmy art"));
        assert_eq!(hit("so angry", "hungry"), None);
        assert_eq!(hit("a mouse", "house"), None);
        assert_eq!(hit("education", "cat"), None);
    }

    #[test]
    fn snippet_shows_the_found_part() {
        let show = |t: &str, q: &str| {
            snippet(t, q).map(|(s, r)| {
                let hit = s[r].to_string();
                (s, hit)
            })
        };
        assert_eq!(
            show("one\nso hungry now\ntwo", "hungry"),
            Some(("so hungry now two".into(), "hungry".into()))
        );
        assert_eq!(
            show("this is a long story about a hungry horse", "hungry"),
            Some(("…about a hungry horse".into(), "hungry".into()))
        );
        assert_eq!(
            show("ずっと前からあなたのことが好きでした", "好き"),
            Some(("…っと前からあなたのことが好きでした".into(), "好き".into()))
        );
        assert_eq!(show("one\ntwo", "one two"), Some(("one two".into(), "one two".into())));
        assert_eq!(show("one", "two"), None);
    }

    #[test]
    fn other_scripts() {
        assert_eq!(hit("お腹すいた！", "すいた"), Some("すいた"));
        assert_eq!(hit("お腹すいた！", "腹"), Some("腹"));
        assert_eq!(hit("トレーナーさん", "トレーナー"), Some("トレーナー"));
        assert_eq!(hit("Ещё чуть-чуть", "еще"), Some("Ещё"));
        assert_eq!(hit("Está aquí", "esta aqui"), Some("Está aquí"));
        assert_eq!(hit("ＧＯ！", "go"), Some("ＧＯ"));
        assert!(searchable("腹") && !searchable("«»"));
    }
}
