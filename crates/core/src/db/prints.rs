//! Fingerprints of the stored files, kept in memory: comparing a new file with every row
//! of the database takes days on a very large library.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::Connection;

use crate::fingerprint::{self, Hash, SAME};

/// Hashes that differ in at most `SAME` bits have at least one of `SAME + 1` pieces in
/// common, so only files with a common piece are compared, and no copy is missed.
const PIECES: usize = SAME as usize + 1;
const NONE: u32 = u32::MAX;

struct Print {
    id: i64,
    hash: Hash,
    /// For each piece, the previous file with the same one.
    previous: [u32; PIECES],
}

#[derive(Default)]
pub(super) struct Prints {
    all: Vec<Print>,
    /// For each piece, the last file with this value of it.
    last: [HashMap<u32, u32>; PIECES],
}

impl Prints {
    pub fn load(conn: &Connection) -> Result<Self> {
        let mut out = Self::default();
        let mut st = conn.prepare("SELECT id, pdq FROM media WHERE length(pdq) = 32")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            out.add(r.get(0)?, r.get(1)?);
        }
        Ok(out)
    }

    pub fn add(&mut self, id: i64, hash: Hash) {
        let n = self.all.len() as u32;
        let mut previous = [NONE; PIECES];
        for ((piece, last), previous) in pieces(&hash).zip(&mut self.last).zip(&mut previous) {
            *previous = last.insert(piece, n).unwrap_or(NONE);
        }
        self.all.push(Print { id, hash, previous });
    }

    /// Files whose hash is as close as that of a copy, the closest first. A file whose
    /// fingerprint was replaced is here with the old one too.
    pub fn near(&self, hash: &Hash) -> Vec<(u32, i64, Hash)> {
        let mut out = Vec::new();
        for (i, (piece, last)) in pieces(hash).zip(&self.last).enumerate() {
            let mut n = last.get(&piece).copied().unwrap_or(NONE);
            while n != NONE {
                let p = &self.all[n as usize];
                let distance = fingerprint::distance(hash, &p.hash);
                if distance <= SAME {
                    out.push((distance, p.id, p.hash));
                }
                n = p.previous[i];
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

fn pieces(hash: &Hash) -> impl Iterator<Item = u32> {
    hash.as_chunks::<4>().0.iter().take(PIECES).map(|c| u32::from_le_bytes(*c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::std::prelude::v1::test]
    fn finds_the_same_as_comparing_with_all() {
        let mut x = 88172645463325252u64;
        let mut random = move |below: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 8) as usize % below
        };
        let mut hashes: Vec<Hash> = Vec::new();
        for n in 0..3000 {
            // a new picture, or a copy of one with up to 9 bits changed
            let mut hash: Hash = std::array::from_fn(|_| random(256) as u8);
            if n > 100 && random(3) > 0 {
                hash = hashes[random(n)];
                for _ in 0..random(10) {
                    let bit = random(256);
                    hash[bit / 8] ^= 1 << (bit % 8);
                }
            }
            hashes.push(hash);
        }
        let mut prints = Prints::default();
        for (n, hash) in hashes.iter().enumerate() {
            prints.add(n as i64, *hash);
        }
        let mut copies = 0;
        for hash in &hashes {
            let mut all: Vec<_> = (0..)
                .zip(&hashes)
                .map(|(id, h)| (fingerprint::distance(hash, h), id, *h))
                .filter(|(distance, ..)| *distance <= SAME)
                .collect();
            all.sort_unstable();
            copies += all.len() - 1;
            assert_eq!(prints.near(hash), all);
        }
        assert!(copies > 1000, "{copies}");
    }
}
