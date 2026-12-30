//! Pictures alike in content: the nearest by what the tagger and SigLIP see in them.

use std::cell::RefMut;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::f32::consts::FRAC_1_SQRT_2;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::Db;
use super::library::{MEDIA_SELECT, media_row};
use crate::fingerprint::{self, Hash};
use crate::model::*;

/// A tagger whose numbers describe pictures, followed by SigLIP's. The tagger knows drawn
/// characters, SigLIP knows everything else; both count the same. What different taggers
/// see cannot be compared.
pub(super) struct Describer {
    /// How many numbers it gives. A description of this length still lacks SigLIP's.
    pub(super) tagger: usize,
    /// The average photo, as little-endian `f32`: from pictures of COCO that Crisscrossed
    /// Captions rates. Among drawings all photos are far from the average of the library in
    /// the same direction, and would all be similar.
    photo_mean: &'static [u8],
    /// A picture this close to the average photo is compared as one (the mean of both parts).
    photo_close: f32,
}

impl Describer {
    pub(super) const fn numbers(&self) -> usize {
        self.tagger + SIGLIP
    }
}

static WD: Describer =
    Describer { tagger: 768, photo_mean: include_bytes!("photo_mean.f32"), photo_close: 0.65 };
pub(super) static PIXAI: Describer = Describer {
    tagger: 1024,
    photo_mean: include_bytes!("photo_mean_pixai.f32"),
    photo_close: 0.6,
};
/// How many numbers of SigLIP describe a picture.
const SIGLIP: usize = 768;
/// Pictures at least this close are shown as similar (1 is the same, 0 is unrelated).
/// Lower ones have only the kind of picture in common.
const CLOSE: f32 = 0.3;
/// Pictures that fit a description less than this are not what it is about: often there is no
/// such picture at all. Tried on 53 phrases in two languages.
const FITS: f32 = 0.03;
/// How well pictures fit depends on the phrase: those with less than this part of what the
/// best one has are left out too.
const FITS_OF_BEST: f32 = 0.5;
/// The most cards of similar pictures.
const MAX_CARDS: usize = 100;
/// The most pictures looked at to fill the cards; the rest are variants of the same few.
const MAX_FILES: usize = 1000;
/// Two pictures are versions of one drawing when they are this close in content.
const VARIANT_CLOSE: f32 = 0.88;
/// Or less close, but with fingerprints that differ in no more bits than this: another
/// expression or other clothes in the same drawing.
const VARIANT_BITS: u32 = 60;
const VARIANT_BITS_CLOSE: f32 = 0.5;
/// Counts as this many pictures with nothing in common when the average is taken: in a
/// library of a few files the average alone would say more about them than about pictures.
const PRIOR: f32 = 20.;
/// The average photo counts as this many photos of the library.
const PHOTO_PRIOR: f32 = 200.;

/// The numbers of each model.
fn parts<T>(v: &[T]) -> [&[T]; 2] {
    let (tagger, siglip) = v.split_at(v.len() - SIGLIP);
    [tagger, siglip]
}

/// What the models saw in the stored pictures described by one tagger, kept in memory once
/// somebody asks.
pub(super) struct Looks {
    /// How many numbers describe a picture.
    dim: usize,
    ids: Vec<i64>,
    place: HashMap<i64, usize>,
    /// `dim` for each picture.
    values: Vec<i8>,
    /// Brings each part of a picture to the length of 1.
    scale: Vec<[f32; 2]>,
    photo: Vec<bool>,
    /// Of the pictures with both parts brought to the length of 1: drawings, then photos.
    sums: [Vec<f32>; 2],
    counts: [f32; 2],
    photo_mean: Vec<f32>,
    photo_close: f32,
}

impl Looks {
    fn new(by: &Describer) -> Self {
        let dim = by.numbers();
        let photo_mean =
            by.photo_mean.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        Self {
            dim,
            ids: Vec::new(),
            place: HashMap::new(),
            values: Vec::new(),
            scale: Vec::new(),
            photo: Vec::new(),
            sums: [vec![0.; dim], vec![0.; dim]],
            counts: [0.; 2],
            photo_mean,
            photo_close: by.photo_close,
        }
    }

