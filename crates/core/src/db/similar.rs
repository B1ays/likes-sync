//! Pictures alike in content: the nearest by what the tagger sees in them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::Result;
use rusqlite::{Connection, params};

use super::Db;
use super::library::{MEDIA_SELECT, media_row};
use crate::fingerprint::{self, Hash};
use crate::model::*;

/// Numbers that describe one picture.
const DIM: usize = 768;
/// Pictures at least this close are shown as similar (1 is the same, 0 is unrelated).
/// Lower ones have only the kind of picture in common.
const CLOSE: f32 = 0.3;
/// The most cards of similar pictures.
const MAX_CARDS: usize = 100;
/// The most pictures looked at to fill the cards; the rest are variants of the same few.
const MAX_FILES: usize = 1000;
/// Two pictures are versions of one drawing when they are this close in content.
const VARIANT_CLOSE: f32 = 0.9;
/// Or less close, but with fingerprints that differ in no more bits than this: another
/// expression or other clothes in the same drawing.
const VARIANT_BITS: u32 = 60;
const VARIANT_BITS_CLOSE: f32 = 0.5;
/// Counts as this many pictures with nothing in common when the average is taken: in a
/// library of a few files the average alone would say more about them than about pictures.
const PRIOR: f32 = 20.;

/// What the tagger saw in every stored picture, kept in memory once somebody asks.
#[derive(Default)]
pub(super) struct Looks {
    ids: Vec<i64>,
    place: HashMap<i64, usize>,
    /// `DIM` for each picture.
    values: Vec<i8>,
    /// Brings the values of a picture to the length of 1.
    scale: Vec<f32>,
    /// Of all pictures brought to the length of 1.
    sum: Vec<f32>,
}

impl Looks {
    fn load(conn: &Connection) -> Result<Self> {
        let mut out = Self { sum: vec![0.; DIM], ..Self::default() };
        let mut st =
            conn.prepare("SELECT media_id, look FROM media_looks WHERE length(look) = ?1")?;
        let mut rows = st.query([DIM as i64])?;
        while let Some(r) = rows.next()? {
            let bytes = r.get_ref(1)?.as_blob()?;
            out.set(r.get(0)?, &bytes.iter().map(|b| *b as i8).collect::<Vec<_>>());
        }
        Ok(out)
    }

    fn set(&mut self, id: i64, look: &[i8]) {
        let i = *self.place.entry(id).or_insert(self.ids.len());
        if i < self.ids.len() {
            self.add_to_sum(i, -1.);
            self.values[i * DIM..][..DIM].copy_from_slice(look);
        } else {
            self.ids.push(id);
            self.values.extend(look);
            self.scale.push(0.);
        }
        let length = look.iter().map(|v| (*v as f32).powi(2)).sum::<f32>().sqrt();
        self.scale[i] = if length > 0. { 1. / length } else { 0. };
        self.add_to_sum(i, 1.);
    }

    fn add_to_sum(&mut self, i: usize, sign: f32) {
        let k = self.scale[i] * sign;
        for (s, v) in self.sum.iter_mut().zip(&self.values[i * DIM..][..DIM]) {
            *s += *v as f32 * k;
        }
    }

    fn mean(&self) -> Vec<f32> {
        let n = self.ids.len() as f32 + PRIOR;
        self.sum.iter().map(|v| v / n).collect()
    }

    /// How a picture differs from the average one, with the length of 1.
    fn centered(&self, i: usize, mean: &[f32]) -> Vec<f32> {
        let mut out: Vec<f32> = self.values[i * DIM..][..DIM]
            .iter()
            .zip(mean)
            .map(|(v, m)| *v as f32 * self.scale[i] - m)
            .collect();
        let length = dot(&out, &out).sqrt();
        out.iter_mut().for_each(|v| *v /= length.max(f32::MIN_POSITIVE));
        out
    }

