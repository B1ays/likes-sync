use rusqlite::Connection;

use super::schema::SCHEMA;
use super::*;
use crate::fingerprint::Fingerprint;
use crate::model::*;

fn post(id: &str, urls: &[&str]) -> Post {
    Post {
        platform: Platform::REDDIT,
        id: id.into(),
        author: "alice".into(),
        title: "t".into(),
        permalink: "https://reddit.com/x".into(),
        created_at: None,
        community: Some("pics".into()),
        nsfw: false,
        media: urls
            .iter()
            .map(|u| MediaRef { url: u.to_string(), kind: MediaKind::Image })
            .collect(),
    }
}

#[test]
fn post_dedup_and_pipeline() {
    let mut db = Db::open_in_memory().unwrap();
    assert!(db.upsert_post(&post("a", &["u1", "u2"]), Source::REDDIT_UPVOTED, 0, false).unwrap());
    assert!(!db.upsert_post(&post("a", &["u1", "u2"]), Source::REDDIT_UPVOTED, 0, false).unwrap());
    // same post seen in another feed is new for that feed, but media is not duplicated
    assert!(db.upsert_post(&post("a", &["u1", "u2"]), Source::REDDIT_SAVED, 0, false).unwrap());
    assert!(db.has_post_source(Platform::REDDIT, "a", Source::REDDIT_SAVED).unwrap());
    let pending = db.pending_media(10).unwrap();
    assert_eq!(pending.len(), 2);

    db.mark_done(pending[0].id, "h1", "C:/x/1.jpg", 100, Some("photo"), Some(0.9)).unwrap();
    assert_eq!(
        db.find_by_hash("h1", Platform::REDDIT).unwrap(),
        Some((pending[0].id, "C:/x/1.jpg".into()))
    );
    db.mark_duplicate(pending[1].id, "h1", pending[0].id).unwrap();

    let s = db.stats(&Homes { shared: "C:/x".into(), ..Default::default() }).unwrap();
    assert_eq!(s.total_files, 1);
    assert_eq!(s.total_bytes, 100);
    assert_eq!(s.duplicates, 1);
    assert_eq!(s.by_category[0].key, "photo");
    assert_eq!(db.recent_media(10).unwrap().len(), 1);
    let reddit = s.by_platform.iter().find(|p| p.platform == Platform::REDDIT).unwrap();
    assert_eq!((reddit.files, reddit.bytes), (1, 100));
    assert!(reddit.last_download.is_some());
    let x = s.by_platform.iter().find(|p| p.platform == Platform::X).unwrap();
    assert_eq!(x.files, 0);
}

/// Stores a file of a post in `platform` with its fingerprint; returns its id.
fn stored(
    db: &mut Db,
    platform: Platform,
    name: &str,
    order: i64,
    side: u32,
    hash: [u8; 32],
) -> i64 {
    let mut p = post(name, &[name]);
    p.platform = platform;
    let source = if platform == Platform::X { Source::X_LIKES } else { Source::REDDIT_UPVOTED };
    db.upsert_post(&p, source, order, false).unwrap();
    let id = db.pending_media(10).unwrap().iter().find(|m| m.post_id == name).unwrap().id;
    db.mark_done(id, name, &format!("C:/x/{name}.jpg"), 100, Some("art"), None).unwrap();
    db.set_fingerprint(id, Some(&Fingerprint { width: side, height: side, hash: Some(hash) }))
        .unwrap();
    id
}

fn found(db: &Db, q: MediaQuery) -> Vec<i64> {
    let r = db.search(&q).unwrap();
    assert_eq!(r.total as usize, r.items.len());
    r.items.iter().map(|m| m.id).collect()
}

