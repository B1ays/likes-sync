//! Which files are not in the folder of their service, and what brings them there. A
//! folder has every file of the services it is for: the same file from services with
//! different folders is stored in each of them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use rusqlite::params;

use super::Db;
use crate::config::Homes;
use crate::model::*;

/// A post's file, one of those with the same content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub id: i64,
    pub platform: Platform,
    /// Where the file is stored; None: another member has the file.
    pub file: Option<Stored>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub path: String,
    /// The storage folder it is in, if any.
    pub root: Option<String>,
}

/// What is to be done with the files of one content.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Settled {
    /// Members and the files that become theirs without being touched.
    pub keep: Vec<(i64, String)>,
    /// Members that need a file of their own in their folder.
    pub copy: Vec<i64>,
    /// Members whose file another one in the same folder has too: they refer to it.
    pub join: Vec<(i64, i64)>,
    /// Files nobody needs afterwards.
    pub gone: Vec<String>,
}

/// `only`: the service whose folder is to be put in order; None: all folders. `there`:
/// whether a file is on the disk. One deleted by hand does not stand for another that is
/// left: that one may be the last.
pub fn settle(
    members: &[Member],
    homes: &Homes,
    only: Option<Platform>,
    there: &dyn Fn(&Stored) -> bool,
) -> Settled {
    let mut out = Settled::default();
    let all: HashMap<i64, &Stored> =
        members.iter().filter_map(|m| Some((m.id, m.file.as_ref()?))).collect();
    let mut files = all.clone();
    files.retain(|_, f| there(f));
    if files.is_empty() {
        files = all;
    }
    let file = |m: &Member| files.get(&m.id).copied();
    let home = |m: &Member| homes.of(m.platform);
    let here = |home: &Path| only.is_none_or(|p| homes.of(p) == home);
    let folders = homes.all();
    let lies_in = |f: &Stored| folders.iter().copied().find(|h| f.root.as_deref() == h.to_str());
    let mut groups: BTreeMap<&Path, Vec<&Member>> = BTreeMap::new();
    for m in members {
        groups.entry(home(m)).or_default().push(m);
    }
    // the files that may go: those of the folders put in order
    let mut free: Vec<&Stored> =
        members.iter().filter(|m| here(home(m))).filter_map(file).collect();
    let mut keep = |free: &mut Vec<&Stored>, id: i64, file: &Stored| {
        free.retain(|f| f.path != file.path);
        out.keep.push((id, file.path.clone()));
    };
    let mut owners: HashMap<&Path, i64> = HashMap::new();
    for (home, group) in &groups {
        let mut files = group.iter().filter_map(|m| Some((m.id, file(m)?)));
        if here(home)
            && let Some((id, file)) = files.find(|(_, f)| lies_in(f) == Some(home))
        {
            keep(&mut free, id, file);
            owners.insert(home, id);
        }
    }
    for (home, group) in &groups {
        let owner = group.iter().find(|m| file(m).is_some()).unwrap_or(&group[0]);
        if owners.contains_key(home) || (!here(home) && file(owner).is_some()) {
            continue;
        }
        // a file that lies here already, or one from an earlier folder, while others move
        // out of it
        let lying = free.iter().find(|f| lies_in(f) == Some(home)).copied();
        let lying =
            lying.or_else(|| free.iter().find(|f| !here(home) && lies_in(f).is_none()).copied());
        if let Some(file) = lying {
            keep(&mut free, owner.id, file);
        } else if here(home) {
            out.copy.push(owner.id);
        } else {
            continue;
        }
        owners.insert(home, owner.id);
    }
    for m in members.iter().filter(|m| m.file.is_some() && here(home(m))) {
        match owners.get(home(m)) {
            Some(owner) if *owner != m.id => out.join.push((m.id, *owner)),
            _ => {}
        }
    }
    out.gone = free.into_iter().map(|f| f.path.clone()).collect();
    out
}

/// A member and the file it has now.
pub struct Placed {
    pub id: i64,
    pub path: String,
    pub size: u64,
}

/// A stored file, or a post that refers to one, as the counting needs it.
struct Row {
    hash: String,
    platform: Platform,
    /// The storage folder of the file; None: another row has it.
    root: Option<String>,
    size: u64,
}

