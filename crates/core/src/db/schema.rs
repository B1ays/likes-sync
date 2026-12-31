//! Tables and their changes since the first version. A step that has shipped is never
//! edited: a change is a new step at the end.

use std::path::Path;

use anyhow::{Context as _, Result};
use rusqlite::Connection;

pub(super) const SCHEMA: &[&str] = &[
    // v1
    r#"
    CREATE TABLE posts (
        platform    TEXT NOT NULL,
        post_id     TEXT NOT NULL,
        author      TEXT NOT NULL,
        title       TEXT NOT NULL,
        permalink   TEXT NOT NULL,
        community   TEXT,
        nsfw        INTEGER NOT NULL DEFAULT 0,
        created_at  TEXT,
        first_seen  TEXT NOT NULL,
        PRIMARY KEY (platform, post_id)
    );
    CREATE TABLE post_sources (
        platform    TEXT NOT NULL,
        post_id     TEXT NOT NULL,
        source      TEXT NOT NULL,
        seen_at     TEXT NOT NULL,
        PRIMARY KEY (platform, post_id, source)
    );
    CREATE TABLE media (
        id            INTEGER PRIMARY KEY,
        platform      TEXT NOT NULL,
        post_id       TEXT NOT NULL,
        source        TEXT NOT NULL,
        idx           INTEGER NOT NULL,
        url           TEXT NOT NULL UNIQUE,
        kind          TEXT NOT NULL,
        status        TEXT NOT NULL DEFAULT 'pending',
        hash          TEXT,
        path          TEXT,
        size          INTEGER,
        category      TEXT,
        score         REAL,
        error         TEXT,
        attempts      INTEGER NOT NULL DEFAULT 0,
        downloaded_at TEXT
    );
    CREATE INDEX media_status ON media(status);
    CREATE INDEX media_hash ON media(hash);
    CREATE TABLE sync_runs (
        id          INTEGER PRIMARY KEY,
        started_at  TEXT NOT NULL,
        finished_at TEXT,
        trigger     TEXT NOT NULL,
        new_posts   INTEGER NOT NULL DEFAULT 0,
        new_files   INTEGER NOT NULL DEFAULT 0,
        errors      INTEGER NOT NULL DEFAULT 0,
        message     TEXT
    );
    CREATE TABLE source_state (
        source       TEXT PRIMARY KEY,
        initial_done INTEGER NOT NULL DEFAULT 0,
        last_sync    TEXT
    );
    "#,
    // v2: gallery images were requested as .jpg while Reddit serves them as .jpeg;
    // point those links at .jpeg and queue them again.
    r"
    UPDATE OR IGNORE media
       SET url = substr(url, 1, length(url) - 4) || '.jpeg', status = 'pending', attempts = 0, error = NULL
     WHERE platform = 'reddit' AND status IN ('pending', 'failed')
       AND url LIKE 'https://i.redd.it/%.jpg' AND error LIKE '%404%';
    ",
    // v3: tags from image analysis and post text
    r"
    CREATE TABLE tags (
        id      INTEGER PRIMARY KEY,
        kind    TEXT NOT NULL,
        key     TEXT NOT NULL,
        name    TEXT NOT NULL,
        fandom  TEXT,
        UNIQUE (kind, key)
    );
    CREATE TABLE media_tags (
        media_id INTEGER NOT NULL,
        tag_id   INTEGER NOT NULL,
        score    REAL NOT NULL,
        source   TEXT NOT NULL,
        PRIMARY KEY (media_id, tag_id)
    );
    CREATE INDEX media_tags_tag ON media_tags(tag_id, score);
    ALTER TABLE media ADD COLUMN analyzed_at TEXT;
    ALTER TABLE media ADD COLUMN rating TEXT;
    ",
    // v4: the library follows the feeds: a file's place is the start of the sync that
    // found it (µs) minus its position in the feed. Files used to be listed by download
    // time, and feeds come newest first, so each sync showed up backwards. Ids already
    // grow along the feed.
    r"
    ALTER TABLE media ADD COLUMN feed_order INTEGER NOT NULL DEFAULT 0;
    UPDATE media SET feed_order = COALESCE((
        SELECT CAST(strftime('%s', COALESCE(
            (SELECT MAX(r.started_at) FROM sync_runs r WHERE r.started_at <= p.first_seen), p.first_seen)) AS INTEGER)
        FROM posts p WHERE p.platform = media.platform AND p.post_id = media.post_id), 0) * 1000000 - id;
    ",
    // v5: copies of one picture (group_id) are one card. pdq: NULL = not computed yet,
    // empty = nothing to compare. An exact copy (duplicate) belongs to its original's group.
    r"
    ALTER TABLE media ADD COLUMN pdq BLOB;
    ALTER TABLE media ADD COLUMN width INTEGER;
    ALTER TABLE media ADD COLUMN height INTEGER;
    ALTER TABLE media ADD COLUMN group_id INTEGER;
    ALTER TABLE media ADD COLUMN chosen INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE media ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
    UPDATE media SET group_id = id WHERE status = 'done';
    UPDATE media SET group_id = (SELECT MIN(o.id) FROM media o WHERE o.hash = media.hash AND o.status = 'done')
        WHERE status = 'duplicate';
    CREATE INDEX media_group ON media(group_id, feed_order);
    CREATE TABLE media_apart (
        a INTEGER NOT NULL,
        b INTEGER NOT NULL,
        PRIMARY KEY (a, b)
    ) WITHOUT ROWID;
    ",
    // v6: text read from the picture. NULL = not read yet, empty = there is none.
    r"
    ALTER TABLE media ADD COLUMN text TEXT;
    ",
    // v7: only the folder was determined (basic AI features): tags are still to be found.
    r"
    ALTER TABLE media ADD COLUMN untagged INTEGER NOT NULL DEFAULT 0;
    ",
    // v8: when the scan of a feed that has not reached its end yet began.
    r"
    ALTER TABLE source_state ADD COLUMN scan_since TEXT;
    ",
    // v9: what the tagger sees in a picture, to find similar ones: a signed byte for each
    // number, empty when the file cannot be decoded.
    r"
    CREATE TABLE media_looks (
        media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
        look BLOB NOT NULL
    );
    ",
    // v10: CLIP's numbers follow the tagger's: every picture is described again.
    r"
    DELETE FROM media_looks;
    ",
    // v11: a file under a storage folder is kept as the folder and the path inside it.
    // The folder is in the settings, so the paths are split when the program starts.
    r"
    CREATE TABLE roots (
        id   INTEGER PRIMARY KEY,
        path TEXT NOT NULL UNIQUE
    );
    ALTER TABLE media ADD COLUMN root_id INTEGER REFERENCES roots(id);
    ",
    // v12: names are no longer looked for in post texts. The files that got tags from there,
    // or a character's score raised to 0.9, are analyzed again: the tags are in the files too.
    r"
    UPDATE media SET untagged = 1 WHERE status = 'done' AND id IN (
        SELECT mt.media_id FROM media_tags mt JOIN tags t ON t.id = mt.tag_id
        WHERE mt.source = 'text' OR (t.kind = 'character' AND ABS(mt.score - 0.9) < 0.000001));
    DELETE FROM media_tags WHERE source = 'text';
    ",
    // v13: SigLIP 2 instead of CLIP. CLIP's 512 numbers go, those of the tagger stay.
    r"
    UPDATE media_looks SET look = substr(look, 1, length(look) - 512) WHERE length(look) IN (1280, 1536);
    ",
    // v14: lines are read more precisely: every picture is read again, its present text
    // serves until then.
    r"
    ALTER TABLE media ADD COLUMN text_old INTEGER NOT NULL DEFAULT 0;
    UPDATE media SET text_old = 1 WHERE text IS NOT NULL;
    ",
    // v15: folders of the user (JSON list of the subfolders left out), and when a file of
    // theirs was changed, in milliseconds since 1970.
    r"
    CREATE TABLE local_folders (
        root_id    INTEGER PRIMARY KEY REFERENCES roots(id),
        skipped    TEXT NOT NULL DEFAULT '[]',
        checked_at TEXT
    );
    ALTER TABLE media ADD COLUMN modified INTEGER;
    CREATE INDEX media_root ON media(root_id);
    ",
];