#[test]
fn copies_are_one_card() {
    let mut db = Db::open_in_memory().unwrap();
    let h = [0b1010_1010u8; 32];
    let mut close = h;
    close[0] ^= 0b11_1111; // 6 bits
    let mut far = h;
    far[1] ^= 0b111_1111; // 7 bits
    let a = stored(&mut db, Platform::REDDIT, "a", 10, 500, h);
    let other = stored(&mut db, Platform::REDDIT, "other", 20, 900, far);
    let b = stored(&mut db, Platform::X, "b", 30, 1000, close);

    // the larger copy is shown, at the place of the newest one
    assert_eq!(found(&db, MediaQuery::default()), [b, other]);
    assert_eq!(found(&db, MediaQuery { oldest_first: true, ..Default::default() }), [other, b]);
    // both services find it
    assert_eq!(
        found(&db, MediaQuery { platforms: vec![Platform::REDDIT], ..Default::default() }),
        [b, other]
    );
    assert_eq!(found(&db, MediaQuery { platforms: vec![Platform::X], ..Default::default() }), [b]);
    // and the tags of every copy, counted once
    let tag = NewTag {
        kind: TagKind::General,
        key: "rain".into(),
        name: "rain".into(),
        fandom: None,
        score: 0.9,
    };
    db.set_analysis(a, std::slice::from_ref(&tag), None).unwrap();
    let rain = MediaQuery {
        tags: vec![TagRef { kind: TagKind::General, name: "rain".into() }],
        ..Default::default()
    };
    assert_eq!(found(&db, rain), [b]);
    db.set_analysis(b, &[tag], None).unwrap();
    assert_eq!(db.top_tags(None, 10).unwrap()[0].files, 1);

    let copies = db.media_by_id(b).unwrap().unwrap().copies;
    assert_eq!(
        copies.iter().map(|c| (c.id, c.shown, c.exact)).collect::<Vec<_>>(),
        [(b, true, false), (a, false, false)]
    );
    assert!(db.media_by_id(other).unwrap().unwrap().copies.is_empty());

    // the user prefers the smaller one; a new, even larger copy does not change that
    assert!(db.show_copy(a).unwrap());
    let c = stored(&mut db, Platform::X, "c", 5, 2000, h);
    assert_eq!(found(&db, MediaQuery::default()), [a, other]);

    // separated for good, also when the fingerprints are computed again
    assert!(db.separate_copies(a).unwrap());
    assert_eq!(found(&db, MediaQuery::default()), [b, other, a, c]);
    let again = Fingerprint { width: 500, height: 500, hash: Some(h) };
    assert!(!db.set_fingerprint(a, Some(&again)).unwrap());
    assert_eq!(found(&db, MediaQuery::default()), [b, other, a, c]);
    assert!(!db.show_copy(999).unwrap());
}

#[test]
fn a_replaced_fingerprint_no_longer_joins() {
    let mut db = Db::open_in_memory().unwrap();
    let a = stored(&mut db, Platform::REDDIT, "a", 10, 500, [1; 32]);
    let print = |byte| Fingerprint { width: 500, height: 500, hash: Some([byte; 32]) };
    db.set_fingerprint(a, Some(&print(0xF0))).unwrap();
    let old = stored(&mut db, Platform::REDDIT, "old", 20, 500, [1; 32]);
    assert_eq!(found(&db, MediaQuery::default()), [old, a]);
    let new = stored(&mut db, Platform::REDDIT, "new", 30, 900, [0xF0; 32]);
    assert_eq!(found(&db, MediaQuery::default()), [new, old]);
    // a file that is to be downloaded again is not a copy to join
    db.conn.execute("UPDATE media SET status = 'pending' WHERE id = ?1", [old]).unwrap();
    assert!(!db.set_fingerprint(a, Some(&print(1))).unwrap());
}

#[test]
fn exact_copies_are_listed() {
    let mut db = Db::open_in_memory().unwrap();
    let a = stored(&mut db, Platform::REDDIT, "a", 10, 500, [7; 32]);
    let mut p = post("twin", &["twin"]);
    p.platform = Platform::X;
    db.upsert_post(&p, Source::X_LIKES, 20, false).unwrap();
    let twin = db.pending_media(10).unwrap()[0].id;
    db.mark_duplicate(twin, "a", a).unwrap();

    assert_eq!(found(&db, MediaQuery { platforms: vec![Platform::X], ..Default::default() }), [a]);
    let copies = db.media_by_id(a).unwrap().unwrap().copies;
    assert_eq!(copies.len(), 2);
    assert_eq!(
        (copies[1].id, copies[1].exact, copies[1].width, copies[1].size),
        (twin, true, Some(500), Some(100))
    );
    let x = db
        .stats(&Homes::default())
        .unwrap()
        .by_platform
        .into_iter()
        .find(|p| p.platform == Platform::X)
        .unwrap();
    assert_eq!((x.files, x.pictures), (0, 1));
    // nothing to separate: the same file cannot be two cards
    db.separate_copies(a).unwrap();
    assert_eq!(db.media_by_id(a).unwrap().unwrap().copies.len(), 2);
}

#[test]
fn nsfw_parked_and_requeued() {
    let mut db = Db::open_in_memory().unwrap();
    let mut p = post("n", &["u9"]);
    p.nsfw = true;
    db.upsert_post(&p, Source::REDDIT_SAVED, 0, false).unwrap();
    db.upsert_post(&post("s", &["u10"]), Source::REDDIT_SAVED, 0, false).unwrap();
    assert_eq!(db.set_nsfw_allowed(Platform::REDDIT, false, true).unwrap(), 1);
    assert_eq!(db.pending_count().unwrap(), 1);
    assert_eq!(db.set_nsfw_allowed(Platform::REDDIT, true, true).unwrap(), 1);
    assert_eq!(db.pending_count().unwrap(), 2);

    // skipped because the image looked 18+: back when the image check is turned off
    let id = db.pending_media(10).unwrap().into_iter().find(|m| m.post_id == "s").unwrap().id;
    db.mark_skipped(id, NSFW_IMAGE_SKIP).unwrap();
    assert_eq!(db.set_nsfw_allowed(Platform::REDDIT, false, true).unwrap(), 1); // parks "n" only
    assert_eq!(db.pending_count().unwrap(), 0);
    db.set_nsfw_allowed(Platform::REDDIT, false, false).unwrap();
    assert_eq!(db.pending_count().unwrap(), 1);
}

