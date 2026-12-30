//! What is searched for: filters, suggestions and the text of the search field.

use std::collections::HashMap;

use gpui_kit::*;
use likes_core::model::{MediaQuery, Platform, TagRef};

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

/// Shows the files of one service and nothing else.
pub fn show_service<H: Host>(s: &mut H, platform: Platform, cx: &mut Context<H>) {
    let lib = s.lib_mut();
    lib.forget_similar();
    lib.filters.clear();
    lib.texts.clear();
    lib.folder = None;
    lib.viewer = None;
    lib.sheet = None;
    lib.platforms = vec![platform];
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
    // there are at most a hundred similar ones: they come all at once
    let (offset, limit) = if s.lib().similar.is_some() { (0, 200) } else { (offset, limit) };
    let more = offset > 0;
    let ready = s.preparing().map_or(0, |(ready, _)| ready);
    let lib = s.lib_mut();
    if let Some(similar) = &mut lib.similar {
        similar.searched_at = ready;
    }
    lib.stale = false;
    lib.loading = true;
    lib.generation += 1;
    let generation = lib.generation;
    let query = MediaQuery {
        tags: lib.filters.clone(),
        text: lib.texts.clone(),
        folder: lib.folder,
        oldest_first: lib.oldest_first,
        // Keep single selections compatible with an already running older daemon.
        platform: match lib.platforms.as_slice() {
            [only] => Some(*only),
            _ => None,
        },
        platforms: lib.platforms.clone(),
        similar_to: lib.similar_to(),
        description: lib.described().map(Into::into),
        by_date: lib.by_date,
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
            let advance =
                lib.viewer.as_mut().is_some_and(|v| std::mem::take(&mut v.waiting_for_next));
            if let Some(res) = res {
                let added = more && !res.items.is_empty();
                if added && let Some(v) = lib.viewer.as_mut() {
                    v.requested_page = false;
                }
                lib.total = res.total;
                if let Some(similar) = &mut lib.similar {
                    similar.found(res.similar.unwrap_or_default(), res.suggested);
                    lib.items = similar.unfold(res.items);
                    lib.total = lib.items.len() as u64;
                } else if more {
                    lib.items.extend(res.items);
                } else {
                    lib.items = res.items;
                }
                if lib.selected.is_none_or(|id| lib.file(id).is_none()) {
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

/// The phrase being typed, when the text on some pictures has it, and how many do.
pub(super) fn text_suggestion<H: Host>(s: &H, cx: &App) -> Option<(String, u64)> {
    let typed = phrase(&s.lib().input.read(cx).value());
    s.lib().text_hits.clone().filter(|(q, n)| *n > 0 && *q == typed && !s.lib().texts.contains(q))
}

/// Everything typed, when pictures can be looked for by it as by a description.
pub(super) fn words_suggestion<H: Host>(s: &H, cx: &App) -> Option<String> {
    let words = words(&s.lib().input.read(cx).value());
    let enough = words.chars().filter(|c| c.is_alphabetic()).nth(1).is_some()
        || words.chars().any(likes_core::text::is_wide);
    (s.finds_described() && enough && s.lib().described() != Some(&words)).then_some(words)
}

/// A line of the list under the search field.
#[derive(Clone, PartialEq)]
pub(super) enum Suggestion {
    /// Everything typed as a description of the picture.
    Words(String),
    /// The typed phrase as text on the pictures.
    Text(String),
    Tag(TagRef),
}

/// The list under the search field, from the top down.
fn listed<H: Host>(s: &H, cx: &App) -> Vec<Suggestion> {
    let words = words_suggestion(s, cx).map(Suggestion::Words);
    let text = text_suggestion(s, cx).map(|(phrase, _)| Suggestion::Text(phrase));
    words
        .into_iter()
        .chain(text)
        .chain(suggestions(s, cx).into_iter().map(Suggestion::Tag))
        .collect()
}

/// An arrow in the search field: the next suggestion down or up. Past either end none is
/// chosen, so Enter works on the typed text again.
pub(super) fn step_suggestion<H: Host>(s: &mut H, down: bool, cx: &mut Context<H>) {
    let list = listed(s, cx);
    if list.is_empty() {
        return;
    }
    let at = s.lib().reached.as_ref().and_then(|r| list.iter().position(|x| x == r));
    let next = match (at, down) {
        (None, true) => Some(0),
        (None, false) => Some(list.len() - 1),
        (Some(i), true) => Some(i + 1),
        (Some(i), false) => i.checked_sub(1),
    };
    let lib = s.lib_mut();
    lib.reached = next.and_then(|i| list.get(i).cloned());
    lib.list_closed = false;
    cx.stop_propagation();
    cx.notify();
}

/// Escape in the search field: closes the list. With no list the key goes on and leaves
/// the field.
pub(super) fn close_suggestions<H: Host>(s: &mut H, cx: &mut Context<H>) {
    if s.lib().list_closed || listed(s, cx).is_empty() {
        return;
    }
    let lib = s.lib_mut();
    lib.list_closed = true;
    lib.reached = None;
    cx.stop_propagation();
    cx.notify();
}

/// Enter in the search field: takes the suggestion the arrows have reached. Without one
/// the key goes on to the field.
pub(super) fn take_suggestion<H: Host>(s: &mut H, cx: &mut Context<H>) {
    let Some(reached) = s.lib_mut().reached.take() else { return };
    // the list may have changed since
    if !listed(s, cx).contains(&reached) {
        return;
    }
    match reached {
        Suggestion::Words(words) => s.lib_mut().pick_words = Some(words),
        Suggestion::Text(phrase) => s.lib_mut().pick_text = Some(phrase),
        Suggestion::Tag(t) => s.lib_mut().pick = Some(t),
    }
    cx.stop_propagation();
    cx.notify();
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The last comma-separated part of the search field.
fn phrase(text: &str) -> String {
    words(text.rsplit(',').next().unwrap_or(""))
}

/// Whether pictures with this phrase are looked for while it is typed.
fn counted(phrase: &str) -> bool {
    let long_enough = phrase.chars().count() >= 2 || phrase.chars().any(likes_core::text::is_wide);
    long_enough && likes_core::text::searchable(phrase)
}

/// Asks how many pictures have the typed phrase in their text.
pub(super) fn count_text<H: Host>(s: &mut H, cx: &mut Context<H>) {
    let q = phrase(&s.lib().input.read(cx).value());
    if !counted(&q) {
        s.lib_mut().text_hits = None;
        return;
    }
    let query = MediaQuery {
        text: vec![q.clone()],
        similar_to: s.lib().similar_to(),
        description: s.lib().described().map(Into::into),
        limit: 1,
        ..Default::default()
    };
    s.search(
        query,
        cx,
        Box::new(move |s, res, cx| {
            // the answer to an older phrase is of no use
            let typed = s.lib().input.read(cx).value().to_string();
            if phrase(&typed) == q {
                let n = res.map_or(0, |r| r.total);
                s.lib_mut().text_hits = Some((q, n));
                if std::mem::take(&mut s.lib_mut().entered) {
                    enter(s, &typed);
                }
                cx.notify();
            }
        }),
    );
}

/// Enter in the search field: the known tags in it, or the whole phrase as text on the
/// pictures when it is there or no tag matches. When neither gives anything, it is a
/// description of the picture.
pub(super) fn enter<H: Host>(s: &mut H, text: &str) {
    let (tags, rest) = parse_query(s, text);
    let typed = phrase(text);
    let hits = s.lib().text_hits.as_ref().filter(|(q, _)| *q == typed).map(|(_, n)| *n);
    let on_pictures = hits.is_some_and(|n| n > 0);
    let described = s.finds_described() && tags.is_empty() && !rest.is_empty() && !on_pictures;
    let lib = s.lib_mut();
    if described && hits.is_none() && counted(&typed) {
        // not known yet whether pictures have this text: decided when the answer comes
        lib.entered = true;
    } else if described {
        lib.pick_words = Some(words(text));
    } else if !rest.is_empty()
        && (on_pictures || tags.is_empty())
        && likes_core::text::searchable(&typed)
    {
        lib.pick_text = Some(typed);
    } else if !tags.is_empty() {
        lib.pending = Some((tags, rest));
    }
}

/// Called from render, which has the window: looks for the phrase on the pictures.
pub(super) fn pick_text<H: Host>(
    s: &mut H,
    phrase: String,
    window: &mut Window,
    cx: &mut Context<H>,
) {
    let (tags, rest) = before_last_part(s, cx);
    let lib = s.lib_mut();
    lib.text_hits = None;
    if !lib.texts.contains(&phrase) {
        lib.texts.push(phrase);
    }
    add_tags(s, tags, rest, window, cx);
}

pub(super) fn remove_text<H: Host>(s: &mut H, phrase: &str, cx: &mut Context<H>) {
    s.lib_mut().texts.retain(|t| t != phrase);
    search(s, false, cx);
}

/// Tags and unknown words typed before the last comma: a suggestion replaces only
/// what comes after it.
fn before_last_part<H: Host>(s: &H, cx: &App) -> (Vec<TagRef>, String) {
    let text = s.lib().input.read(cx).value().to_string();
    parse_query(s, text.rsplit_once(',').map_or("", |(a, _)| a))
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
    for (i, list) in s.lib().tags().iter().enumerate() {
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
    for (i, list) in s.lib().tags().iter().enumerate() {
        for t in list {
            exact
                .entry(norm(&t.name))
                .or_insert_with(|| TagRef { kind: KINDS[i], name: t.name.clone() });
        }
    }
    let (mut tags, rest) = parse_with(text, &exact, |w| matches(s, w, 1).into_iter().next());
    tags.retain(|t| !s.lib().has(t));
    (tags, rest)
}

fn parse_with(
    text: &str,
    exact: &HashMap<String, TagRef>,
    fallback: impl Fn(&str) -> Option<TagRef>,
) -> (Vec<TagRef>, String) {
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
            let found = (i + 1..=words.len().min(i + 6))
                .rev()
                .find_map(|j| exact.get(&words[i..j].join(" ")).map(|t| (j, t.clone())));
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
    let (mut tags, rest) = before_last_part(s, cx);
    tags.push(t);
    add_tags(s, tags, rest, window, cx);
}

pub(super) fn add_tags<H: Host>(
    s: &mut H,
    tags: Vec<TagRef>,
    rest: String,
    window: &mut Window,
    cx: &mut Context<H>,
) {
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
        for t in [
            tag(TagKind::Character, "White Rabbit"),
            tag(TagKind::General, "rain"),
            tag(TagKind::General, "long hair"),
            tag(TagKind::General, "hair"),
        ] {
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
