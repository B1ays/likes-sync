use rusqlite::Connection;

use super::schema::SCHEMA;
use super::*;
use crate::fingerprint::Fingerprint;
use crate::model::*;

fn post(id: &str, urls: &[&str]) -> Post {
    Post {
        platform: Platform::Reddit,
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
    assert!(db.upsert_post(&post("a", &["u1", "u2"]), Source::RedditUpvoted, 0, false).unwrap());
    assert!(!db.upsert_post(&post("a", &["u1", "u2"]), Source::RedditUpvoted, 0, false).unwrap());
    // same post seen in another feed is new for that feed, but media is not duplicated
    assert!(db.upsert_post(&post("a", &["u1", "u2"]), Source::RedditSaved, 0, false).unwrap());
    assert!(db.has_post_source(Platform::Reddit, "a", Source::RedditSaved).unwrap());
    let pending = db.pending_media(10).unwrap();
    assert_eq!(pending.len(), 2);

    db.mark_done(pending[0].id, "h1", "C:/x/1.jpg", 100, Some("photo"), Some(0.9)).unwrap();
    assert_eq!(db.find_by_hash("h1").unwrap(), Some((pending[0].id, "C:/x/1.jpg".into())));
    db.mark_duplicate(pending[1].id, "h1", pending[0].id).unwrap();

    let s = db.stats("C:/x").unwrap();
    assert_eq!(s.total_files, 1);
    assert_eq!(s.total_bytes, 100);
    assert_eq!(s.duplicates, 1);
    assert_eq!(s.by_category[0].key, "photo");
    assert_eq!(db.recent_media(10).unwrap().len(), 1);
    let reddit = s.by_platform.iter().find(|p| p.platform == Platform::Reddit).unwrap();
    assert_eq!((reddit.files, reddit.bytes), (1, 100));
    assert!(reddit.last_download.is_some());
    let x = s.by_platform.iter().find(|p| p.platform == Platform::X).unwrap();
    assert_eq!(x.files, 0);
}

fn google_post(id: &str) -> Post {
    let mut p = post(id, &[id]);
    p.platform = Platform::GooglePhotos;
    p
}

#[test]
fn google_page_skips_known_rows_and_keeps_pending_and_old_dated_new_media() {
    let mut db = Db::open_in_memory().unwrap();
    let source = Source::GooglePhotosLibrary;
    let known = google_post("known");
    let pending = google_post("pending");
    db.upsert_post(&known, source, 10, false).unwrap();
    db.upsert_post(&pending, source, 9, false).unwrap();
    let known_id = db.pending_media(10).unwrap().iter().find(|m| m.post_id == "known").unwrap().id;
    db.mark_done(known_id, "hash", "C:/fake/known.jpg", 100, None, None).unwrap();
    // Even INSERT OR IGNORE would trigger this sentinel; the optimized scan
    // must not attempt writes for either existing item, including pending files.
    db.conn.execute_batch(
        "CREATE TRIGGER forbid_known_insert BEFORE INSERT ON posts
         WHEN NEW.post_id IN ('known', 'pending') BEGIN SELECT RAISE(ABORT, 'known post rewritten'); END;"
    ).unwrap();
    let mut old_new = google_post("old-new");
    old_new.created_at = chrono::DateTime::from_timestamp(1, 0);
    assert_eq!(db.upsert_google_page(&[known, pending, old_new], 100, false, || false).unwrap(), 1);
    let queued = db.pending_media(10).unwrap();
    assert_eq!(
        queued.iter().map(|m| m.post_id.as_str()).collect::<Vec<_>>(),
        ["pending", "old-new"]
    );
    assert_eq!(db.stats("C:/fake").unwrap().total_files, 1);
    let known_id_order: i64 = db
        .conn
        .query_row("SELECT feed_order FROM media WHERE id = ?1", [known_id], |r| r.get(0))
        .unwrap();
    assert_eq!(known_id_order, 10);
}

#[test]
fn google_page_preserves_initial_reorder_and_partial_cancellation() {
    let mut db = Db::open_in_memory().unwrap();
    let source = Source::GooglePhotosLibrary;
    let known = google_post("known");
    db.upsert_post(&known, source, 10, false).unwrap();
    let calls = std::cell::Cell::new(0);
    assert_eq!(
        db.upsert_google_page(
            &[known, google_post("first"), google_post("later")],
            100,
            true,
            || {
                calls.set(calls.get() + 1);
                calls.get() > 2
            }
        )
        .unwrap(),
        1
    );
    let order: i64 = db
        .conn
        .query_row("SELECT feed_order FROM media WHERE post_id = 'known'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(order, 100);
    assert!(db.has_post_source(Platform::GooglePhotos, "first", source).unwrap());
    assert!(!db.has_post_source(Platform::GooglePhotos, "later", source).unwrap());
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
    let source = if platform == Platform::X { Source::XLikes } else { Source::RedditUpvoted };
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
    let a = stored(&mut db, Platform::Reddit, "a", 10, 500, h);
    let other = stored(&mut db, Platform::Reddit, "other", 20, 900, far);
    let b = stored(&mut db, Platform::X, "b", 30, 1000, close);

    // the larger copy is shown, at the place of the newest one
    assert_eq!(found(&db, MediaQuery::default()), [b, other]);
    assert_eq!(found(&db, MediaQuery { oldest_first: true, ..Default::default() }), [other, b]);
    // both services find it
    assert_eq!(
        found(&db, MediaQuery { platforms: vec![Platform::Reddit], ..Default::default() }),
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
        source: TagSource::Model,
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
fn exact_copies_are_listed() {
    let mut db = Db::open_in_memory().unwrap();
    let a = stored(&mut db, Platform::Reddit, "a", 10, 500, [7; 32]);
    let mut p = post("twin", &["twin"]);
    p.platform = Platform::X;
    db.upsert_post(&p, Source::XLikes, 20, false).unwrap();
    let twin = db.pending_media(10).unwrap()[0].id;
    db.mark_duplicate(twin, "a", a).unwrap();

    assert_eq!(found(&db, MediaQuery { platforms: vec![Platform::X], ..Default::default() }), [a]);
    let copies = db.media_by_id(a).unwrap().unwrap().copies;
    assert_eq!(copies.len(), 2);
    assert_eq!(
        (copies[1].id, copies[1].exact, copies[1].width, copies[1].size),
        (twin, true, Some(500), Some(100))
    );
    let x =
        db.stats("").unwrap().by_platform.into_iter().find(|p| p.platform == Platform::X).unwrap();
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
    db.upsert_post(&p, Source::RedditSaved, 0, false).unwrap();
    db.upsert_post(&post("s", &["u10"]), Source::RedditSaved, 0, false).unwrap();
    assert_eq!(db.set_nsfw_allowed(Platform::Reddit, false, true).unwrap(), 1);
    assert_eq!(db.pending_count().unwrap(), 1);
    assert_eq!(db.set_nsfw_allowed(Platform::Reddit, true, true).unwrap(), 1);
    assert_eq!(db.pending_count().unwrap(), 2);

    // skipped because the image looked 18+: back when the image check is turned off
    let id = db.pending_media(10).unwrap().into_iter().find(|m| m.post_id == "s").unwrap().id;
    db.mark_skipped(id, NSFW_IMAGE_SKIP).unwrap();
    assert_eq!(db.set_nsfw_allowed(Platform::Reddit, false, true).unwrap(), 1); // parks "n" only
    assert_eq!(db.pending_count().unwrap(), 0);
    db.set_nsfw_allowed(Platform::Reddit, false, false).unwrap();
    assert_eq!(db.pending_count().unwrap(), 1);
}

fn tag(kind: TagKind, key: &str, name: &str, score: f32) -> NewTag {
    NewTag {
        kind,
        key: key.into(),
        name: name.into(),
        fandom: None,
        score,
        source: TagSource::Model,
    }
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
    db.upsert_post(&post("3", &["3a", "3b"]), Source::RedditSaved, 1000, true).unwrap();
    finish(&db);
    // the next one starts over; the older like is found later but stays below
    db.upsert_post(&post("3", &["3a", "3b"]), Source::RedditSaved, 2000, true).unwrap();
    db.upsert_post(&post("2", &["2"]), Source::RedditSaved, 1999, true).unwrap();
    finish(&db);
    assert_eq!(order(&db), ["3a", "3b", "2"]);
    // a later sync goes on top; known posts stay where they are
    db.upsert_post(&post("4", &["4"]), Source::RedditSaved, 3000, false).unwrap();
    db.upsert_post(&post("2", &["2"]), Source::RedditSaved, 2999, false).unwrap();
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
fn filter_by_platform_preserves_date_order() {
    let mut db = Db::open_in_memory().unwrap();
    for (order, (name, source)) in
        [("a", Source::RedditSaved), ("b", Source::RedditUpvoted), ("c", Source::XLikes)]
            .into_iter()
            .enumerate()
    {
        let mut p = post(name, &[name]);
        p.platform = source.platform();
        db.upsert_post(&p, source, order as i64, false).unwrap();
        let id = db.pending_media(1).unwrap()[0].id;
        db.mark_done(id, name, &format!("C:/x/{name}.jpg"), 10, Some("art"), None).unwrap();
        if name == "b" {
            db.update_file(id, "C:/x/m/b.jpg", "memes").unwrap();
        }
    }
    let mut q = MediaQuery { platforms: vec![Platform::Reddit], ..Default::default() };
    let reddit = db.search(&q).unwrap();
    assert_eq!(reddit.total, 2);
    assert_eq!(reddit.items.iter().map(|m| m.post_id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
    q.oldest_first = true;
    assert_eq!(db.search(&q).unwrap().items[0].post_id, "a");
    q.platforms = vec![Platform::X];
    let x = db.search(&q).unwrap();
    assert_eq!(x.total, 1);
    assert_eq!(x.items[0].post_id, "c");
    q.platforms.push(Platform::Reddit);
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
    q.platform = Some(Platform::Reddit);
    assert_eq!(db.search(&q).unwrap().total, 2);
}

#[test]
fn tags_and_search() {
    let mut db = Db::open_in_memory().unwrap();
    db.upsert_post(&post("p", &["a", "b", "c"]), Source::RedditUpvoted, 0, false).unwrap();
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
    let s = db.stats("").unwrap();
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
    db.upsert_post(&post("b", &["u"]), Source::RedditSaved, 0, false).unwrap();
    let id = db.pending_media(1).unwrap()[0].id;
    for _ in 0..MAX_ATTEMPTS {
        db.mark_attempt_failed(id, "boom").unwrap();
    }
    assert_eq!(db.pending_count().unwrap(), 0);
    assert_eq!(db.stats("").unwrap().failed, 1);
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
    assert!(!db.initial_done(Source::XLikes).unwrap());
    db.set_source_synced(Source::XLikes).unwrap();
    assert!(db.initial_done(Source::XLikes).unwrap());
}

#[test]
fn pictures_are_found_by_their_text() {
    let mut db = Db::open_in_memory().unwrap();
    let a = stored(&mut db, Platform::Reddit, "a", 3, 1000, [0; 32]);
    let b = stored(&mut db, Platform::X, "b", 2, 900, [0; 32]);
    let c = stored(&mut db, Platform::Reddit, "c", 1, 900, [0xff; 32]);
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
fn screenshot_filter_is_independent_of_tag_confidence() {
    let mut db = Db::open_in_memory().unwrap();
    db.upsert_post(&post("screens", &["shot", "drawing"]), Source::RedditSaved, 0, false).unwrap();
    let ids: Vec<_> = db.pending_media(10).unwrap().iter().map(|m| m.id).collect();
    db.mark_done(ids[0], "screenhash", "C:/x/Screenshots/shot.png", 10, Some("screenshots"), None)
        .unwrap();
    db.mark_done(ids[1], "arthash", "C:/x/Art/drawing.png", 10, Some("art"), None).unwrap();
    db.set_analysis(ids[0], &[tag(TagKind::General, "rain", "rain", 0.55)], None).unwrap();
    let query = MediaQuery { folder: Some(FolderKind::Screenshots), ..Default::default() };
    db.set_tag_threshold(0.5);
    let before = db.search(&query).unwrap();
    assert_eq!(before.total, 1);
    assert_eq!(before.items[0].id, ids[0]);
    assert_eq!(before.items[0].tags.len(), 1);
    db.set_tag_threshold(0.6);
    let after = db.search(&query).unwrap();
    assert_eq!(after.total, 1);
    assert_eq!(after.items[0].id, ids[0]);
    assert!(after.items[0].tags.is_empty());
}

#[test]
fn every_category_remains_filterable_after_folder_rename() {
    let mut db = Db::open_in_memory().unwrap();
    let urls: Vec<_> =
        FolderKind::ALL.iter().map(|kind| format!("fixture-{}", kind.key())).collect();
    let refs: Vec<_> = urls.iter().map(String::as_str).collect();
    db.upsert_post(&post("folder-fixture", &refs), Source::RedditSaved, 0, false).unwrap();
    let pending = db.pending_media(100).unwrap();
    assert_eq!(pending.len(), FolderKind::ALL.len());
    for (kind, item) in FolderKind::ALL.into_iter().zip(pending) {
        let key = kind.key();
        let original = format!("C:/fixture/{key}/image.png");
        let renamed = format!("C:/fixture/Renamed-{key}/image.png");
        db.mark_done(item.id, &format!("hash-{key}"), &original, 10, Some(key), None).unwrap();
        db.update_file(item.id, &renamed, key).unwrap();
        let query = MediaQuery { folder: Some(kind), ..Default::default() };
        let found = db.search(&query).unwrap();
        assert_eq!(found.total, 1);
        assert_eq!(found.items[0].id, item.id);
        assert_eq!(found.items[0].category.as_deref(), Some(key));
    }
}
