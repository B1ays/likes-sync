//! What is searched for: filters, suggestions and the text of the search field.

use std::collections::HashMap;

use gpui_kit::*;
use likes_core::model::{MediaQuery, TagRef};

use super::{Host, KINDS};

const PAGE: usize = 60;

pub fn toggle<H: Host>(s: &mut H, t: TagRef, cx: &mut Context<H>) {
    let lib = s.lib_mut();
    if lib.has(&t) {
        lib.filters.retain(|f| !(f.kind == t.kind && f.name.eq_ignore_ascii_case(&t.name)));
    } else {
        lib.filters.push(t);
    }
    search(s, false, cx);
}

/// Loads the first page (or the next one with `more`).
pub fn search<H: Host>(s: &mut H, more: bool, cx: &mut Context<H>) {
    let offset = if more { s.lib().items.len() } else { 0 };
    load(s, offset, PAGE, cx);
}

/// Loads everything shown now again, so the place in the list stays.
pub(super) fn reload<H: Host>(s: &mut H, cx: &mut Context<H>) {
    // 200 is the most the web API gives at once
    let limit = (s.lib().items.len() + 1).clamp(PAGE, 200);
    load(s, 0, limit, cx);
}

fn load<H: Host>(s: &mut H, offset: usize, limit: usize, cx: &mut Context<H>) {
    let more = offset > 0;
    let lib = s.lib_mut();
    lib.stale = false;
    lib.loading = true;
    lib.generation += 1;
    let generation = lib.generation;
    let query = MediaQuery {
        tags: lib.filters.clone(),
        folder: lib.folder,
        oldest_first: lib.oldest_first,
        // Keep single selections compatible with an already running older daemon.
        platform: match lib.platforms.as_slice() {
            [only] => Some(*only),
            _ => None,
        },
        platforms: lib.platforms.clone(),
        limit,
        offset,
    };
    s.search(
        query,
        cx,
        Box::new(move |s, res, cx| {
            let lib = s.lib_mut();
            if lib.generation != generation {
                return;
            }
            lib.loading = false;
            let advance = lib.viewer.as_mut().is_some_and(|v| std::mem::take(&mut v.waiting_for_next));
            if let Some(res) = res {
                let added = more && !res.items.is_empty();
                if added && let Some(v) = lib.viewer.as_mut() {
                    v.requested_page = false;
                }
                lib.total = res.total;
                if more {
                    lib.items.extend(res.items);
                } else {
                    lib.items = res.items;
                }
                if !lib.items.iter().any(|m| Some(m.id) == lib.selected) {
                    lib.selected = lib.items.first().map(|m| m.id);
                }
                if advance && added {
                    crate::viewer::go(s, 1, cx);
                }
            }
            cx.notify();
        }),
    );
}

pub fn refresh_facets<H: Host>(s: &mut H, cx: &mut Context<H>) {
    for (i, kind) in KINDS.into_iter().enumerate() {
        // every known tag, so the search field can suggest rare ones too
        s.top_tags(
            kind,
            20_000,
            cx,
            Box::new(move |s, t, cx| {
                if let Some(t) = t {
                    s.lib_mut().facets[i] = t;
                }
                cx.notify();
            }),
        );
    }
}

/// Known tags matching what is typed in the search field, best first.
/// Suggestions for the last comma-separated part of the search field.
pub(super) fn suggestions<H: Host>(s: &H, cx: &App) -> Vec<TagRef> {
    let text = s.lib().input.read(cx).value().to_string();
    matches(s, text.rsplit(',').next().unwrap_or(""), 6)
}