fn tag(kind: TagKind, key: &str, name: &str, score: f32) -> NewTag {
    NewTag { kind, key: key.into(), name: name.into(), fandom: None, score }
}

#[test]
fn similar_pictures_are_searched_like_the_library() {
    let mut db = Db::open_in_memory().unwrap();
    // a direction of its own for every kind of picture, and a little of another one
    let look = |kind: usize, own: usize, part: f32| -> Vec<f32> {
        let mut v = vec![0.; 768 + 768];
        for model in [0, 768] {
            (v[model + kind], v[model + own]) = (1., part);
        }
        v
    };
    let mut add = |platform, name: &str, order, hash: u8, look: &[f32]| {
        let id = stored(&mut db, platform, name, order, 500, [hash; 32]);
        db.set_look(id, look).unwrap();
        id
    };
    let source = add(Platform::REDDIT, "source", 10, 0b0000_0001, &look(0, 10, 0.));
    let far = add(Platform::X, "far", 20, 0b0001_1111, &look(0, 11, 0.9));
    let close = add(Platform::REDDIT, "close", 30, 0b1110_0011, &look(0, 12, 0.5));
    // a version of the same drawing: one bit in every byte
    let version = add(Platform::X, "version", 40, 0b1110_0010, &look(0, 13, 0.6));
    let other = add(Platform::X, "other", 50, 0b1111_1111, &look(1, 14, 0.5));
    db.set_analysis(close, &[tag(TagKind::General, "rain", "rain", 0.9)], None).unwrap();
    db.set_analysis(version, &[tag(TagKind::General, "rain", "rain", 0.9)], None).unwrap();

    let like = MediaQuery { similar_to: Some(source), ..Default::default() };
    assert_eq!(found(&db, like.clone()), [close, far]);
    let r = db.search(&like).unwrap();
    assert_eq!(r.items[0].variants.iter().map(|m| m.id).collect::<Vec<_>>(), [version]);
    assert!(r.items[1].variants.is_empty());
    let facets = r.similar.unwrap();
    assert_eq!(facets.tags.iter().map(|t| t.files).collect::<Vec<_>>(), [1]);
    assert_eq!(
        facets.platforms.iter().map(|p| (p.platform, p.files)).collect::<Vec<_>>(),
        [(Platform::X, 2), (Platform::REDDIT, 1)]
    );

    // filters and dates work among them; the counts stay
    let on_x = MediaQuery { platforms: vec![Platform::X], ..like.clone() };
    assert_eq!(found(&db, on_x.clone()), [version, far]);
    assert_eq!(db.search(&on_x).unwrap().similar.unwrap(), facets);
    assert_eq!(found(&db, MediaQuery { by_date: true, ..on_x.clone() }), [version, far]);
    assert_eq!(found(&db, MediaQuery { oldest_first: true, ..on_x }), [far, version]);

    // a picture described after the first search is found too
    let new = stored(&mut db, Platform::REDDIT, "new", 60, 500, [0b0101_0101; 32]);
    assert_eq!(db.without_look().unwrap(), [new]);
    assert_eq!(
        found(&db, MediaQuery { similar_to: Some(new), ..Default::default() }),
        Vec::<i64>::new()
    );
    db.set_look(new, &look(1, 15, 0.5)).unwrap();
    assert_eq!(found(&db, MediaQuery { similar_to: Some(new), ..Default::default() }), [other]);
    // PixAI goes over the library: pictures are compared with those of the same model
    let to_pixai = |db: &Db| {
        let targets = db.analysis_targets(Targets::NotPixai).unwrap();
        targets.into_iter().map(|t| t.id).collect::<Vec<_>>()
    };
    assert_eq!(to_pixai(&db), [source, far, close, version, other, new]);
    let pixai = |kind: usize, own: usize| {
        let mut v = vec![0.; 1024 + 768];
        for model in [0, 1024] {
            (v[model + kind], v[model + own]) = (1., 0.5);
        }
        v
    };
    for (id, own) in [(source, 10), (far, 11)] {
        db.set_analysis(id, &[], Some("general")).unwrap();
        db.set_look(id, &pixai(0, own)).unwrap();
    }
    assert_eq!(found(&db, like.clone()), [far]);
    assert_eq!(found(&db, MediaQuery { similar_to: Some(close), ..Default::default() }), [version]);
    assert_eq!(to_pixai(&db), [close, version, other, new]);

    // by words: what SigLIP sees counts, whichever tagger was there beside it
    let words = |kind: usize| {
        let mut v = vec![0.; 768];
        v[kind] = 1.;
        v
    };
    let described = |db: &Db, q: &MediaQuery, kind| {
        let r = db.search_described(q, &words(kind)).unwrap();
        assert!(r.similar.is_some());
        r.items.iter().map(|m| (m.id, m.variants.len())).collect::<Vec<_>>()
    };
    let all = MediaQuery::default();
    let first = described(&db, &all, 0);
    assert_eq!(first[0], (source, 0));
    // the two of another kind do not fit
    assert_eq!(first.iter().map(|(_, more)| 1 + more).sum::<usize>(), 4);
    let mut second: Vec<_> = described(&db, &all, 1).into_iter().map(|(id, _)| id).collect();
    second.sort_unstable();
    assert_eq!(second, [other, new]);
    // these have only a little of it, but nothing has more
    assert_eq!(described(&db, &all, 14), [(other, 0)]);
    assert!(described(&db, &all, 700).is_empty());
    let on_x = MediaQuery { platforms: vec![Platform::X], ..all.clone() };
    assert!(described(&db, &on_x, 0).iter().all(|(id, _)| [far, version].contains(id)));
    let by_date = MediaQuery { by_date: true, ..all.clone() };
    assert_eq!(described(&db, &by_date, 1)[0].0, new);
    assert!(db.search_described(&all, &[1.; 5]).is_err());

    // descriptions from before SigLIP: the tagger's part stays, and SigLIP's is added
    assert!(!db.lacks_only_siglip(far).unwrap());
    db.conn
        .execute("UPDATE media_looks SET look = substr(look, 1, 1024) WHERE media_id = ?1", [far])
        .unwrap();
    db.looks.replace(None);
    assert_eq!(db.without_look().unwrap(), [far]);
    assert_eq!(db.with_look().unwrap(), 5);
    assert!(db.lacks_only_siglip(far).unwrap());
    assert_eq!(to_pixai(&db), [close, version, other, new]);
    assert!(found(&db, like.clone()).is_empty());
    db.add_siglip_look(far, &pixai(0, 11)[1024..]).unwrap();
    assert_eq!(found(&db, like), [far]);
    assert!(db.without_look().unwrap().is_empty());

    // a file that cannot be decoded is not tried again
    db.set_look(new, &[]).unwrap();
    assert!(db.without_look().unwrap().is_empty());
    db.set_analysis(new, &[], None).unwrap();
    assert_eq!(to_pixai(&db), [close, version, other]);
}