/// The version of the database: how many steps of `SCHEMA` it went through.
fn version(conn: &Connection) -> Result<usize> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    Ok(usize::try_from(version)?)
}

/// Whether a newer version of the program has changed the database: this one does not
/// know its structure.
pub(super) fn is_newer(conn: &Connection) -> Result<bool> {
    Ok(version(conn)? > SCHEMA.len())
}

/// Brings a database of any earlier version up to date.
pub(super) fn migrate(conn: &Connection) -> Result<()> {
    for (i, sql) in SCHEMA.iter().enumerate().skip(version(conn)?) {
        conn.execute_batch(&format!("BEGIN; {sql} PRAGMA user_version = {}; COMMIT;", i + 1))?;
    }
    Ok(())
}

/// Copies the database to `dir` if `migrate` is about to change it: with the copy one can
/// go back to the earlier version of the program. Only the last copy is kept.
pub(super) fn back_up(conn: &Connection, dir: &Path) -> Result<()> {
    let version = version(conn)?;
    if version == 0 || version >= SCHEMA.len() {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    let copy = dir.join(format!("likes-v{version}.sqlite3"));
    let part = dir.join("likes.part");
    // left by a copy that was cut short
    std::fs::remove_file(&part).ok();
    conn.backup("main", &part, None::<fn(rusqlite::backup::Progress)>)?;
    std::fs::rename(&part, &copy)?;
    for old in std::fs::read_dir(dir)?.flatten().map(|e| e.path()) {
        let ours = old
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("likes-v") && n.ends_with(".sqlite3"));
        if ours && old != copy {
            std::fs::remove_file(old).ok();
        }
    }
    Ok(())
}

/// Puts the copy made of this version's database in its place. An older copy is no
/// replacement: everything added since then would be gone.
pub(super) fn go_back(path: &Path) -> Result<()> {
    let dir = path.parent().context("no folder")?.join("backup");
    let copy = dir.join(format!("likes-v{}.sqlite3", SCHEMA.len()));
    anyhow::ensure!(copy.is_file(), "no copy of the database");
    let part = dir.join("likes.part");
    std::fs::copy(&copy, &part)?;
    // the database and what is not written into it yet belong together
    for end in ["-wal", "-shm", ""] {
        let with = |file: &Path| {
            let mut name = file.as_os_str().to_owned();
            name.push(end);
            std::path::PathBuf::from(name)
        };
        let (from, to) = (with(path), with(&dir.join("failed.sqlite3")));
        std::fs::remove_file(&to).ok();
        if from.exists() {
            std::fs::rename(from, to)?;
        }
    }
    Ok(std::fs::rename(part, path)?)
}
