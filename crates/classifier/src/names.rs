//! Display names for tagger tags and finding characters in post text.

use std::collections::{HashMap, HashSet};

use likes_core::config::CustomCharacter;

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
                upper = ch == '.';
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

/// Lowercase words of a text, everything that is not a letter or digit splits.
fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '.')
        .map(|w| w.trim_matches('.').to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Lowercase letters and digits only: "Looking Glass" -> "lookingglass".
pub fn squash_key(s: &str) -> String {
    squash(s)
}

fn squash(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x9FFF | 0xAC00..=0xD7AF | 0xFF66..=0xFF9F))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Character {
    /// Tag key, e.g. "white_rabbit_(looking_glass)".
    pub key: String,
    pub name: String,
    pub fandom_key: Option<String>,
}

impl Character {
    pub fn fandom(&self) -> Option<String> {
        self.fandom_key.as_deref().map(fandom_name)
    }
}

struct Alias {
    words: Vec<String>,
    character: usize,
    /// Custom entries are trusted; built-in names need the fandom to be confirmed.
    custom: bool,
}

/// Character names to look for in post titles and hashtags.
pub struct NameIndex {
    characters: Vec<Character>,
    by_first_word: HashMap<String, Vec<Alias>>,
    by_squashed: HashMap<String, Vec<(usize, bool)>>,
    cjk: Vec<(String, usize)>,
    /// Fandom keys long enough to be recognized inside a community name or hashtag.
    fandom_keys: HashSet<String>,
    /// Valid fandom keys too short to look for in text ("fate").
    short_fandoms: HashSet<String>,
}

