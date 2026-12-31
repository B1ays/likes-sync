//! The user's own folders with real files in a temporary place: they are read and never
//! changed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use likes_core::model::*;
use likes_daemon::handler::IpcHandler;
use likes_daemon::{App, Mode, library};
use likes_ipc::{Handler, Request, Response};

/// Every file under a folder with its content and the time it was changed.
fn files(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let time = path.metadata().unwrap().modified().unwrap();
                out.insert(path.clone(), (std::fs::read(&path).unwrap(), time));
            }
        }
    }
    out
}

/// A picture of its own for each seed.
fn picture(path: &Path, seed: u32) {
    let img = image::RgbImage::from_fn(96, 96, |x, y| {
        let v =
            (x / 12 + 1).wrapping_mul(y / 12 + 3).wrapping_mul(seed.wrapping_mul(2_654_435_761));
        image::Rgb([(v >> 8) as u8, (v >> 16) as u8, (v >> 24) as u8])
    });
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    img.save(path).unwrap();
}

async fn until(what: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("in time: {what}"));
}

/// Waits for a sync that began after the last look at `runs`.
async fn synced(app: &Arc<App>, runs: &mut usize) {
    let finished = || {
        let all = app.db.lock().unwrap().recent_runs(200).unwrap();
        all.iter().filter(|r| r.finished_at.is_some()).count()
    };
    until("a sync", || finished() > *runs && app.idle()).await;
    *runs = finished();
}