#[test]
fn library_follows_the_feed() {
    let mut db = Db::open_in_memory().unwrap();
    let order = |db: &Db| -> Vec<String> {
        db.search(&MediaQuery::default()).unwrap().items.into_iter().map(|m| m.url).collect()
    };
    let finish = |db: &Db| {
        for m in db.pending_media(10).unwrap() {
            db.mark_done(m.id, &m.url, &format!("C:/x/{}.jpg", m.url), 1, None, None).unwrap();
        }
    };
    // a first sync gets the newest like and breaks off
    db.upsert_post(&post("3", &["3a", "3b"]), Source::REDDIT_SAVED, 1000, true).unwrap();
    finish(&db);
    // the next one starts over; the older like is found later but stays below
    db.upsert_post(&post("3", &["3a", "3b"]), Source::REDDIT_SAVED, 2000, true).unwrap();
    db.upsert_post(&post("2", &["2"]), Source::REDDIT_SAVED, 1999, true).unwrap();
    finish(&db);
    assert_eq!(order(&db), ["3a", "3b", "2"]);
    // a later sync goes on top; known posts stay where they are
    db.upsert_post(&post("4", &["4"]), Source::REDDIT_SAVED, 3000, false).unwrap();
    db.upsert_post(&post("2", &["2"]), Source::REDDIT_SAVED, 2999, false).unwrap();
    finish(&db);
    assert_eq!(order(&db), ["4", "3a", "3b", "2"]);
}

#[test]
fn migration_orders_existing_files_by_feed() {
    let conn = Connection::open_in_memory().unwrap();
    for sql in &SCHEMA[..3] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 3;
         INSERT INTO sync_runs (started_at, trigger) VALUES
            ('2026-12-01T10:00:00.123456789+00:00', 'manual'), ('2026-12-02T10:00:00+00:00', 'manual');
         INSERT INTO posts (platform, post_id, author, title, permalink, first_seen) VALUES
            ('reddit', 'b', '', '', '', '2026-12-01T10:00:01.5+00:00'),
            ('reddit', 'a', '', '', '', '2026-12-01T10:00:02.5+00:00'),
            ('reddit', 'c', '', '', '', '2026-12-02T10:00:01.5+00:00');
         INSERT INTO media (platform, post_id, source, idx, url, kind, status, downloaded_at) VALUES
            ('reddit', 'b', 'reddit_saved', 0, 'b', 'image', 'done', '2026-12-01T10:01:00+00:00'),
            ('reddit', 'a', 'reddit_saved', 0, 'a', 'image', 'done', '2026-12-01T10:02:00+00:00'),
            ('reddit', 'c', 'reddit_saved', 0, 'c', 'image', 'done', '2026-12-02T10:01:00+00:00');",
    )
    .unwrap();
    let db = Db::init(conn).unwrap();
    let ids: Vec<String> =
        db.search(&MediaQuery::default()).unwrap().items.into_iter().map(|m| m.post_id).collect();
    assert_eq!(ids, ["c", "b", "a"]);
}