    /// The other pictures close to this one, the closest first.
    fn near(&self, id: i64) -> Vec<(i64, f32)> {
        let Some(&at) = self.place.get(&id) else { return Vec::new() };
        let mean = self.mean();
        let wanted = self.centered(at, &mean);
        let mean_wanted = dot(&mean, &wanted);
        let mean_length = dot(&mean, &mean);
        let mut out: Vec<(i64, f32)> = self
            .values
            .as_chunks::<DIM>()
            .0
            .iter()
            .zip(&self.scale)
            .zip(&self.ids)
            .filter(|(_, other)| **other != id)
            .filter_map(|((values, scale), other)| {
                // the same as centering both, without a copy of every picture
                let (mut to_wanted, mut to_mean) = (0f32, 0f32);
                for ((v, w), m) in values.iter().zip(&wanted).zip(&mean) {
                    to_wanted += *v as f32 * w;
                    to_mean += *v as f32 * m;
                }
                let length = (1. - 2. * to_mean * scale + mean_length).max(f32::MIN_POSITIVE);
                let close = (to_wanted * scale - mean_wanted) / length.sqrt();
                (close >= CLOSE).then_some((*other, close))
            })
            .collect();
        out.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        out
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// A picture that will be on a card: its place in the memory and what tells versions of
/// one drawing apart.
struct Candidate {
    id: i64,
    group: i64,
    print: Option<Hash>,
    look: Vec<f32>,
}

impl Candidate {
    fn variant_of(&self, other: &Self) -> bool {
        let close = dot(&self.look, &other.look);
        let bits = self.print.zip(other.print).map(|(a, b)| fingerprint::distance(&a, &b));
        close >= VARIANT_CLOSE
            || close >= VARIANT_BITS_CLOSE && bits.is_some_and(|b| b <= VARIANT_BITS)
    }
}

impl Db {
    /// Stored files the tagger has not described yet, the newest in the feeds first.
    pub fn without_look(&self) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT id FROM media WHERE status = 'done' AND path IS NOT NULL
               AND id NOT IN (SELECT media_id FROM media_looks) ORDER BY feed_order DESC, id",
        )?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stored files the tagger has described.
    pub fn with_look(&self) -> Result<u64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM media_looks l JOIN media m ON m.id = l.media_id WHERE m.status = 'done'",
            [],
            |r| r.get::<_, i64>(0),
        )? as u64)
    }

    /// Keeps what the tagger saw in a picture; empty when the file cannot be decoded.
    pub fn set_look(&self, id: i64, features: &[f32]) -> Result<()> {
        // only the direction matters, so the largest value takes the whole range
        let max = features.iter().fold(0f32, |m, v| m.max(v.abs()));
        let look: Vec<i8> = if features.len() == DIM && max.is_finite() && max > 0. {
            features.iter().map(|v| (v / max * 127.).round() as i8).collect()
        } else {
            Vec::new()
        };
        let bytes: Vec<u8> = look.iter().map(|v| *v as u8).collect();
        self.conn.execute(
            "INSERT INTO media_looks (media_id, look) VALUES (?1, ?2)
             ON CONFLICT (media_id) DO UPDATE SET look = excluded.look",
            params![id, bytes],
        )?;
        if !look.is_empty()
            && let Some(looks) = &mut *self.looks.borrow_mut()
        {
            looks.set(id, &look);
        }
        Ok(())
    }

    /// Pictures like this one, versions of one drawing together, the closest first.
    fn similar_cards(&self, id: i64) -> Result<Vec<Vec<Candidate>>> {
        let mut looks = self.looks.borrow_mut();
        let looks = match &mut *looks {
            Some(l) => l,
            none => none.insert(Looks::load(&self.conn)?),
        };
        let mean = looks.mean();
        let mut st = self.conn.prepare_cached(
            "SELECT group_id, pdq FROM media WHERE id = ?1 AND status = 'done' AND hidden = 0
               AND group_id IS NOT (SELECT group_id FROM media WHERE id = ?2)",
        )?;
        let mut cards: Vec<Vec<Candidate>> = Vec::new();
        let mut files = 0;
        for (other, _) in looks.near(id) {
            let mut rows = st.query([other, id])?;
            let Some(r) = rows.next()? else { continue };
            let new = Candidate {
                id: other,
                group: r.get(0)?,
                print: r.get::<_, Option<Vec<u8>>>(1)?.and_then(|b| b.try_into().ok()),
                look: looks.centered(looks.place[&other], &mean),
            };
            match cards.iter().position(|c| new.variant_of(&c[0])) {
                Some(i) => cards[i].push(new),
                None if cards.len() == MAX_CARDS => break,
                None => cards.push(vec![new]),
            }
            files += 1;
            if files == MAX_FILES {
                break;
            }
        }
        Ok(cards)
    }

    /// `search` among the pictures like the one named in the query.
    pub(super) fn search_similar(&self, q: &MediaQuery, id: i64) -> Result<SearchResult> {
        let mut cards = self.similar_cards(id)?;
        let similar = Some(self.similar_facets(&cards)?);

        let (cond, mut args) = self.conditions(q)?;
        let ids: Vec<i64> = cards.iter().flatten().map(|c| c.id).collect();
        args.push(serde_json::to_string(&ids)?.into());
        let mut st = self.conn.prepare(&format!(
            "SELECT m.id, (SELECT MAX(g.feed_order) FROM media g WHERE g.group_id = m.group_id) FROM media m
             WHERE {cond} AND m.id IN (SELECT value FROM json_each(?{}))",
            args.len()
        ))?;
        let rows =
            st.query_map(rusqlite::params_from_iter(args.iter()), |r| Ok((r.get(0)?, r.get(1)?)))?;
        let matching: HashMap<i64, i64> = rows.collect::<Result<_, _>>()?;
        for card in &mut cards {
            card.retain(|c| matching.contains_key(&c.id));
        }
        cards.retain(|c| !c.is_empty());
        if q.by_date || q.oldest_first {
            cards.sort_by_key(|c| matching[&c[0].id]);
            if !q.oldest_first {
                cards.reverse();
            }
        }

        let total = cards.len() as u64;
        let mut items = Vec::new();
        for card in cards.iter().skip(q.offset).take(q.limit.clamp(1, 500)) {
            let mut files = self.media_by_ids(card.iter().map(|c| c.id))?.into_iter();
            let Some(mut first) = files.next() else { continue };
            first.variants = files.collect();
            items.push(first);
        }
        Ok(SearchResult { total, items, similar })
    }

    fn media_by_ids(&self, ids: impl Iterator<Item = i64>) -> Result<Vec<MediaRecord>> {
        let mut st = self.conn.prepare_cached(&format!("{MEDIA_SELECT} WHERE m.id = ?1"))?;
        let items = ids.map(|id| st.query_row([id], media_row)).collect::<Result<_, _>>()?;
        self.with_details(items)
    }

    /// Tags and services of the cards, whatever else is searched for.
    fn similar_facets(&self, cards: &[Vec<Candidate>]) -> Result<SimilarFacets> {
        let mut tags = self.conn.prepare(&format!(
            "SELECT DISTINCT t.kind, t.name FROM media_tags mt JOIN tags t ON t.id = mt.tag_id
             JOIN media m ON m.id = mt.media_id
             WHERE m.group_id = ?1 AND m.status = 'done' AND {}",
            self.visible()
        ))?;
        let mut platforms = self.conn.prepare(
            "SELECT DISTINCT platform FROM media WHERE group_id = ?1 AND status IN ('done', 'duplicate')",
        )?;
        let mut tag_files: BTreeMap<(String, String), u64> = BTreeMap::new();
        let mut platform_files: HashMap<Platform, u64> = HashMap::new();
        for card in cards {
            let (mut card_tags, mut card_platforms) = (BTreeSet::new(), Vec::new());
            for file in card {
                for t in tags.query_map([file.group], |r| Ok((r.get(0)?, r.get(1)?)))? {
                    card_tags.insert(t?);
                }
                for p in platforms.query_map([file.group], |r| r.get::<_, Platform>(0))? {
                    let p = p?;
                    if !card_platforms.contains(&p) {
                        card_platforms.push(p);
                    }
                }
            }
            for t in card_tags {
                *tag_files.entry(t).or_default() += 1;
            }
            for p in card_platforms {
                *platform_files.entry(p).or_default() += 1;
            }
        }
        let mut tags: Vec<TagCount> = tag_files
            .into_iter()
            .filter_map(|((kind, name), files)| {
                Some(TagCount { kind: TagKind::parse(&kind)?, name, files })
            })
            .collect();
        tags.sort_by_key(|t| std::cmp::Reverse(t.files));
        let mut platforms: Vec<PlatformCount> = platform_files
            .into_iter()
            .map(|(platform, files)| PlatformCount { platform, files })
            .collect();
        platforms.sort_by(|a, b| {
            b.files.cmp(&a.files).then_with(|| a.platform.as_str().cmp(b.platform.as_str()))
        });
        Ok(SimilarFacets { tags, platforms })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers in a repeatable disorder.
    fn look(seed: u64) -> Vec<f32> {
        let mut x = seed * 7919 + 88172645463325252;
        (0..DIM)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x % 2001) as f32 / 1000. - 1.
            })
            .collect()
    }

    fn mix(a: &[f32], b: &[f32], part: f32) -> Vec<f32> {
        a.iter().zip(b).map(|(a, b)| a * (1. - part) + b * part).collect()
    }

    fn quantized(v: &[f32]) -> Vec<i8> {
        v.iter().map(|v| (v * 60.).round() as i8).collect()
    }

    #[::std::prelude::v1::test]
    fn the_closest_come_first() {
        let mut looks = Looks { sum: vec![0.; DIM], ..Default::default() };
        // all pictures share something: it must not make them similar
        let common = look(1);
        for id in 10..60 {
            looks.set(id, &quantized(&mix(&common, &look(id as u64), 0.5)));
        }
        let base = look(100);
        for (id, part) in [(1, 0.), (2, 0.4), (3, 0.2)] {
            let own = mix(&base, &look(200 + id as u64), part);
            looks.set(id, &quantized(&mix(&common, &own, 0.5)));
        }
        let near: Vec<i64> = looks.near(1).into_iter().map(|(id, _)| id).collect();
        assert_eq!(near, [3, 2]);
        assert!(looks.near(12).is_empty());
        assert!(looks.near(999).is_empty());

        // the shortcut gives what centering both does
        let mean = looks.mean();
        let (a, b) =
            (looks.centered(looks.place[&1], &mean), looks.centered(looks.place[&3], &mean));
        assert!((looks.near(1)[0].1 - dot(&a, &b)).abs() < 1e-4);

        // a picture described anew leaves nothing of the old description
        let before = looks.sum.clone();
        let old = looks.values[looks.place[&3] * DIM..][..DIM].to_vec();
        looks.set(3, &quantized(&look(500)));
        looks.set(3, &old);
        assert!(before.iter().zip(&looks.sum).all(|(a, b)| (a - b).abs() < 1e-4));
        assert_eq!(looks.ids.len(), 53);
    }
}