impl Db {
    fn rows(&self, homes: &Homes) -> Result<Vec<Row>> {
        let mut st = self.conn.prepare(
            "SELECT m.hash, m.platform, CASE WHEN m.status = 'done' THEN COALESCE(r.path, '') END, COALESCE(m.size, 0)
             FROM media m LEFT JOIN roots r ON r.id = m.root_id
             WHERE m.status IN ('done', 'duplicate') AND m.hash IS NOT NULL AND m.path IS NOT NULL
             ORDER BY m.id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Row {
                hash: r.get(0)?,
                platform: r.get(1)?,
                root: r.get(2)?,
                size: r.get::<_, i64>(3)? as u64,
            })
        })?;
        let rows = rows.collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().filter(|r| has_home(r.platform, homes)).collect())
    }

    /// Contents that are not in every folder they belong in.
    pub fn unplaced(&self, only: Option<Platform>) -> Result<Vec<String>> {
        let rows = self.rows(&self.homes)?;
        let mut seen = HashSet::new();
        let found = missing(&rows, &self.homes, only).into_iter().map(|(_, r, _)| r.hash.clone());
        Ok(found.filter(|h| seen.insert(h.clone())).collect())
    }

    /// Files that are not in their folder: for each service with a folder of its own, and
    /// for all together.
    pub(super) fn misplaced(&self, homes: &Homes) -> Result<Vec<Misplaced>> {
        let rows = self.rows(homes)?;
        let missing = missing(&rows, homes, None);
        let count = |platform: Option<Platform>| {
            let home = platform.map(|p| homes.of(p));
            let of = missing.iter().filter(|(at, ..)| home.is_none_or(|h| h == *at));
            let (files, bytes) = of.fold((0, 0), |(n, b), (.., size)| (n + 1, b + size));
            Misplaced { platform, files, bytes }
        };
        let own = homes.own.keys().map(|p| Some(*p));
        Ok(own.chain([None]).map(count).filter(|m| m.files > 0).collect())
    }

    /// What there would be to move with these folders: files, bytes, and how many of the
    /// files other folders have too.
    pub fn plan(&self, homes: &Homes, only: Option<Platform>) -> Result<(u64, u64, u64)> {
        let rows = self.rows(homes)?;
        let mut at: HashMap<&str, HashSet<&Path>> = HashMap::new();
        for r in &rows {
            at.entry(&r.hash).or_default().insert(homes.of(r.platform));
        }
        let missing = missing(&rows, homes, only);
        let copies = missing.iter().filter(|(_, r, _)| at[r.hash.as_str()].len() > 1).count();
        Ok((missing.len() as u64, missing.iter().map(|(.., size)| size).sum(), copies as u64))
    }

    /// Whether another folder's files are inside this one, where they would be taken for
    /// the files of its service.
    pub fn others_inside(&self, home: &Path, homes: &Homes) -> Result<bool> {
        let around: Vec<_> = homes
            .all()
            .into_iter()
            .filter(|h| *h != home && home.starts_with(h))
            .filter_map(Path::to_str)
            .collect();
        let mut st = self.conn.prepare(
            "SELECT m.platform, r.path, full_path(r.path, m.path) FROM media m JOIN roots r ON r.id = m.root_id
             WHERE m.status = 'done' AND r.path IN (SELECT value FROM json_each(?1))",
        )?;
        let mut rows = st.query([serde_json::to_string(&around)?])?;
        while let Some(r) = rows.next()? {
            let (root, path): (String, String) = (r.get(1)?, r.get(2)?);
            if homes.of(r.get(0)?) == Path::new(&root) && Path::new(&path).starts_with(home) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn members(&self, hash: &str) -> Result<Vec<Member>> {
        let mut st = self.conn.prepare_cached(
            "SELECT m.id, m.platform, CASE WHEN m.status = 'done' THEN full_path(r.path, m.path) END, r.path
             FROM media m LEFT JOIN roots r ON r.id = m.root_id
             WHERE m.hash = ?1 AND m.status IN ('done', 'duplicate') AND m.path IS NOT NULL ORDER BY m.id",
        )?;
        let rows = st.query_map([hash], |r| {
            let (path, root): (Option<String>, _) = (r.get(2)?, r.get(3)?);
            let file = path.map(|path| Stored { path, root });
            Ok(Member { id: r.get(0)?, platform: r.get(1)?, file })
        })?;
        let all = rows.collect::<Result<Vec<_>, _>>()?;
        Ok(all.into_iter().filter(|m| has_home(m.platform, &self.homes)).collect())
    }

    /// Records what was done with the files of one content. False, and nothing is changed,
    /// when they are not what they were (`before`): a sync has added to them.
    pub fn settled(
        &self,
        hash: &str,
        before: &[Member],
        done: &Settled,
        copied: &[Placed],
    ) -> Result<bool> {
        if self.members(hash)? != before {
            return Ok(false);
        }
        let tx = self.conn.unchecked_transaction()?;
        let had: HashSet<i64> = before.iter().filter(|m| m.file.is_some()).map(|m| m.id).collect();
        let kept = done.keep.iter().map(|(id, path)| (*id, path, None));
        let placed = kept.chain(copied.iter().map(|c| (c.id, &c.path, Some(c.size))));
        let mut new = Vec::new();
        for (id, path, size) in placed {
            if !had.contains(&id)
                && let Some(from) = before.iter().find(|m| m.file.is_some())
            {
                self.describe_as(id, from.id)?;
                new.push(id);
            }
            let (root, path) = self.split(path)?;
            tx.execute(
                "UPDATE media SET status = 'done', path = ?2, root_id = ?3, size = COALESCE(?4, size) WHERE id = ?1",
                params![id, path, root, size.map(|s| s as i64)],
            )?;
        }
        for (id, owner) in &done.join {
            tx.execute(
                "UPDATE media SET chosen = 1 WHERE id = ?2 AND EXISTS (SELECT 1 FROM media WHERE id = ?1 AND chosen = 1)",
                [id, owner],
            )?;
            tx.execute(
                "UPDATE media SET status = 'duplicate', size = NULL, pdq = NULL, chosen = 0, hidden = 0,
                    (path, root_id) = (SELECT path, root_id FROM media WHERE id = ?2) WHERE id = ?1",
                [id, owner],
            )?;
            tx.execute("DELETE FROM media_tags WHERE media_id = ?1", [id])?;
            tx.execute("DELETE FROM media_looks WHERE media_id = ?1", [id])?;
        }
        Self::pick_shown(&tx, before[0].id)?;
        tx.commit()?;
        for id in new {
            self.remember(id)?;
        }
        for (id, _) in &done.join {
            self.forget_look(*id);
        }
        Ok(true)
    }

    /// Everything that was found out about a file goes to another one with the same content.
    pub(super) fn describe_as(&self, id: i64, from: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE media SET chosen = 0,
                (size, category, score, analyzed_at, rating, untagged, pdq, width, height, text, text_old) =
                (SELECT size, category, score, analyzed_at, rating, untagged, pdq, width, height, text, text_old
                 FROM media WHERE id = ?2)
             WHERE id = ?1",
            [id, from],
        )?;
        self.conn.execute(
            "INSERT OR REPLACE INTO media_tags (media_id, tag_id, score, source)
             SELECT ?1, tag_id, score, source FROM media_tags WHERE media_id = ?2",
            [id, from],
        )?;
        self.conn.execute(
            "INSERT OR REPLACE INTO media_looks (media_id, look) SELECT ?1, look FROM media_looks WHERE media_id = ?2",
            [id, from],
        )?;
        Ok(())
    }

    /// Puts a file's fingerprint and description among those kept in memory.
    pub(super) fn remember(&self, id: i64) -> Result<()> {
        let pdq: Option<Vec<u8>> =
            self.conn.query_row("SELECT pdq FROM media WHERE id = ?1", [id], |r| r.get(0))?;
        if let Some(prints) = &mut *self.prints.borrow_mut()
            && let Some(hash) = pdq.and_then(|h| h.try_into().ok())
        {
            prints.add(id, hash);
        }
        self.reload_look(id)
    }
}

