//! New versions of the program: their numbers and what is written about them.

use crate::i18n::Lang;

/// Where the packages are.
pub const PAGE: &str = "https://github.com/B1ays/likes-sync/releases";

/// "v0.4.0" or "0.4.0" as numbers to compare. None for anything else, a test version
/// ("0.4.0-rc1") too.
pub fn version(tag: &str) -> Option<(u32, u32, u32)> {
    let tag = tag.trim();
    let mut parts = tag
        .strip_prefix('v')
        .unwrap_or(tag)
        .split('.')
        .map(|n| n.bytes().all(|b| b.is_ascii_digit()).then(|| n.parse().ok()).flatten());
    let found = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(found)
}

/// Starts the second half of a description, the Russian one.
const RUSSIAN: &str = "# Русский";

/// Parts about installing by hand: of no use inside the program.
const BY_HAND: [&str; 4] =
    ["updating from", "which file to take", "обновление с", "какой файл скачать"];

/// The level and the text of a heading.
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let text = line[level..].strip_prefix(' ')?;
    (1..=6).contains(&level).then_some((level, text.trim()))
}

/// The description of a release as the program shows it: in one language, without the
/// parts about installing by hand, pictures and HTML. One that is not made of two halves
/// stays whole.
pub fn notes(body: &str, lang: Lang) -> String {
    let lines: Vec<&str> = body.lines().collect();
    let half = match (lines.iter().position(|l| l.trim_end() == RUSSIAN), lang) {
        (Some(at), Lang::Ru) => &lines[at + 1..],
        (Some(at), Lang::En) => &lines[..at],
        (None, _) => &lines[..],
    };
    let mut out: Vec<String> = Vec::new();
    let mut skipped = None;
    let mut code = false;
    for line in half {
        if line.trim_start().starts_with("```") {
            code = !code;
        }
        if let Some((level, text)) = heading(line).filter(|_| !code) {
            if skipped.is_some_and(|s| level <= s) {
                skipped = None;
            }
            let text = text.to_lowercase();
            if skipped.is_none() && BY_HAND.iter().any(|start| text.starts_with(start)) {
                skipped = Some(level);
            }
        }
        // the link to the other half, at the top
        if skipped.is_some() || line.starts_with("[Русский](#") {
            continue;
        }
        out.push(if code { line.to_string() } else { plain(line) });
    }
    let text = out.join("\n");
    // the line between the halves
    text.trim().trim_end_matches("---").trim().to_string()
}

/// A line without pictures and HTML tags; what is in `code` stays.
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let skip = match c {
            '`' => {
                let ticks = rest.bytes().take_while(|b| *b == b'`').count();
                let end = rest[ticks..].find(&rest[..ticks]).map_or(ticks, |e| e + 2 * ticks);
                out.push_str(&rest[..end]);
                end
            }
            '!' if rest.starts_with("![") => {
                match rest.find("](").and_then(|m| Some(m + rest[m..].find(')')? + 1)) {
                    Some(end) => end,
                    None => {
                        out.push(c);
                        1
                    }
                }
            }
            '<' if rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || "/!".contains(c)) => {
                let end = rest.find('>').map_or(rest.len(), |e| e + 1);
                // <https://…> is a link, not a tag
                if rest[..end].contains("://") && !rest[..end].contains(' ') {
                    out.push_str(&rest[..end]);
                }
                end
            }
            _ => {
                out.push(c);
                c.len_utf8()
            }
        };
        rest = &rest[skip..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert_eq!(version("v0.4.10"), Some((0, 4, 10)));
        assert!(version("0.10.0") > version("0.9.9"));
        for wrong in ["", "v1", "1.2", "1.2.3.4", "1.2.3-rc1", "1.+2.3", "1..3", "latest"] {
            assert_eq!(version(wrong), None, "{wrong}");
        }
    }

    const BODY: &str = "[Русский](#русский)\r\n\r\n### New\r\n\r\n- **Albums.** Text.\r\n\r\n\
        ### Updating from 0.3.0\r\n\r\n- Quit first.\r\n\r\n## Which file to take\r\n\r\n| a | b |\r\n\r\n\
        ---\r\n\r\n# Русский\r\n\r\n### Новое\r\n\r\n- **Альбомы.** Текст.\r\n\r\n\
        ### Обновление с 0.3.0\r\n\r\n- Закройте.\r\n\r\n### Исправлено\r\n\r\n- Окно.\r\n\r\n\
        ## Какой файл скачать\r\n\r\n| а | б |\r\n";

    #[test]
    fn a_description_is_shown_in_one_language() {
        assert_eq!(notes(BODY, Lang::En), "### New\n\n- **Albums.** Text.");
        assert_eq!(
            notes(BODY, Lang::Ru),
            "### Новое\n\n- **Альбомы.** Текст.\n\n### Исправлено\n\n- Окно."
        );
        assert_eq!(notes("Just a line.", Lang::Ru), "Just a line.");
        assert_eq!(notes("", Lang::Ru), "");
    }

    #[test]
    fn pictures_and_html_are_left_out() {
        let shown = |line| notes(line, Lang::En);
        assert_eq!(shown("a <b>c</b> <img src=x> ![d](https://e/f.png)g"), "a c  g");
        assert_eq!(shown("`<id>` and 1 < 2 <!-- no -->"), "`<id>` and 1 < 2");
        assert_eq!(shown("<https://example.com/a>"), "<https://example.com/a>");
        assert_eq!(shown("```\n# <id>\n```"), "```\n# <id>\n```");
        assert_eq!(shown("open ![a `b"), "open ![a `b");
    }
}
