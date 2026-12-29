//! Display names for tagger tags.

use std::collections::HashSet;

/// Fandom keys from character tags whose title case reads badly.
const FANDOM_NAMES: &[(&str, &str)] = &[
    ("kancolle", "Kantai Collection"),
    ("umamusume", "Uma Musume"),
    ("azur_lane", "Azur Lane"),
    ("idolmaster", "The Idolmaster"),
    ("touhou", "Touhou Project"),
    ("fate", "Fate"),
    ("pokemon", "Pokémon"),
    ("jojo", "JoJo's Bizarre Adventure"),
    ("vocaloid", "Vocaloid"),
    ("hololive", "Hololive"),
    ("nikke", "Goddess of Victory: Nikke"),
];

/// "long_hair" -> "long hair"; emoticon tags like "^_^" stay as they are.
pub fn pretty_tag(raw: &str) -> String {
    if raw.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
        return raw.to_string();
    }
    raw.replace('_', " ")
}

fn title_case(s: &str) -> String {
    s.split(' ')
        .filter(|w| !w.is_empty())
        .map(|w| {
            // capital after a dot too: "t.d." -> "T.D."
            let mut out = String::with_capacity(w.len());
            let mut upper = true;
            for ch in w.chars() {
                if upper {
                    out.extend(ch.to_uppercase());
                } else {
                    out.push(ch);
                }
                upper = matches!(ch, '.' | '/');
            }
            out
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn fandom_name(key: &str) -> String {
    FANDOM_NAMES
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, n)| n.to_string())
        .unwrap_or_else(|| title_case(&key.replace('_', " ")))
}

/// "white_rabbit_(looking_glass)" -> ("White Rabbit", Some("looking_glass")).
pub fn split_character(key: &str) -> (String, Option<String>) {
    if let Some(stripped) = key.strip_suffix(')')
        && let Some(i) = stripped.rfind("_(")
    {
        let fandom = &stripped[i + 2..];
        // nested qualifiers: "saber_(fate)_(cosplay)" etc. keep the last one
        return (title_case(&key[..i].replace('_', " ")), Some(fandom.to_string()));
    }
    (title_case(&key.replace('_', " ")), None)
}

/// The fandom of a tag that names the source of a picture, with the same key as the one
/// found in character names. None for a picture with no source.
pub fn source_fandom(tag: &str) -> Option<&str> {
    Some(match tag {
        "original" => return None,
        "kantai_collection" => "kancolle",
        "goddess_of_victory:_nikke" => "nikke",
        "jojo_no_kimyou_na_bouken" => "jojo",
        _ => tag.strip_suffix("_(series)").unwrap_or(tag),
    })
}

/// Lowercase letters and digits only: "Looking Glass" -> "lookingglass".
pub fn squash_key(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// A character tag's last parenthetical is usually the series, but sometimes a
/// costume or variant ("1st_costume", "casual") or an ordinary word ("vampire").
/// `general`: squashed general tag names of the tagger.
pub fn is_fandom_key(key: &str, general: &HashSet<String>) -> bool {
    let k = squash_key(key);
    k.len() >= 3
        && !general.contains(&k)
        && !["costume", "uniform", "outfit", "form", "version", "style", "alter"]
            .iter()
            .any(|w| k.ends_with(w))
        && ![
            "character",
            "female",
            "male",
            "human",
            "cosplay",
            "official",
            "anime",
            "manga",
            "game",
        ]
        .contains(&k.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names() {
        assert_eq!(
            split_character("white_rabbit_(looking_glass)"),
            ("White Rabbit".into(), Some("looking_glass".into()))
        );
        assert_eq!(split_character("t.d._tweedle_o_(looking_glass)").0, "T.D. Tweedle O");
        assert_eq!(fandom_name("looking_glass"), "Looking Glass");
        assert_eq!(fandom_name("genshin_impact"), "Genshin Impact");
        assert_eq!(fandom_name("looking_glass/tea_party"), "Looking Glass/Tea Party");
        assert_eq!(source_fandom("looking_glass_(series)"), Some("looking_glass"));
        assert_eq!(source_fandom("kantai_collection"), Some("kancolle"));
        assert_eq!(source_fandom("original"), None);
        assert_eq!(pretty_tag("shared_umbrella"), "shared umbrella");
        assert_eq!(pretty_tag("^_^"), "^_^");
    }

    #[test]
    fn a_costume_or_a_plain_word_is_not_a_fandom() {
        let general: HashSet<String> = ["vampire", "casual"].map(String::from).into();
        assert!(is_fandom_key("looking_glass", &general));
        for key in ["vampire", "casual", "1st_costume", "character", "x"] {
            assert!(!is_fandom_key(key, &general), "{key}");
        }
    }
}