    fn load(conn: &Connection, by: &Describer) -> Result<Self> {
        let mut out = Self::new(by);
        let mut st =
            conn.prepare("SELECT media_id, look FROM media_looks WHERE length(look) = ?1")?;
        let mut rows = st.query([out.dim as i64])?;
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
            self.values[i * self.dim..][..self.dim].copy_from_slice(look);
        } else {
            self.ids.push(id);
            self.values.extend(look);
            self.scale.push([0.; 2]);
            self.photo.push(false);
        }
        self.scale[i] = parts(look).map(|part| {
            let length = part.iter().map(|v| (*v as f32).powi(2)).sum::<f32>().sqrt();
            if length > 0. { 1. / length } else { 0. }
        });
        self.photo[i] = self.like_a_photo(i);
        self.add_to_sum(i, 1.);
    }

    /// Forgets a picture.
    fn remove(&mut self, id: i64) {
        let Some(i) = self.place.remove(&id) else { return };
        self.add_to_sum(i, -1.);
        // the last one takes its place
        let last = self.ids.len() - 1;
        self.values.copy_within(last * self.dim.., i * self.dim);
        self.values.truncate(last * self.dim);
        self.ids.swap_remove(i);
        self.scale.swap_remove(i);
        self.photo.swap_remove(i);
        if i < last {
            self.place.insert(self.ids[i], i);
        }
    }

    fn like_a_photo(&self, i: usize) -> bool {
        let close: f32 = parts(&self.unit(i))
            .into_iter()
            .zip(parts(&self.photo_mean))
            .map(|(v, mean)| dot(v, mean) / dot(mean, mean).sqrt())
            .sum();
        close / 2. >= self.photo_close
    }

    /// A picture with both parts brought to the length of 1.
    fn unit(&self, i: usize) -> Vec<f32> {
        let scale = self.scale[i];
        self.values[i * self.dim..][..self.dim]
            .iter()
            .enumerate()
            .map(|(at, v)| *v as f32 * scale[usize::from(at >= self.dim - SIGLIP)])
            .collect()
    }

    fn add_to_sum(&mut self, i: usize, sign: f32) {
        let kind = usize::from(self.photo[i]);
        let unit = self.unit(i);
        self.sums[kind].iter_mut().zip(unit).for_each(|(s, v)| *s += v * sign);
        self.counts[kind] += sign;
    }

    /// The average drawing and the average photo.
    fn means(&self) -> [Vec<f32>; 2] {
        let [drawings, photos] = &self.sums;
        let n = self.counts[0] + PRIOR;
        let n_photos = self.counts[1] + PHOTO_PRIOR;
        [
            drawings.iter().map(|v| v / n).collect(),
            photos
                .iter()
                .zip(&self.photo_mean)
                .map(|(v, known)| (v + known * PHOTO_PRIOR) / n_photos)
                .collect(),
        ]
    }

    /// How a picture differs from the average one of its kind, with the length of 1, half
    /// of it (squared) from each part.
    fn centered(&self, i: usize, means: &[Vec<f32>; 2]) -> Vec<f32> {
        let mut out = self.unit(i);
        out.iter_mut().zip(&means[usize::from(self.photo[i])]).for_each(|(v, m)| *v -= m);
        let (tagger, siglip) = out.split_at_mut(self.dim - SIGLIP);
        for part in [tagger, siglip] {
            let length = dot(part, part).sqrt().max(f32::MIN_POSITIVE);
            part.iter_mut().for_each(|v| *v *= FRAC_1_SQRT_2 / length);
        }
        out
    }

    /// All the pictures and how well SigLIP's half of each fits the words, given as the
    /// direction in which they differ from other words.
    fn fitting<'a>(&'a self, words: &'a [f32]) -> impl Iterator<Item = (i64, f32)> + 'a {
        self.values.chunks_exact(self.dim).enumerate().map(move |(i, values)| {
            let [_, siglip] = parts(values);
            let fit: f32 = siglip.iter().zip(words).map(|(v, w)| *v as f32 * w).sum();
            (self.ids[i], fit * self.scale[i][1])
        })
    }

    /// The other pictures close to this one, the closest first.
    fn near(&self, id: i64) -> Vec<(i64, f32)> {
        let Some(&at) = self.place.get(&id) else { return Vec::new() };
        let means = self.means();
        let wanted = self.centered(at, &means);
        let wanted = parts(&wanted);
        // for each kind and part: the average, its product with the wanted one and itself
        let means = means.each_ref().map(|mean| {
            let mean = parts(mean);
            [0, 1].map(|p| (mean[p], dot(mean[p], wanted[p]), dot(mean[p], mean[p])))
        });
        let mut out: Vec<(i64, f32)> = self
            .values
            .chunks_exact(self.dim)
            .enumerate()
            .filter(|(i, _)| *i != at)
            .filter_map(|(i, values)| {
                // the same as centering both, without a copy of every picture
                let values = parts(values);
                let close: f32 = [0, 1]
                    .map(|p| {
                        let (mean, mean_wanted, mean_length) = means[usize::from(self.photo[i])][p];
                        let scale = self.scale[i][p];
                        let (mut to_wanted, mut to_mean) = (0f32, 0f32);
                        for ((v, w), m) in values[p].iter().zip(wanted[p]).zip(mean) {
                            to_wanted += *v as f32 * w;
                            to_mean += *v as f32 * m;
                        }
                        let length =
                            (1. - 2. * to_mean * scale + mean_length).max(f32::MIN_POSITIVE);
                        (to_wanted * scale - mean_wanted) / length.sqrt() * FRAC_1_SQRT_2
                    })
                    .iter()
                    .sum();
                (close >= CLOSE).then_some((self.ids[i], close))
            })
            .collect();
        out.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        out
    }
}