#[test]
fn files_with_tags_from_post_texts_are_analyzed_again() {
    let conn = Connection::open_in_memory().unwrap();
    for sql in &SCHEMA[..11] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "PRAGMA user_version = 11;
         INSERT INTO media (id, platform, post_id, source, idx, url, kind, status, path, analyzed_at) VALUES
            (1, 'reddit', 'a', 'reddit_saved', 0, 'a', 'image', 'done', 'C:/x/a.jpg', '2026-12-01'),
            (2, 'reddit', 'b', 'reddit_saved', 0, 'b', 'image', 'done', 'C:/x/b.jpg', '2026-12-01'),
            (3, 'reddit', 'c', 'reddit_saved', 0, 'c', 'image', 'done', 'C:/x/c.jpg', '2026-12-01');
         INSERT INTO tags (id, kind, key, name) VALUES
            (1, 'fandom', 'lookingglass', 'Looking Glass'), (2, 'general', 'rain', 'rain'),
            (3, 'character', 'alice', 'Alice');",
    )
    .unwrap();
    for (file, tag, score, source) in [
        (1, 1, 1.0, "text"),
        (1, 2, 0.8, "model"),
        (2, 2, 0.9f32, "model"),
        // the name was in the text too: its score is not the model's
        (3, 3, 0.9, "model"),
    ] {
        conn.execute(
            "INSERT INTO media_tags (media_id, tag_id, score, source) VALUES (?1, ?2, ?3, ?4)",
            (file, tag, score, source),
        )
        .unwrap();
    }
    let db = Db::init(conn).unwrap();
    let left = db.analysis_targets(Targets::Untagged).unwrap();
    assert_eq!(left.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 3]);
    let tags = db.media_tags(1).unwrap();
    assert_eq!(tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["rain"]);
}

#[test]
fn descriptions_keep_the_part_of_the_tagger() {
    let conn = Connection::open_in_memory().unwrap();
    for sql in &SCHEMA[..12] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch("PRAGMA user_version = 12;").unwrap();
    // WD Tagger with CLIP, PixAI with CLIP, a file that cannot be decoded
    for (id, numbers) in [(1, 768 + 512), (2, 1024 + 512), (3, 0)] {
        conn.execute(
            "INSERT INTO media (id, platform, post_id, source, idx, url, kind, status, path, analyzed_at)
             VALUES (?1, 'reddit', ?1, 'reddit_saved', 0, ?1, 'image', 'done', 'C:/x.jpg', '2026-12-01')",
            [id],
        )
        .unwrap();
        conn.execute("INSERT INTO media_looks VALUES (?1, zeroblob(?2))", [id, numbers]).unwrap();
    }
    let db = Db::init(conn).unwrap();
    assert_eq!(db.without_look().unwrap(), [1, 2]);
    assert_eq!([1, 2, 3].map(|id| db.lacks_only_siglip(id).unwrap()), [true, true, false]);
    let left = db.analysis_targets(Targets::NotPixai).unwrap();
    assert_eq!(left.iter().map(|t| t.id).collect::<Vec<_>>(), [1]);
}