/// A character tag's last parenthetical is usually the series, but sometimes a
/// costume or variant ("1st_costume", "casual") or an ordinary word ("vampire").
/// `general`: squashed general tag names of the tagger.
pub fn is_fandom_key(key: &str, general: &HashSet<String>) -> bool {
    let k = squash(key);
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

impl NameIndex {
    pub fn new(
        character_keys: &[String],
        general: &HashSet<String>,
        custom: &[CustomCharacter],
    ) -> Self {
        let mut idx = Self {
            characters: Vec::new(),
            by_first_word: HashMap::new(),
            by_squashed: HashMap::new(),
            cjk: Vec::new(),
            fandom_keys: HashSet::new(),
            short_fandoms: HashSet::new(),
        };
        for key in character_keys {
            let (name, fandom_key) = split_character(key);
            let fandom_key = fandom_key.filter(|f| is_fandom_key(f, general));
            if let Some(f) = &fandom_key {
                if squash(f).len() >= 6 {
                    idx.fandom_keys.insert(squash(f));
                } else {
                    idx.short_fandoms.insert(squash(f));
                }
            }
            let id = idx.characters.len();
            idx.characters.push(Character { key: key.clone(), name: name.clone(), fandom_key });
            if squash(&name).len() >= 4 {
                idx.add_alias(&name, id, false);
            }
        }
        for c in custom {
            let fandom_key = (!c.fandom.is_empty()).then(|| squash(&c.fandom));
            let key = format!(
                "{}_({})",
                c.name.to_lowercase().replace(' ', "_"),
                fandom_key.clone().unwrap_or_default()
            );
            let id = idx.characters.len();
            idx.characters.push(Character { key, name: c.name.clone(), fandom_key });
            for alias in std::iter::once(&c.name).chain(&c.aliases) {
                idx.add_alias(alias, id, true);
            }
        }
        idx
    }

    fn add_alias(&mut self, alias: &str, character: usize, custom: bool) {
        if has_cjk(alias) {
            self.cjk.push((alias.to_lowercase(), character));
            return;
        }
        let w = words(alias);
        let Some(first) = w.first().cloned() else { return };
        self.by_squashed.entry(squash(alias)).or_default().push((character, custom));
        self.by_first_word.entry(first).or_default().push(Alias { words: w, character, custom });
    }

    pub fn knows_fandom(&self, key: &str) -> bool {
        let k = squash(key);
        self.fandom_keys.contains(&k) || self.short_fandoms.contains(&k)
    }

    /// Display name of the custom fandom given by the user, if any.
    fn fandom_display(&self, c: &Character, custom_fandoms: &[CustomCharacter]) -> Option<String> {
        custom_fandoms
            .iter()
            .find(|cc| cc.name == c.name && !cc.fandom.is_empty())
            .map(|cc| cc.fandom.clone())
            .or_else(|| c.fandom())
    }

    /// Fandom keys named in the text (whole words, "Looking Glass" = "lookingglass"
    /// = "#LookingGlass") or contained in the community name ("LookingGlassFans").
    pub fn fandoms_in(&self, text: &str, community: Option<&str>) -> HashSet<String> {
        let mut found = HashSet::new();
        let w = words(text);
        for i in 0..w.len() {
            let mut joined = String::new();
            for word in w.iter().skip(i).take(4) {
                joined += &squash(word);
                if self.fandom_keys.contains(&joined) {
                    found.insert(joined.clone());
                }
            }
        }
        if let Some(c) = community.map(squash) {
            found.extend(self.fandom_keys.iter().filter(|f| c.contains(f.as_str())).cloned());
        }
        found
    }

    /// Characters named in the text. Built-in names count only when their fandom
    /// is confirmed (`known_fandoms`: from recognized characters, the community or
    /// the text); names from the user's own list always count.
    pub fn find(
        &self,
        text: &str,
        community: Option<&str>,
        known_fandoms: &HashSet<String>,
    ) -> Vec<&Character> {
        let mut confirmed: HashSet<String> = known_fandoms.iter().map(|f| squash(f)).collect();
        confirmed.extend(self.fandoms_in(text, community));
        let ok = |id: usize, custom: bool| {
            custom
                || self.characters[id]
                    .fandom_key
                    .as_ref()
                    .is_some_and(|f| confirmed.contains(&squash(f)))
        };
        let mut hits: Vec<usize> = Vec::new();
        let w = words(text);
        for i in 0..w.len() {
            if let Some(list) = self.by_first_word.get(&w[i]) {
                for a in list {
                    if w.len() - i >= a.words.len()
                        && w[i..i + a.words.len()] == a.words[..]
                        && ok(a.character, a.custom)
                    {
                        hits.push(a.character);
                    }
                }
            }
        }
        for tag in text.split_whitespace().filter_map(|t| t.strip_prefix('#')) {
            if let Some(list) = self.by_squashed.get(&squash(tag)) {
                hits.extend(list.iter().filter(|(id, custom)| ok(*id, *custom)).map(|(id, _)| *id));
            }
        }
        let lower = text.to_lowercase();
        hits.extend(self.cjk.iter().filter(|(a, _)| lower.contains(a.as_str())).map(|(_, id)| *id));
        hits.sort_unstable();
        hits.dedup();
        hits.into_iter().map(|id| &self.characters[id]).collect()
    }

    pub fn character_fandom(&self, c: &Character, custom: &[CustomCharacter]) -> Option<String> {
        self.fandom_display(c, custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(custom: &[CustomCharacter]) -> NameIndex {
        let keys: Vec<String> = [
            "white_rabbit_(looking_glass)",
            "mock_turtle_(looking_glass)",
            "duchess_(looking_glass)",
            "march_hare_(looking_glass)",
            "cheshire_cat_(looking_glass)",
            "red_king_(looking_glass)",
            "t.d._tweedle_o_(looking_glass)",
            "hatsune_miku",
            "mad_cap_(looking_glass)",
            "x_(capcom)",
            "white_rabbit_(vampire)",
            "y_(1st_costume)",
            "z_(character)",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let general: HashSet<String> =
            ["vampire", "summer", "casual"].iter().map(|s| s.to_string()).collect();
        NameIndex::new(&keys, &general, custom)
    }

    fn names(v: Vec<&Character>) -> Vec<String> {
        v.into_iter().map(|c| c.name.clone()).collect()
    }

    #[test]
    fn display_names() {
        assert_eq!(
            split_character("white_rabbit_(looking_glass)"),
            ("White Rabbit".into(), Some("looking_glass".into()))
        );
        assert_eq!(split_character("t.d._tweedle_o_(looking_glass)").0, "T.D. Tweedle O");
        assert_eq!(fandom_name("looking_glass"), "Looking Glass");
        assert_eq!(fandom_name("genshin_impact"), "Genshin Impact");
        assert_eq!(pretty_tag("shared_umbrella"), "shared umbrella");
        assert_eq!(pretty_tag("^_^"), "^_^");
    }

    #[test]
    fn common_words_need_the_fandom() {
        let idx = index(&[]);
        let none = HashSet::new();
        // ordinary sentences: no fandom anywhere, nothing found
        for t in [
            "Made mock turtle soup at the lake",
            "A march hare, a duchess and a red king",
            "cheshire cat shot",
        ] {
            assert!(idx.find(t, Some("pics"), &none).is_empty(), "{t}");
        }
        // same words in a Looking Glass community or with the fandom hashtag
        assert_eq!(
            names(idx.find("Mock Turtle being itself", Some("LookingGlass"), &none)),
            ["Mock Turtle"]
        );
        assert_eq!(names(idx.find("Duchess again #lookingglass", None, &none)), ["Duchess"]);
        // or when the image already shows a character of that fandom
        let glass: HashSet<String> = ["lookingglass".to_string()].into();
        assert_eq!(
            names(idx.find("White Rabbit and March Hare", Some("rabbitmemes"), &glass)),
            ["White Rabbit", "March Hare"]
        );
        // hashtags without spaces
        assert_eq!(names(idx.find("rainy day #WhiteRabbit", None, &glass)), ["White Rabbit"]);
        // whole words only
        assert!(idx.find("duchesses", Some("lookingglass"), &none).is_empty());
    }

    #[test]
    fn fandoms_are_whole_words() {
        let idx = index(&[]);
        let f = |t: &str, c: Option<&str>| {
            let mut v: Vec<String> = idx.fandoms_in(t, c).into_iter().collect();
            v.sort();
            v
        };
        assert_eq!(f("LookingGlass Mad Cap commission", None), ["lookingglass"]); // not "capcom"
        assert_eq!(f("Looking Glass fanart", None), ["lookingglass"]);
        assert_eq!(f("rain #LookingGlass", None), ["lookingglass"]);
        assert_eq!(f("Summer pictures are here!", Some("LookingGlassFans")), ["lookingglass"]);
        assert!(f("Everyone likes the vampire Rabbit", Some("Whiterabbit")).is_empty());
        assert!(f("off character today, casual clothes, 1st costume", None).is_empty());
    }

    #[test]
    fn custom_characters_always_count() {
        let custom = vec![CustomCharacter {
            name: "Jabberwock".into(),
            fandom: "Looking Glass".into(),
            aliases: vec!["ジャバウォック".into()],
        }];
        let idx = index(&custom);
        let none = HashSet::new();
        let hits = idx.find("Jabberwock fanart", None, &none);
        assert_eq!(names(hits.clone()), ["Jabberwock"]);
        assert_eq!(idx.character_fandom(hits[0], &custom).as_deref(), Some("Looking Glass"));
        assert_eq!(names(idx.find("今日のジャバウォック #鏡の国", None, &none)), ["Jabberwock"]);
    }
}