/// A byte for each number: only the direction matters, so the largest takes the whole range.
fn quantize(part: &[f32]) -> Option<Vec<i8>> {
    let max = part.iter().fold(0f32, |m, v| m.max(v.abs()));
    (max.is_finite() && max > 0.)
        .then(|| part.iter().map(|v| (v / max * 127.).round() as i8).collect())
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
        let close = if self.look.len() == other.look.len() {
            dot(&self.look, &other.look)
        } else {
            // from different taggers: SigLIP's half counts for both
            2. * dot(parts(&self.look)[1], parts(&other.look)[1])
        };
        let bits = self.print.zip(other.print).map(|(a, b)| fingerprint::distance(&a, &b));
        close >= VARIANT_CLOSE
            || close >= VARIANT_BITS_CLOSE && bits.is_some_and(|b| b <= VARIANT_BITS)
    }
}

impl Db {
    /// Stored files the models have not described yet, or only the tagger has, the newest in
    /// the feeds first.
    pub fn without_look(&self) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT id FROM media WHERE status = 'done' AND path IS NOT NULL
               AND id NOT IN (SELECT media_id FROM media_looks WHERE length(look) NOT IN (?1, ?2))
             ORDER BY feed_order DESC, id",
        )?;
        let rows = st.query_map([WD.tagger as i64, PIXAI.tagger as i64], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stored files the models have described.
    pub fn with_look(&self) -> Result<u64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM media_looks l JOIN media m ON m.id = l.media_id
             WHERE m.status = 'done' AND length(l.look) NOT IN (?1, ?2)",
            [WD.tagger as i64, PIXAI.tagger as i64],
            |r| r.get::<_, i64>(0),
        )? as u64)
    }

    /// What the tagger saw in a picture that SigLIP has not seen yet.
    fn tagger_look(&self, id: i64) -> Result<Option<Vec<i8>>> {
        let mut st = self.conn.prepare_cached(
            "SELECT look FROM media_looks WHERE media_id = ?1 AND length(look) IN (?2, ?3)",
        )?;
        let args = params![id, WD.tagger as i64, PIXAI.tagger as i64];
        let look: Option<Vec<u8>> = st.query_row(args, |r| r.get(0)).optional()?;
        Ok(look.map(|l| l.into_iter().map(|b| b as i8).collect()))
    }

    /// Only SigLIP has to see this picture: the tagger has.
    pub fn lacks_only_siglip(&self, id: i64) -> Result<bool> {
        Ok(self.tagger_look(id)?.is_some())
    }

    /// Adds what SigLIP saw to what the tagger did; empty when the file cannot be decoded.
    pub fn add_siglip_look(&self, id: i64, features: &[f32]) -> Result<()> {
        // described anew meanwhile
        let Some(mut look) = self.tagger_look(id)? else { return Ok(()) };
        match quantize(features).filter(|f| f.len() == SIGLIP) {
            Some(seen) => look.extend(seen),
            None => look.clear(),
        }
        self.store_look(id, &look)
    }

    /// Keeps what the models saw in a picture; empty when the file cannot be decoded.
    pub fn set_look(&self, id: i64, features: &[f32]) -> Result<()> {
        let look: Vec<i8> = if [&WD, &PIXAI].iter().any(|by| by.numbers() == features.len()) {
            let [tagger, siglip] = parts(features).map(quantize);
            tagger.zip(siglip).map(|(a, b)| [a, b].concat()).unwrap_or_default()
        } else {
            Vec::new()
        };
        self.store_look(id, &look)
    }

    fn store_look(&self, id: i64, look: &[i8]) -> Result<()> {
        let bytes: Vec<u8> = look.iter().map(|v| *v as u8).collect();
        self.conn.execute(
            "INSERT INTO media_looks (media_id, look) VALUES (?1, ?2)
             ON CONFLICT (media_id) DO UPDATE SET look = excluded.look",
            params![id, bytes],
        )?;
        for looks in self.looks.borrow_mut().iter_mut().flatten() {
            if looks.dim == look.len() {
                looks.set(id, look);
            } else {
                looks.remove(id);
            }
        }
        Ok(())
    }

    /// Another file has got this one's description, or this one is not a file any more:
    /// what is kept in memory follows.
    pub(super) fn reload_look(&self, id: i64) -> Result<()> {
        let look: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT look FROM media_looks WHERE media_id = ?1", [id], |r| r.get(0))
            .optional()?;
        match look {
            Some(look) => self.store_look(id, &look.iter().map(|b| *b as i8).collect::<Vec<_>>()),
            None => {
                self.forget_look(id);
                Ok(())
            }
        }
    }

    pub(super) fn forget_look(&self, id: i64) {
        for looks in self.looks.borrow_mut().iter_mut().flatten() {
            looks.remove(id);
        }
    }

    /// The descriptions, read into the memory by the first who needs them.
    fn looks(&self) -> Result<RefMut<'_, [Looks; 2]>> {
        let mut looks = self.looks.borrow_mut();
        if looks.is_none() {
            *looks = Some([Looks::load(&self.conn, &WD)?, Looks::load(&self.conn, &PIXAI)?]);
        }
        Ok(RefMut::map(looks, |l| l.as_mut().unwrap()))
    }

    /// Pictures like this one, the closest first.
    fn similar_cards(&self, id: i64) -> Result<Vec<Vec<Candidate>>> {
        let looks = self.looks()?;
        // while PixAI goes over the library: among those the same model described
        let Some(looks) = looks.iter().find(|l| l.place.contains_key(&id)) else {
            return Ok(Vec::new());
        };
        self.cards(std::slice::from_ref(looks), &looks.near(id), Some(id))
    }

    /// Pictures that fit the words, the best first.
    fn described_cards(&self, words: &[f32]) -> Result<Vec<Vec<Candidate>>> {
        let looks = self.looks()?;
        let mut fitting: Vec<_> = looks.iter().flat_map(|l| l.fitting(words)).collect();
        fitting.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let least = fitting.first().map_or(FITS, |best| FITS.max(best.1 * FITS_OF_BEST));
        fitting.truncate(fitting.partition_point(|(_, fit)| *fit >= least));
        self.cards(&*looks, &fitting, None)
    }

    /// The first of these pictures, versions of one drawing together. Without the copies of
    /// `source`.
    fn cards(
        &self,
        looks: &[Looks],
        near: &[(i64, f32)],
        source: Option<i64>,
    ) -> Result<Vec<Vec<Candidate>>> {
        let means: Vec<_> = looks.iter().map(Looks::means).collect();
        let mut st = self.conn.prepare_cached(
            "SELECT group_id, pdq FROM media WHERE id = ?1 AND status = 'done' AND hidden = 0
               AND group_id IS NOT (SELECT group_id FROM media WHERE id = ?2)",
        )?;
        let mut cards: Vec<Vec<Candidate>> = Vec::new();
        let mut files = 0;
        for &(other, _) in near {
            let mut rows = st.query(params![other, source])?;
            let Some(r) = rows.next()? else { continue };
            let found =
                looks.iter().zip(&means).find_map(|(l, m)| Some((l, *l.place.get(&other)?, m)));
            let Some((from, place, means)) = found else { continue };
            let new = Candidate {
                id: other,
                group: r.get(0)?,
                print: r.get::<_, Option<Vec<u8>>>(1)?.and_then(|b| b.try_into().ok()),
                look: from.centered(place, means),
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
        self.search_among(q, self.similar_cards(id)?)
    }

    /// `search` among the pictures that look like some words: `words` are what SigLIP makes
    /// of them, less what it makes of any others.
    pub fn search_described(&self, q: &MediaQuery, words: &[f32]) -> Result<SearchResult> {
        anyhow::ensure!(words.len() == SIGLIP, "a description of {} numbers", words.len());
        self.search_among(q, self.described_cards(words)?)
    }

    fn search_among(&self, q: &MediaQuery, mut cards: Vec<Vec<Candidate>>) -> Result<SearchResult> {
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
        Ok(SearchResult { total, items, similar, suggested: Vec::new() })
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
        (0..WD.numbers())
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
        parts(v).into_iter().flat_map(|part| quantize(part).unwrap()).collect()
    }

    #[::std::prelude::v1::test]
    fn the_closest_come_first() {
        let mut looks = Looks::new(&WD);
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
        let means = looks.means();
        let (a, b) =
            (looks.centered(looks.place[&1], &means), looks.centered(looks.place[&3], &means));
        assert!((dot(&a, &a) - 1.).abs() < 1e-4);
        assert!((looks.near(1)[0].1 - dot(&a, &b)).abs() < 1e-4);

        // a picture described anew leaves nothing of the old description
        let before = looks.sums.clone();
        let old = looks.values[looks.place[&3] * looks.dim..][..looks.dim].to_vec();
        looks.set(3, &quantized(&look(500)));
        looks.set(3, &old);
        assert!(
            before
                .iter()
                .flatten()
                .zip(looks.sums.iter().flatten())
                .all(|(a, b)| (a - b).abs() < 1e-4)
        );
        assert_eq!((looks.ids.len(), looks.counts), (53, [53., 0.]));

        // a forgotten one is gone, the rest keep their places
        looks.remove(12);
        looks.remove(12);
        assert_eq!((looks.ids.len(), looks.counts), (52, [52., 0.]));
        assert!(looks.ids.iter().enumerate().all(|(i, id)| looks.place[id] == i));
        let near: Vec<i64> = looks.near(1).into_iter().map(|(id, _)| id).collect();
        assert_eq!(near, [3, 2]);
    }

    #[::std::prelude::v1::test]
    fn photos_among_drawings_are_not_all_alike() {
        let mut looks = Looks::new(&WD);
        for id in 100..200 {
            looks.set(id, &quantized(&mix(&look(1), &look(id as u64), 0.5)));
        }
        // much of the average photo, with something of its own in each
        let photo = |seed| {
            let own = look(seed);
            let own = parts(&own).map(|v| (v.to_vec(), dot(v, v).sqrt()));
            let own = own.iter().flat_map(|(v, length)| v.iter().map(move |v| v / length * 0.6));
            let v: Vec<f32> = own.zip(&looks.photo_mean).map(|(o, m)| o + m).collect();
            quantized(&v)
        };
        let photos: Vec<_> = (1..=5).map(|id| (id, photo(1000 + id as u64))).collect();
        // almost the first one
        let again = photos[0].1.iter().map(|v| v.saturating_add((v % 2) * 2)).collect();
        for (id, look) in photos.into_iter().chain([(6, again)]) {
            looks.set(id, &look);
        }
        assert_eq!(looks.counts, [100., 6.]);
        assert_eq!(looks.near(1).iter().map(|(id, _)| *id).collect::<Vec<_>>(), [6]);
        assert!(looks.near(2).is_empty());
    }
}