#[test]
fn pictures_read_before_are_read_again() {
    let conn = Connection::open_in_memory().unwrap();
    for sql in &SCHEMA[..13] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch("PRAGMA user_version = 13;").unwrap();
    for (id, text) in [(1, Some("HUNGRY")), (2, Some("")), (3, None)] {
        conn.execute(
            "INSERT INTO posts (platform, post_id, author, title, permalink, first_seen)
             VALUES ('reddit', ?1, '', '', '', '2026-12-01')",
            [id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO media (id, platform, post_id, source, idx, url, kind, status, path, group_id, feed_order, text)
             VALUES (?1, 'reddit', ?1, 'reddit_saved', 0, ?1, 'image', 'done', 'C:/x.jpg', ?1, -?1, ?2)",
            rusqlite::params![id, text],
        )
        .unwrap();
    }
    let db = Db::init(conn).unwrap();
    // never read ones go first
    assert_eq!(db.without_text().unwrap(), [3, 1, 2]);
    let q = MediaQuery { text: vec!["hungry".into()], ..Default::default() };
    assert_eq!(found(&db, q), [1]);
    db.set_text(1, "SO HUNGRY").unwrap();
    assert_eq!(db.without_text().unwrap(), [3, 2]);
}

#[test]
fn filter_by_platform_preserves_date_order() {
    let mut db = Db::open_in_memory().unwrap();
    for (order, (name, source)) in
        [("a", Source::REDDIT_SAVED), ("b", Source::REDDIT_UPVOTED), ("c", Source::X_LIKES)]
            .into_iter()
            .enumerate()
    {
        let mut p = post(name, &[name]);
        p.platform = source.platform().unwrap();
        db.upsert_post(&p, source, order as i64, false).unwrap();
        let id = db.pending_media(1).unwrap()[0].id;
        db.mark_done(id, name, &format!("C:/x/{name}.jpg"), 10, Some("art"), None).unwrap();
        if name == "b" {
            db.update_file(id, "C:/x/m/b.jpg", "memes").unwrap();
        }
    }
    let mut q = MediaQuery { platforms: vec![Platform::REDDIT], ..Default::default() };
    let reddit = db.search(&q).unwrap();
    assert_eq!(reddit.total, 2);
    assert_eq!(reddit.items.iter().map(|m| m.post_id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
    q.oldest_first = true;
    assert_eq!(db.search(&q).unwrap().items[0].post_id, "a");
    q.platforms = vec![Platform::X];
    let x = db.search(&q).unwrap();
    assert_eq!(x.total, 1);
    assert_eq!(x.items[0].post_id, "c");
    q.platforms.push(Platform::REDDIT);
    q.limit = 1;
    q.offset = 2;
    let both = db.search(&q).unwrap();
    assert_eq!(both.total, 3);
    assert_eq!(both.items[0].post_id, "c");
    q.offset = 0;
    q.folder = Some(FolderKind::Art);
    assert_eq!(db.search(&q).unwrap().total, 2);
    q.folder = None;
    q.platforms.clear();
    assert_eq!(db.search(&q).unwrap().total, 3);
    q.platform = Some(Platform::REDDIT);
    assert_eq!(db.search(&q).unwrap().total, 2);
}

#[test]
fn tags_and_search() {
    let mut db = Db::open_in_memory().unwrap();
    db.upsert_post(&post("p", &["a", "b", "c"]), Source::REDDIT_UPVOTED, 0, false).unwrap();
    let ids: Vec<i64> = db.pending_media(10).unwrap().iter().map(|m| m.id).collect();
    for (i, id) in ids.iter().enumerate() {
        db.mark_done(*id, &format!("h{i}"), &format!("C:/x/{i}.jpg"), 10, Some("art"), None)
            .unwrap();
    }
    let rabbit = tag(TagKind::Character, "white_rabbit_(looking_glass)", "White Rabbit", 0.98);
    let glass = tag(TagKind::Fandom, "lookingglass", "Looking Glass", 1.0);
    db.set_analysis(
        ids[0],
        &[rabbit.clone(), glass.clone(), tag(TagKind::General, "rain", "rain", 0.8)],
        Some("general"),
    )
    .unwrap();
    db.set_analysis(
        ids[1],
        &[rabbit.clone(), glass.clone(), tag(TagKind::General, "rain", "rain", 0.3)],
        None,
    )
    .unwrap();
    // a weak character guess is not shown
    db.set_analysis(
        ids[2],
        &[tag(TagKind::Character, "white_rabbit_(looking_glass)", "White Rabbit", 0.6)],
        None,
    )
    .unwrap();
    db.update_file(ids[2], "C:/x/m/2.jpg", "memes").unwrap();

    let q = |tags: Vec<(TagKind, &str)>| MediaQuery {
        tags: tags.into_iter().map(|(kind, n)| TagRef { kind, name: n.into() }).collect(),
        ..Default::default()
    };
    assert_eq!(db.search(&q(vec![(TagKind::Character, "white rabbit")])).unwrap().total, 2);
    let both = db
        .search(&q(vec![(TagKind::Character, "White Rabbit"), (TagKind::General, "rain")]))
        .unwrap();
    assert_eq!(both.total, 1);
    assert_eq!(both.items[0].id, ids[0]);
    assert_eq!(
        both.items[0].tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["White Rabbit", "Looking Glass", "rain"]
    );
    db.set_tag_threshold(0.25);
    assert_eq!(db.search(&q(vec![(TagKind::General, "rain")])).unwrap().total, 2);
    let memes = MediaQuery { folder: Some(FolderKind::Memes), ..Default::default() };
    assert_eq!(db.search(&memes).unwrap().total, 1);

    let top = db.top_tags(Some(TagKind::Character), 5).unwrap();
    assert_eq!((top[0].name.as_str(), top[0].files), ("White Rabbit", 2));
    let s = db.stats(&Homes::default()).unwrap();
    assert_eq!((s.characters, s.fandoms), (1, 1));
    assert!(db.analysis_targets(Targets::Untagged).unwrap().is_empty());
    assert_eq!(db.analysis_targets(Targets::All).unwrap().len(), 3);
    // re-analysis replaces the old tags
    db.set_analysis(ids[0], &[glass], None).unwrap();
    assert_eq!(db.media_tags(ids[0]).unwrap().len(), 1);
    // sorted without tags: done for the basic features, not for the full set
    db.set_sorted(ids[1]).unwrap();
    assert!(db.analysis_targets(Targets::New).unwrap().is_empty());
    let left = db.analysis_targets(Targets::Untagged).unwrap();
    assert_eq!(left.iter().map(|t| (t.id, t.tagged)).collect::<Vec<_>>(), [(ids[1], false)]);
    db.set_analysis(ids[1], &[], Some("general")).unwrap();
    assert!(db.analysis_targets(Targets::Untagged).unwrap().is_empty());
}

#[test]
fn retries_then_fails() {
    let mut db = Db::open_in_memory().unwrap();
    db.upsert_post(&post("b", &["u"]), Source::REDDIT_SAVED, 0, false).unwrap();
    let id = db.pending_media(1).unwrap()[0].id;
    for _ in 0..MAX_ATTEMPTS {
        db.mark_attempt_failed(id, "boom").unwrap();
    }
    assert_eq!(db.pending_count().unwrap(), 0);
    assert_eq!(db.stats(&Homes::default()).unwrap().failed, 1);
    assert_eq!(db.reset_failed().unwrap(), 1);
    assert_eq!(db.pending_count().unwrap(), 1);
}

#[test]
fn runs_and_state() {
    let db = Db::open_in_memory().unwrap();
    let id = db.start_run("manual").unwrap();
    db.finish_run(id, 3, 5, 0, None).unwrap();
    assert_eq!(db.recent_runs(5).unwrap()[0].new_files, 5);
    assert!(db.last_finished_run().unwrap().is_some());
    assert!(!db.initial_done(Source::X_LIKES).unwrap());
    db.set_source_synced(Source::X_LIKES).unwrap();
    assert!(db.initial_done(Source::X_LIKES).unwrap());
}

#[test]
fn pictures_are_found_by_their_text() {
    let mut db = Db::open_in_memory().unwrap();
    let a = stored(&mut db, Platform::REDDIT, "a", 3, 1000, [0; 32]);
    let b = stored(&mut db, Platform::X, "b", 2, 900, [0; 32]);
    let c = stored(&mut db, Platform::REDDIT, "c", 1, 900, [0xff; 32]);
    assert_eq!(db.without_text().unwrap(), [a, b, c]);
    db.set_text(b, "SO HUNGRY\nlet's eat").unwrap();
    db.set_text(c, "").unwrap();
    assert_eq!(db.without_text().unwrap(), [a]);

    let q = |t: &[&str]| MediaQuery {
        text: t.iter().map(|x| x.to_string()).collect(),
        ..Default::default()
    };
    // a and b are copies: the card of both is found by the text of either
    assert_eq!(found(&db, q(&["hungry"])), [a]);
    assert_eq!(found(&db, q(&["hungry", "lets eat"])), [a]);
    assert!(found(&db, q(&["hungry", "sleepy"])).is_empty());
    // nothing to look for is no filter
    assert_eq!(found(&db, q(&["?"])).len(), 2);
    assert_eq!(db.media_by_id(b).unwrap().unwrap().text.as_deref(), Some("SO HUNGRY\nlet's eat"));
    assert_eq!(db.media_by_id(c).unwrap().unwrap().text, None);
}

#[test]
fn a_scan_that_broke_off_is_made_up_for() {
    const SOURCE: Source = Source::REDDIT_SAVED;
    let page = |ids: &[&str]| ids.iter().map(|id| post(id, &[id])).collect::<Vec<_>>();
    let order = |db: &Db| -> Vec<String> {
        for m in db.pending_media(100).unwrap() {
            let path = format!("C:/x/{}.jpg", m.post_id);
            db.mark_done(m.id, &m.post_id, &path, 1, Some("art"), None).unwrap();
        }
        let q = MediaQuery::default();
        db.search(&q).unwrap().items.into_iter().map(|m| m.post_id).collect()
    };
    let mut db = Db::open_in_memory().unwrap();
    // the first sync reads everything, known or not
    let scan = db.begin_scan(SOURCE).unwrap();
    assert!(scan.initial && !scan.resumed);
    assert_eq!(db.record_page(&page(&["2", "1"]), SOURCE, &scan, 1000).unwrap(), (2, false));
    db.set_source_synced(SOURCE).unwrap();
    // a like of another feed in between
    let other = db.begin_scan(Source::REDDIT_UPVOTED).unwrap();
    db.record_page(&page(&["other"]), Source::REDDIT_UPVOTED, &other, 1500).unwrap();

    // five new likes, but the scan breaks off after the first page, twice
    for (top, new) in [(2000, 2), (3000, 0)] {
        let scan = db.begin_scan(SOURCE).unwrap();
        assert!(!scan.initial);
        assert_eq!(scan.resumed, top == 3000);
        assert_eq!(db.record_page(&page(&["7", "6"]), SOURCE, &scan, top).unwrap(), (new, false));
    }
    // the next one passes the posts of those and stops at the ones known before
    let scan = db.begin_scan(SOURCE).unwrap();
    assert_eq!(db.record_page(&page(&["7", "6"]), SOURCE, &scan, 4000).unwrap(), (0, false));
    assert_eq!(db.record_page(&page(&["5", "4"]), SOURCE, &scan, 3998).unwrap(), (2, false));
    assert_eq!(db.record_page(&page(&["3", "2"]), SOURCE, &scan, 3996).unwrap(), (1, false));
    assert_eq!(db.record_page(&page(&["1"]), SOURCE, &scan, 3994).unwrap(), (0, true));
    db.set_source_synced(SOURCE).unwrap();
    // the old posts it went over stay where they were
    assert_eq!(order(&db), ["7", "6", "5", "4", "3", "other", "2", "1"]);

    // an ordinary sync again: stops at the first page of known posts
    let scan = db.begin_scan(SOURCE).unwrap();
    assert!(!scan.resumed);
    assert_eq!(db.record_page(&page(&["7", "6"]), SOURCE, &scan, 5000).unwrap(), (0, true));
}

#[test]
fn a_reader_does_not_wait_for_a_write() {
    let dir = std::env::temp_dir().join(format!("likes-reader-test-{}", std::process::id()));
    let path = dir.join("likes.sqlite3");
    let mut db = Db::open(&path).unwrap();
    db.upsert_post(&post("a", &["u1"]), Source::REDDIT_SAVED, 0, false).unwrap();
    let reader = Db::open_reader(&path).unwrap();
    let pending = |r: &Db| r.stats(&Homes::default()).unwrap().pending;
    assert_eq!(pending(&reader), 1);

    let started = std::time::Instant::now();
    db.conn.execute_batch("BEGIN IMMEDIATE; UPDATE media SET status = 'failed'").unwrap();
    assert_eq!(pending(&reader), 1, "what is not finished is not seen");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    let counts = reader.snapshot(|r| {
        let before = pending(r);
        db.conn.execute_batch("COMMIT")?;
        Ok((before, pending(r)))
    });
    assert_eq!(counts.unwrap(), (1, 1), "one state for the whole snapshot");
    assert_eq!(pending(&reader), 0);
    assert!(reader.set_source_synced(Source::REDDIT_SAVED).is_err());
    drop((db, reader));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_update_of_the_database_leaves_a_copy() {
    let dir = std::env::temp_dir().join(format!("likes-copy-test-{}", std::process::id()));
    let (path, copies) = (dir.join("likes.sqlite3"), dir.join("backup"));
    std::fs::create_dir_all(&copies).unwrap();
    std::fs::write(copies.join("likes-v3.sqlite3"), "older").unwrap();
    let old = SCHEMA.len() - 1;
    let conn = Connection::open(&path).unwrap();
    for sql in &SCHEMA[..old] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", old as i64).unwrap();
    drop(conn);

    drop(Db::open(&path).unwrap());
    let names = || {
        let files = std::fs::read_dir(&copies).unwrap().flatten();
        files.map(|e| e.file_name().into_string().unwrap()).collect::<Vec<_>>()
    };
    let copy = format!("likes-v{old}.sqlite3");
    assert_eq!(names(), [copy.as_str()], "only the last copy is kept");
    let version = |p: &Path| {
        let conn = Connection::open(p).unwrap();
        conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap() as usize
    };
    assert_eq!((version(&copies.join(&copy)), version(&path)), (old, SCHEMA.len()));

    // nothing to update: the copy stays as it is
    drop(Db::open(&path).unwrap());
    assert_eq!((names(), version(&copies.join(&copy))), (vec![copy.clone()], old));

    // a newer version has changed it and did not work
    Db::go_back(&path).unwrap();
    assert_eq!(version(&path), SCHEMA.len(), "nothing to go back from");
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", SCHEMA.len() as i64 + 1).unwrap();
    drop(conn);
    assert!(Db::go_back(&path).is_err(), "the copy is from long ago");
    assert_eq!(version(&path), SCHEMA.len() + 1);
    let last = copies.join(format!("likes-v{}.sqlite3", SCHEMA.len()));
    drop(Db::open(&last).unwrap());
    Db::go_back(&path).unwrap();
    assert_eq!(version(&path), SCHEMA.len());
    assert_eq!(version(&copies.join("failed.sqlite3")), SCHEMA.len() + 1);
    drop(Db::open(&path).unwrap());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_database_of_a_newer_version_is_left_alone() {
    let dir = std::env::temp_dir().join(format!("likes-newer-test-{}", std::process::id()));
    let path = dir.join("likes.sqlite3");
    assert!(!Db::is_newer(&path));
    drop(Db::open(&path).unwrap());
    assert!(!Db::is_newer(&path));
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", SCHEMA.len() as i64 + 1).unwrap();
    drop(conn);
    assert!(Db::is_newer(&path));
    assert!(Db::open(&path).is_err());
    std::fs::remove_dir_all(&dir).ok();
}