/// The files of a service that is gone with its plugin stay where they are.
fn has_home(p: Platform, homes: &Homes) -> bool {
    p.is_known() || homes.own.contains_key(&p)
}

/// Each content that a folder lacks or that a service of it has elsewhere, with that
/// folder and the size of the file.
fn missing<'a>(
    rows: &'a [Row],
    homes: &'a Homes,
    only: Option<Platform>,
) -> Vec<(&'a Path, &'a Row, u64)> {
    let mut size: HashMap<&str, u64> = HashMap::new();
    let mut there = HashSet::new();
    for r in rows {
        if let Some(root) = &r.root {
            size.entry(&r.hash).or_insert(r.size);
            if homes.of(r.platform) == Path::new(root) {
                there.insert((homes.of(r.platform), r.hash.as_str()));
            }
        }
    }
    let mut out = Vec::new();
    let mut taken = HashSet::new();
    for r in rows {
        let home = homes.of(r.platform);
        let elsewhere = r.root.as_deref().is_some_and(|root| Path::new(root) != home);
        if only.is_none_or(|p| homes.of(p) == home)
            && let Some(size) = size.get(r.hash.as_str())
            && (elsewhere || !there.contains(&(home, r.hash.as_str())))
            && taken.insert((home, &r.hash))
        {
            out.push((home, r, *size));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::db::{AnalysisTarget, Targets};

    fn at(name: &str) -> PathBuf {
        std::env::temp_dir().join("likes-homes").join(name)
    }

    fn homes(own: &[(Platform, &str)]) -> Homes {
        Homes { shared: at("all"), own: own.iter().map(|(p, f)| (*p, at(f))).collect() }
    }

    fn file(folder: &str, name: &str) -> String {
        at(folder).join("Art").join(name).to_string_lossy().into_owned()
    }

    fn member(id: i64, platform: Platform, stored: Option<(&str, &str)>) -> Member {
        let file = stored.map(|(root, name)| Stored {
            path: file(root, name),
            root: at(root).to_str().map(str::to_string),
        });
        Member { id, platform, file }
    }

    /// With every file on the disk.
    fn settle(members: &[Member], homes: &Homes, only: Option<Platform>) -> Settled {
        super::settle(members, homes, only, &|_| true)
    }

    const X: Platform = Platform::X;
    const PIXIV: Platform = Platform::PIXIV;

    #[::std::prelude::v1::test]
    fn a_service_takes_its_files_and_leaves_the_others_theirs() {
        let own = homes(&[(PIXIV, "pixiv")]);
        // its only file
        let only = [member(1, PIXIV, Some(("all", "a")))];
        let gone = vec![file("all", "a")];
        let moved = Settled { copy: vec![1], gone, ..Default::default() };
        assert_eq!(settle(&only, &own, Some(PIXIV)), moved);
        // X refers to the same file: it stays and becomes X's
        let both = [member(1, PIXIV, Some(("all", "a"))), member(2, X, None)];
        let shared =
            Settled { copy: vec![1], keep: vec![(2, file("all", "a"))], ..Default::default() };
        assert_eq!(settle(&both, &own, Some(PIXIV)), shared);
        assert_eq!(settle(&both, &own, None), shared);
        // the other way round: a copy for Pixiv, X is not touched
        let of_x = [member(1, X, Some(("all", "a"))), member(2, PIXIV, None)];
        let copy = Settled { copy: vec![2], ..Default::default() };
        assert_eq!(settle(&of_x, &own, Some(PIXIV)), copy);
        // both have theirs: nothing to do
        let done = [member(1, X, Some(("all", "a"))), member(2, PIXIV, Some(("pixiv", "a")))];
        let nothing = Settled { keep: vec![(2, file("pixiv", "a"))], ..Default::default() };
        assert_eq!(settle(&done, &own, Some(PIXIV)), nothing);
    }

    #[::std::prelude::v1::test]
    fn back_in_the_common_folder_one_file_is_left() {
        let common = homes(&[]);
        let both = [member(1, X, Some(("all", "a"))), member(2, PIXIV, Some(("pixiv", "b")))];
        let joined = Settled {
            keep: vec![(1, file("all", "a"))],
            join: vec![(2, 1)],
            gone: vec![file("pixiv", "b")],
            ..Default::default()
        };
        assert_eq!(settle(&both, &common, Some(PIXIV)), joined);
        // a common folder that has changed: one file goes there
        let old = [member(1, X, Some(("old", "a"))), member(2, PIXIV, None)];
        let gone = vec![file("old", "a")];
        let moved = Settled { copy: vec![1], gone, ..Default::default() };
        assert_eq!(settle(&old, &common, None), moved);
        // a service whose files are in an earlier folder keeps the one that Pixiv leaves
        let own = homes(&[(PIXIV, "pixiv")]);
        let old = [member(1, PIXIV, Some(("old", "a"))), member(2, X, None)];
        let kept =
            Settled { copy: vec![1], keep: vec![(2, file("old", "a"))], ..Default::default() };
        assert_eq!(settle(&old, &own, Some(PIXIV)), kept);
        // when everything is put in order, X's goes on to the common folder
        let all = Settled { copy: vec![2, 1], gone: vec![file("old", "a")], ..Default::default() };
        let mut found = settle(&old, &own, None);
        found.copy.sort_by_key(|id| -id);
        assert_eq!(found, all);
    }

    #[::std::prelude::v1::test]
    fn the_last_file_on_the_disk_is_not_given_up() {
        let both = [member(1, X, Some(("all", "a"))), member(2, PIXIV, Some(("pixiv", "b")))];
        let left = |name: &'static str| move |f: &Stored| f.path.ends_with(name);
        // X's was deleted by hand: Pixiv's takes its place, and X refers to it
        let found = super::settle(&both, &homes(&[]), Some(PIXIV), &left("b"));
        let gone = vec![file("pixiv", "b")];
        let taken = Settled { copy: vec![2], join: vec![(1, 2)], gone, ..Default::default() };
        assert_eq!(found, taken);
        // none is left: only the records are put in order
        let none = super::settle(&both, &homes(&[]), Some(PIXIV), &|_| false);
        assert_eq!(none, settle(&both, &homes(&[]), Some(PIXIV)));
    }

    fn queued(db: &mut Db, platform: Platform, source: Source, url: &str) -> i64 {
        let post = Post {
            platform,
            id: url.into(),
            author: "a".into(),
            title: "t".into(),
            permalink: format!("https://example.com/{url}"),
            created_at: None,
            community: None,
            nsfw: false,
            media: vec![MediaRef { url: url.into(), kind: MediaKind::Image }],
        };
        db.upsert_post(&post, source, 0, false).unwrap();
        db.pending_media(100).unwrap().iter().find(|m| m.url == url).unwrap().id
    }

    fn shown(db: &Db) -> Vec<i64> {
        db.search(&MediaQuery { limit: 50, ..Default::default() })
            .unwrap()
            .items
            .iter()
            .map(|m| m.id)
            .collect()
    }

    /// Settles one content as the daemon does, without touching the disk.
    fn go(db: &Db, hash: &str, homes: &Homes, only: Option<Platform>, to: &str) -> Settled {
        let before = db.members(hash).unwrap();
        let done = settle(&before, homes, only);
        let copied: Vec<_> = done
            .copy
            .iter()
            .map(|id| Placed { id: *id, path: file(to, &format!("{id}.png")), size: 10 })
            .collect();
        assert!(db.settled(hash, &before, &done, &copied).unwrap());
        done
    }

    #[::std::prelude::v1::test]
    fn the_same_file_in_two_folders_is_one_card() {
        let mut db = Db::open_in_memory().unwrap();
        db.set_homes(&homes(&[])).unwrap();
        let x = queued(&mut db, X, Source::X_LIKES, "x");
        let pixiv = queued(&mut db, PIXIV, Source::PIXIV_BOOKMARKS, "p");
        let alone = queued(&mut db, PIXIV, Source::PIXIV_BOOKMARKS, "alone");
        db.mark_done(x, "h", &file("all", "x.png"), 10, Some("art"), None).unwrap();
        let tag = NewTag {
            kind: TagKind::General,
            key: "sky".into(),
            name: "sky".into(),
            fandom: None,
            score: 0.9,
        };
        db.set_analysis(x, &[tag], Some("general")).unwrap();
        db.mark_duplicate(pixiv, "h", x).unwrap();
        db.mark_done(alone, "g", &file("all", "alone.png"), 7, Some("art"), None).unwrap();
        assert!(db.unplaced(None).unwrap().is_empty());

        let own = homes(&[(PIXIV, "pixiv")]);
        // before it is chosen: what would move
        assert_eq!(db.plan(&own, Some(PIXIV)).unwrap(), (2, 17, 1));
        db.set_homes(&own).unwrap();
        assert_eq!(db.unplaced(Some(PIXIV)).unwrap(), ["h", "g"]);
        let stats = db.stats(&own).unwrap();
        let rest = |platform| Misplaced { platform, files: 2, bytes: 17 };
        assert_eq!(stats.misplaced, [rest(Some(PIXIV)), rest(None)]);
        // a new post of the same picture is for its own folder
        assert_eq!(db.find_by_hash("h", PIXIV).unwrap(), None);
        assert_eq!(db.find_by_hash("h", X).unwrap().unwrap().0, x);

        go(&db, "h", &own, Some(PIXIV), "pixiv");
        go(&db, "g", &own, Some(PIXIV), "pixiv");
        assert!(
            db.unplaced(None).unwrap().is_empty() && db.stats(&own).unwrap().misplaced.is_empty()
        );
        let copy = db.media_by_id(pixiv).unwrap().unwrap();
        assert_eq!(copy.path, Some(file("pixiv", &format!("{pixiv}.png"))));
        assert_eq!((copy.tags.len(), copy.category.as_deref()), (1, Some("art")));
        assert_eq!(copy.copies.iter().filter(|c| c.exact).count(), 1);
        assert_eq!(shown(&db).len(), 2, "one card for the two files");
        // nothing to separate: they are the same
        db.separate_copies(x).unwrap();
        assert_eq!(shown(&db).len(), 2);
        // nor does a sync find them changed
        let targets: Vec<AnalysisTarget> = db.analysis_targets(Targets::New).unwrap();
        assert!(targets.iter().all(|t| t.id == alone));

        // a sync has added a post meanwhile: nothing is written
        let before = db.members("h").unwrap();
        let late = queued(&mut db, X, Source::X_LIKES, "late");
        db.mark_duplicate(late, "h", x).unwrap();
        assert!(!db.settled("h", &before, &Settled::default(), &[]).unwrap());

        // back in the common folder
        let common = homes(&[]);
        db.set_homes(&common).unwrap();
        assert_eq!(db.unplaced(None).unwrap(), ["h", "g"]);
        let done = go(&db, "h", &common, Some(PIXIV), "all");
        assert_eq!(done.gone, [file("pixiv", &format!("{pixiv}.png"))]);
        assert_eq!(db.members("h").unwrap().iter().filter(|m| m.file.is_some()).count(), 1);
        assert_eq!(shown(&db).len(), 2);
    }

    #[::std::prelude::v1::test]
    fn a_folder_inside_the_common_one() {
        let mut db = Db::open_in_memory().unwrap();
        db.set_homes(&homes(&[])).unwrap();
        let x = queued(&mut db, X, Source::X_LIKES, "x");
        db.mark_done(x, "h", &file("all", "x.png"), 10, Some("art"), None).unwrap();
        let inside = homes(&[(PIXIV, "all/Pixiv")]);
        assert!(!db.others_inside(&at("all/Pixiv"), &inside).unwrap());
        // X's pictures are there: they would become Pixiv's
        assert!(db.others_inside(&at("all/Art"), &homes(&[(PIXIV, "all/Art")])).unwrap());

        db.set_homes(&inside).unwrap();
        let p = queued(&mut db, PIXIV, Source::PIXIV_BOOKMARKS, "p");
        db.mark_done(p, "g", &file("all/Pixiv", "p.png"), 10, Some("art"), None).unwrap();
        assert!(db.unplaced(None).unwrap().is_empty());
        // back in the common folder: they are to go up
        db.set_homes(&homes(&[])).unwrap();
        assert_eq!(db.unplaced(None).unwrap(), ["g"]);
        let done = go(&db, "g", &homes(&[]), None, "all");
        assert_eq!((done.copy, done.gone), (vec![p], vec![file("all/Pixiv", "p.png")]));
        assert!(db.unplaced(None).unwrap().is_empty());
    }
}