fn norm(x: &str) -> String {
    x.trim().to_lowercase().replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Known tags matching `q`, best first.
fn matches<H: Host>(s: &H, q: &str, limit: usize) -> Vec<TagRef> {
    let q = norm(q);
    if q.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(u8, u64, TagRef)> = Vec::new();
    for (i, list) in s.lib().facets.iter().enumerate() {
        for t in list {
            let name = t.name.to_lowercase();
            let rank = if name == q {
                0
            } else if name.starts_with(&q) {
                1
            } else if name.split([' ', '_', '(', '-']).any(|w| w.starts_with(&q)) {
                2
            } else if q.chars().count() >= 4 && name.contains(&q) {
                3
            } else {
                continue;
            };
            let r = TagRef { kind: KINDS[i], name: t.name.clone() };
            if !s.lib().has(&r) {
                out.push((rank, t.files, r));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    out.into_iter().take(limit).map(|(_, _, r)| r).collect()
}

/// Turns typed text into tags: parts split by commas, and inside a part the
/// longest runs of words that name a known tag ("white rabbit rain" gives
/// White Rabbit and rain). A word that names nothing exactly takes the best
/// match that starts with it; words matching nothing are returned as text.
pub(super) fn parse_query<H: Host>(s: &H, text: &str) -> (Vec<TagRef>, String) {
    let mut exact: HashMap<String, TagRef> = HashMap::new();
    for (i, list) in s.lib().facets.iter().enumerate() {
        for t in list {
            exact.entry(norm(&t.name)).or_insert_with(|| TagRef { kind: KINDS[i], name: t.name.clone() });
        }
    }
    let (mut tags, rest) = parse_with(text, &exact, |w| matches(s, w, 1).into_iter().next());
    tags.retain(|t| !s.lib().has(t));
    (tags, rest)
}

fn parse_with(text: &str, exact: &HashMap<String, TagRef>, fallback: impl Fn(&str) -> Option<TagRef>) -> (Vec<TagRef>, String) {
    let mut tags: Vec<TagRef> = Vec::new();
    let mut rest: Vec<String> = Vec::new();
    let add = |t: TagRef, tags: &mut Vec<TagRef>| {
        if !tags.iter().any(|x| x.kind == t.kind && x.name == t.name) {
            tags.push(t);
        }
    };
    for part in text.split(',') {
        let part = norm(part);
        if part.is_empty() {
            continue;
        }
        let words: Vec<&str> = part.split(' ').collect();
        let mut i = 0;
        while i < words.len() {
            let found = (i + 1..=words.len().min(i + 6)).rev().find_map(|j| exact.get(&words[i..j].join(" ")).map(|t| (j, t.clone())));
            match found {
                Some((j, t)) => {
                    add(t, &mut tags);
                    i = j;
                }
                None => {
                    match fallback(words[i]).filter(|_| words[i].chars().count() >= 3) {
                        Some(t) => add(t, &mut tags),
                        None => rest.push(words[i].to_string()),
                    }
                    i += 1;
                }
            }
        }
    }
    (tags, rest.join(" "))
}

/// Called from render, which has the window: adds the tag chosen in the search field.
pub(super) fn pick<H: Host>(s: &mut H, t: TagRef, window: &mut Window, cx: &mut Context<H>) {
    // a suggestion replaces the part being typed; earlier comma-separated parts stay
    let text = s.lib().input.read(cx).value().to_string();
    let keep = text.rsplit_once(',').map(|(a, _)| format!("{}, ", a.trim_end())).unwrap_or_default();
    let (mut tags, rest) = parse_query(s, keep.trim_end_matches([',', ' ']));
    tags.push(t);
    add_tags(s, tags, rest, window, cx);
}

pub(super) fn add_tags<H: Host>(s: &mut H, tags: Vec<TagRef>, rest: String, window: &mut Window, cx: &mut Context<H>) {
    let input = s.lib().input.clone();
    input.update(cx, |i, cx| i.set_value(rest, window, cx));
    let lib = s.lib_mut();
    for t in tags {
        if !lib.has(&t) {
            lib.filters.push(t);
        }
    }
    search(s, false, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use likes_core::model::TagKind;

    #[::std::prelude::v1::test]
    fn several_tags_in_one_line() {
        let tag = |kind, name: &str| TagRef { kind, name: name.into() };
        let mut exact = HashMap::new();
        for t in [tag(TagKind::Character, "White Rabbit"), tag(TagKind::General, "rain"), tag(TagKind::General, "long hair"), tag(TagKind::General, "hair")] {
            exact.insert(norm(&t.name), t);
        }
        let fallback = |w: &str| (w == "umbre").then(|| tag(TagKind::General, "umbrella"));
        let (tags, rest) = parse_with("White rabbit rain long_hair", &exact, fallback);
        let names: Vec<_> = tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["White Rabbit", "rain", "long hair"]);
        assert_eq!(rest, "");
        let (tags, rest) = parse_with("rain, umbre, qwerty", &exact, fallback);
        let names: Vec<_> = tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["rain", "umbrella"]);
        assert_eq!(rest, "qwerty");
    }
}