/// One test: the directories come from the environment of the process.
#[tokio::test(flavor = "multi_thread")]
async fn own_files_are_only_read() {
    let dir = std::env::temp_dir().join(format!("likes-local-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(
        dir.join("config/settings.toml"),
        "language = \"en\"\nonboarding = false\nsync_interval_minutes = 0\n",
    )
    .unwrap();
    let own = dir.join("Pictures");
    // SAFETY: set before anything reads them, in the only test of this binary
    unsafe {
        std::env::set_var(likes_core::paths::ENV_CONFIG_DIR, dir.join("config"));
        std::env::set_var(likes_core::paths::ENV_DATA_DIR, dir.join("data"));
        // the program's folder is inside the user's one, as it often is
        std::env::set_var(likes_core::paths::ENV_STORAGE_DIR, own.join("Likes"));
        std::env::set_var(likes_core::secrets::ENV_KEY_FILE, dir.join("key"));
    }
    picture(&own.join("a.png"), 1);
    picture(&own.join("Trips/b.png"), 2);
    picture(&own.join("Trips/2024/c.png"), 3);
    picture(&own.join("Drafts/d.png"), 4);
    std::fs::write(own.join("Trips/broken.jpg"), "not a picture").unwrap();
    std::fs::write(own.join("notes.txt"), "text").unwrap();
    std::fs::create_dir_all(own.join("photo")).unwrap();
    let before = files(&own);

    let app = App::new(Mode::Desktop, Box::new(|| {}), Box::new(|| {})).unwrap();
    tokio::spawn(likes_daemon::scheduler(app.clone()));
    let ask = async |request| IpcHandler(app.clone()).handle(request).await;
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let folders = async || match ask(Request::LocalFolders).await {
        Response::LocalFolders(l) => l,
        other => panic!("{other:?}"),
    };
    let found = async || match ask(Request::Search { query: MediaQuery::default() }).await {
        Response::Search(r) => r.items,
        other => panic!("{other:?}"),
    };
    let names = async || {
        let name = |m: &MediaRecord| {
            Path::new(m.path.as_ref().unwrap()).file_name().unwrap().to_string_lossy().into_owned()
        };
        let mut all: Vec<String> = found().await.iter().map(name).collect();
        all.sort();
        all
    };
    let mut runs = 0;

    // folders that will not do
    std::fs::create_dir_all(own.join("Likes/Art")).unwrap();
    for bad in [dir.join("nowhere"), own.join("a.png"), own.join("Likes"), own.join("Likes/Art")] {
        let add = Request::AddLocalFolder { path: text(&bad), skipped: vec![] };
        assert!(matches!(ask(add).await, Response::Error { .. }), "{bad:?}");
    }
    std::fs::remove_dir_all(own.join("Likes")).unwrap();

    let Response::LocalPlan(plan) = ask(Request::PlanLocalFolder { path: text(&own) }).await else {
        panic!("no plan")
    };
    let parts: Vec<_> = plan.parts.iter().map(|p| (p.key.as_str(), p.files)).collect();
    assert_eq!(parts, [(OWN_FILES, 1), ("Drafts", 1), ("Trips", 3)]);
    assert!(folders().await.is_empty(), "a plan adds nothing");

    let add = Request::AddLocalFolder { path: text(&own), skipped: vec!["Drafts".into()] };
    assert!(matches!(ask(add.clone()).await, Response::Ok));
    synced(&app, &mut runs).await;
    assert_eq!(names().await, ["a.png", "b.png", "c.png"]);
    let list = folders().await;
    assert_eq!((list.len(), list[0].files, list[0].present), (1, 3, true));
    assert!(list[0].checked_at.is_some());
    let id = list[0].id;
    assert!(matches!(ask(add).await, Response::Error { .. }), "added already");
    let inside = Request::AddLocalFolder { path: text(&own.join("Trips")), skipped: vec![] };
    assert!(matches!(ask(inside).await, Response::Error { .. }), "a part of an added one");
    // the program may not take the folder for its files
    let home = |path: &Path| Request::SetFolder {
        platform: Some(Platform::X),
        path: Some(text(path)),
        move_files: true,
    };
    for bad in [&own, &dir] {
        assert!(matches!(ask(home(bad)).await, Response::Error { .. }), "{bad:?}");
    }
    let of = |name: &'static str, all: &[MediaRecord]| {
        let m = all.iter().find(|m| m.path.as_ref().unwrap().ends_with(name));
        m.unwrap_or_else(|| panic!("{name}")).clone()
    };
    let b = of("b.png", &found().await);
    assert_eq!((b.platform, b.author.as_str()), (Platform::LOCAL, "Pictures/Trips"));
    assert_eq!(b.permalink, None);

    // tags that would go into the file, and a kind that has a folder of its own
    let tag = NewTag {
        kind: TagKind::General,
        key: "rain".into(),
        name: "rain".into(),
        fandom: None,
        score: 0.9,
    };
    let all = found().await;
    {
        let db = app.db.lock().unwrap();
        for m in &all {
            db.set_analysis(m.id, std::slice::from_ref(&tag), Some("general")).unwrap();
            db.set_category(m.id, "art").unwrap();
        }
    }
    let mut settings = app.settings();
    settings.classifier.write_tags = true;
    settings.classifier.enabled = true;
    settings.classifier.folders.art = "Drawings".into();
    assert!(matches!(ask(Request::SetSettings { settings }).await, Response::Ok));
    library::spawn(&app, library::Pass::Place);
    ask(Request::MoveFiles { platform: None }).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    until("sorting", || app.idle()).await;
    assert_eq!(files(&own), before, "nothing was written, moved or deleted");
    let Response::Stats(stats) = ask(Request::Stats).await else { panic!("no stats") };
    assert!(stats.misplaced.is_empty() && stats.folders.is_empty());

    // another subfolder: its files come, those of a left out one go
    let skip = |skipped: &[&str]| Request::SetLocalSkipped {
        id,
        skipped: skipped.iter().map(|s| s.to_string()).collect(),
    };
    assert!(matches!(ask(skip(&["Trips/2024"])).await, Response::Ok));
    synced(&app, &mut runs).await;
    assert_eq!(names().await, ["a.png", "b.png", "d.png"]);
    assert!(matches!(ask(skip(&[])).await, Response::Ok));
    synced(&app, &mut runs).await;
    assert_eq!(names().await, ["a.png", "b.png", "c.png", "d.png"]);
    assert_eq!(files(&own), before);

    // moved by the user: the same card with its tags; deleted: gone; a new one: added;
    // the same picture twice: one card
    std::fs::rename(own.join("Trips/b.png"), own.join("Drafts/renamed.png")).unwrap();
    std::fs::remove_file(own.join("a.png")).unwrap();
    std::fs::copy(own.join("Drafts/d.png"), own.join("photo/twin.png")).unwrap();
    picture(&own.join("photo/new.png"), 5);
    let changed = files(&own);
    ask(Request::SyncPlatform { platform: Platform::LOCAL }).await;
    synced(&app, &mut runs).await;
    let all = found().await;
    let moved = of("renamed.png", &all);
    assert_eq!((moved.id, moved.tags.len()), (b.id, 1));
    assert_eq!(moved.author, "Pictures/Drafts");
    assert_eq!(all.len(), 4, "{:?}", names().await);
    let Response::Stats(stats) = ask(Request::Stats).await else { panic!("no stats") };
    assert_eq!(stats.total_files, 5);

    // another picture under the same name
    picture(&own.join("photo/new.png"), 6);
    let old = of("new.png", &all).id;
    ask(Request::SyncPlatform { platform: Platform::LOCAL }).await;
    synced(&app, &mut runs).await;
    assert_ne!(of("new.png", &found().await).id, old);
    let changed_too = files(&own);
    assert_eq!(changed_too.len(), changed.len());

    // the drive is gone, then only an empty place is left of it: the library keeps all
    let elsewhere = dir.join("Elsewhere");
    std::fs::rename(&own, &elsewhere).unwrap();
    for empty in [false, true] {
        if empty {
            std::fs::create_dir_all(&own).unwrap();
        }
        ask(Request::SyncPlatform { platform: Platform::LOCAL }).await;
        synced(&app, &mut runs).await;
        assert_eq!(found().await.len(), 4, "empty: {empty}");
    }
    let to = |path: &Path| Request::MoveLocalFolder { id, path: text(path) };
    assert!(matches!(ask(to(&dir.join("config"))).await, Response::Error { .. }));
    assert!(matches!(ask(to(&elsewhere)).await, Response::Ok));
    synced(&app, &mut runs).await;
    let all = found().await;
    assert_eq!((all.len(), of("renamed.png", &all).id), (4, b.id));
    assert_eq!(of("renamed.png", &all).author, "Elsewhere/Drafts");
    let now = files(&elsewhere);

    // taken out: the files stay
    let id = folders().await[0].id;
    assert!(matches!(ask(Request::RemoveLocalFolder { id }).await, Response::Ok));
    assert!(found().await.is_empty() && folders().await.is_empty());
    let Response::Stats(stats) = ask(Request::Stats).await else { panic!("no stats") };
    assert_eq!((stats.total_files, stats.total_bytes), (0, 0));
    assert_eq!(files(&elsewhere), now);

    // two folders added one right after the other: the second does not wait for another sync.
    // The first one, given under another name, has the program's folder with a file in it
    let art = own.join("Likes/Art/x.png");
    picture(&art, 7);
    picture(&own.join("y.png"), 8);
    {
        let mut db = app.db.lock().unwrap();
        let post = Post {
            platform: Platform::X,
            id: "x".into(),
            author: "a".into(),
            title: "t".into(),
            permalink: "https://example.com/x".into(),
            created_at: None,
            community: None,
            nsfw: false,
            media: vec![MediaRef {
                url: "https://example.com/x.png".into(),
                kind: MediaKind::Image,
            }],
        };
        db.upsert_post(&post, Source::X_LIKES, 0, false).unwrap();
        let media = db.pending_media(1).unwrap()[0].id;
        db.mark_done(media, "x", &text(&art), 1, Some("art"), None).unwrap();
    }
    #[cfg(windows)]
    let alias = PathBuf::from(text(&own).to_uppercase());
    #[cfg(unix)]
    let alias = {
        let link = dir.join("link");
        std::os::unix::fs::symlink(&own, &link).unwrap();
        link
    };
    for path in [&alias, &elsewhere] {
        let add = Request::AddLocalFolder { path: text(path), skipped: vec![] };
        assert!(matches!(ask(add).await, Response::Ok));
    }
    let checked = || {
        let all = app.db.lock().unwrap().local_folders().unwrap();
        all.len() == 2 && all.iter().all(|f| f.checked_at.is_some())
    };
    until("both folders", checked).await;
    let list = folders().await;
    assert_eq!(list[0].files, 1, "the program's own file is not added again");
    assert!(list[1].files > 1);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}
