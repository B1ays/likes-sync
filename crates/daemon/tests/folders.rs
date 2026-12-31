//! A folder of its own for a service, with real files in a temporary place.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use likes_core::model::*;
use likes_daemon::handler::IpcHandler;
use likes_daemon::{App, Mode};
use likes_ipc::{Handler, Request, Response};

fn post(platform: Platform, id: &str) -> Post {
    Post {
        platform,
        id: id.into(),
        author: "a".into(),
        title: "t".into(),
        permalink: format!("https://example.com/{id}"),
        created_at: None,
        community: None,
        nsfw: false,
        media: vec![MediaRef {
            url: format!("https://example.com/{id}.png"),
            kind: MediaKind::Image,
        }],
    }
}

/// Every file under a folder, with `/` in the paths.
fn files(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                let inside = path.strip_prefix(root).unwrap().to_str().unwrap();
                out.push(inside.replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

async fn moved(app: &Arc<App>) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while app.status().moving.is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("in time");
}

/// One test: the directories come from the environment of the process.
#[tokio::test]
async fn a_service_gets_a_folder_and_gives_it_back() {
    let dir = std::env::temp_dir().join(format!("likes-folders-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(dir.join("config/settings.toml"), "language = \"en\"").unwrap();
    // SAFETY: set before anything reads them, in the only test of this binary
    unsafe {
        std::env::set_var(likes_core::paths::ENV_CONFIG_DIR, dir.join("config"));
        std::env::set_var(likes_core::paths::ENV_DATA_DIR, dir.join("data"));
        std::env::set_var(likes_core::paths::ENV_STORAGE_DIR, dir.join("all"));
        std::env::set_var(likes_core::secrets::ENV_KEY_FILE, dir.join("key"));
    }
    let all = dir.join("all");
    let art = all.join("Арт");
    std::fs::create_dir_all(&art).unwrap();
    let app = App::new(Mode::Desktop, Box::new(|| {}), Box::new(|| {})).unwrap();
    let ask = async |request| IpcHandler(app.clone()).handle(request).await;
    let stats = async || match ask(Request::Stats).await {
        Response::Stats(s) => s,
        other => panic!("{other:?}"),
    };
    let (x, own, twin) = {
        let mut db = app.db.lock().unwrap();
        db.upsert_post(&post(Platform::X, "x"), Source::X_LIKES, 3, false).unwrap();
        db.upsert_post(&post(Platform::PIXIV, "own"), Source::PIXIV_BOOKMARKS, 2, false).unwrap();
        db.upsert_post(&post(Platform::PIXIV, "twin"), Source::PIXIV_BOOKMARKS, 1, false).unwrap();
        let ids: Vec<i64> = db.pending_media(10).unwrap().iter().map(|m| m.id).collect();
        for (id, hash, name) in [(ids[0], "hx", "x.png"), (ids[1], "hp", "own.png")] {
            let path = art.join(name);
            std::fs::write(&path, name).unwrap();
            let (path, size) = (path.to_string_lossy(), name.len() as u64);
            db.mark_done(id, hash, &path, size, Some("art"), None).unwrap();
        }
        // Pixiv has the picture of X, too
        db.mark_duplicate(ids[2], "hx", ids[0]).unwrap();
        (ids[0], ids[1], ids[2])
    };
    let pixiv = Some(Platform::PIXIV);
    let text = |p: &PathBuf| Some(p.to_string_lossy().into_owned());
    let set = |path, move_files| Request::SetFolder { platform: pixiv, path, move_files };

    // folders that will not do; nothing changes
    std::fs::write(dir.join("file"), "").unwrap();
    for bad in [dir.join("nowhere"), dir.join("file"), PathBuf::from("inside"), art.clone()] {
        assert!(matches!(ask(set(text(&bad), true)).await, Response::Error { .. }), "{bad:?}");
    }
    assert_eq!(app.settings().platform(Platform::PIXIV).folder, None);

    let new = dir.join("pixiv");
    std::fs::create_dir_all(&new).unwrap();
    let plan = Request::PlanFolder { platform: pixiv, path: text(&new) };
    let Response::FolderPlan(plan) = ask(plan).await else { panic!("no plan") };
    assert_eq!((plan.files, plan.bytes, plan.copies), (2, 12, 1));
    assert!(plan.free.is_some_and(|free| free > 0));
    assert_eq!(files(&new), [""; 0], "a plan leaves nothing behind");

    // chosen without moving: the files stay, and the program knows of them
    assert!(matches!(ask(set(text(&new), false)).await, Response::Ok));
    assert_eq!(files(&all), ["Арт/own.png", "Арт/x.png"]);
    assert_eq!(stats().await.misplaced.len(), 2);
    assert!(matches!(ask(Request::MoveFiles { platform: pixiv }).await, Response::Ok));
    moved(&app).await;
    assert_eq!(files(&all), ["Арт/x.png"]);
    assert_eq!(files(&new), ["Арт/own.png", "Арт/pixiv_a_twin_0.png"]);
    assert_eq!(std::fs::read(new.join("Арт/pixiv_a_twin_0.png")).unwrap(), b"x.png");
    let now = stats().await;
    assert!(now.misplaced.is_empty());
    assert_eq!((now.total_files, now.folders.len()), (3, 2));
    let path = |id| app.db.lock().unwrap().media_by_id(id).unwrap().unwrap().path.unwrap();
    assert!(Path::new(&path(own)).starts_with(&new) && Path::new(&path(x)).starts_with(&all));
    // no one else can have it
    let taken =
        Request::SetFolder { platform: Some(Platform::X), path: text(&new), move_files: true };
    assert!(matches!(ask(taken).await, Response::Error { .. }));

    // sorting again leaves each file in the folder of its service
    let mut settings = app.settings();
    settings.classifier.folders.art = "Drawings".into();
    assert!(matches!(ask(Request::SetSettings { settings }).await, Response::Ok));
    tokio::time::timeout(Duration::from_secs(20), async {
        while files(&all) != ["Drawings/x.png"] || files(&new).len() != 2 || !app.idle() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("sorted in time");
    assert_eq!(files(&new), ["Drawings/own.png", "Drawings/pixiv_a_twin_0.png"]);

    // the drive is gone: nothing is lost or made anew
    let unplugged = dir.join("unplugged");
    std::fs::rename(&new, &unplugged).unwrap();
    ask(set(None, true)).await;
    moved(&app).await;
    assert_eq!(files(&all), ["Drawings/x.png"]);
    assert_eq!(files(&unplugged).len(), 2);
    assert!(!new.exists());
    std::fs::rename(&unplugged, &new).unwrap();

    // back to the folder of all: the picture X has too is there once
    ask(Request::MoveFiles { platform: None }).await;
    moved(&app).await;
    assert_eq!(files(&all), ["Drawings/own.png", "Drawings/x.png"]);
    assert_eq!(files(&new), [""; 0]);
    assert_eq!(path(twin), path(x));
    assert_eq!(stats().await.total_files, 2);

    // the folder of all changes, one file was deleted by hand
    std::fs::remove_file(all.join("Drawings/own.png")).unwrap();
    let next = dir.join("next");
    std::fs::create_dir_all(&next).unwrap();
    let request = Request::SetFolder { platform: None, path: text(&next), move_files: true };
    assert!(matches!(ask(request).await, Response::Ok));
    moved(&app).await;
    assert_eq!(files(&next), ["Drawings/x.png"]);
    assert_eq!(files(&all), [""; 0]);
    assert!(stats().await.misplaced.is_empty(), "nothing is left to ask about");

    // each service has the picture in its folder, and one of the two was deleted by hand:
    // the other is the last and is not removed
    ask(set(text(&new), true)).await;
    moved(&app).await;
    assert_eq!(files(&new), ["Drawings/pixiv_a_twin_0.png"]);
    std::fs::remove_file(next.join("Drawings/x.png")).unwrap();
    ask(set(None, true)).await;
    moved(&app).await;
    assert_eq!(files(&next), ["Drawings/pixiv_a_twin_0.png"]);
    assert_eq!(files(&new), [""; 0]);
    assert_eq!(path(x), path(twin));

    // moving stops half way when the new place holds a folder of the user; nothing changes
    let around = dir.join("around");
    std::fs::create_dir_all(around.join("Mine")).unwrap();
    std::fs::create_dir_all(around.join("Drawings")).unwrap();
    std::fs::copy(path(x), around.join("Drawings/pixiv_a_twin_0.png")).unwrap();
    let mine = around.join("Mine").to_string_lossy().into_owned();
    let add = Request::AddLocalFolder { path: mine, skipped: vec![] };
    assert!(matches!(ask(add).await, Response::Ok));
    let before = path(x);
    let to = around.to_string_lossy().into_owned();
    let request = Request::MoveFolder { old: next.to_string_lossy().into_owned(), new: to };
    assert!(matches!(ask(request).await, Response::Error { .. }));
    assert_eq!(path(x), before);
    assert_eq!(app.settings().storage_root, next);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}
