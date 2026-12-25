//! Bounded Google download: actual synthetic files, never a Google account.
use async_trait::async_trait;
use likes_core::model::*;
use likes_daemon::{App, Mode, app::SyncCancel, sync};
use likes_providers::{Page, Provider, Result};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Default)]
struct Fixture(AtomicUsize);

#[async_trait]
impl Provider for Fixture {
    fn platform(&self) -> Platform {
        Platform::GooglePhotos
    }
    async fn whoami(&self) -> Result<String> {
        Ok("fixture".into())
    }
    async fn fetch_page(&self, _: Source, _: Option<String>) -> Result<Page> {
        unreachable!()
    }
    fn scanned_media(&self, key: &str) -> bool {
        key.starts_with("fixture")
    }
    async fn download_original(&self, key: &str) -> Result<Vec<u8>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let value = key.as_bytes().last().copied().unwrap();
        let mut bmp = vec![0u8; 70];
        bmp[..2].copy_from_slice(b"BM");
        bmp[2..6].copy_from_slice(&70u32.to_le_bytes());
        bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&2u32.to_le_bytes());
        bmp[22..26].copy_from_slice(&2u32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        bmp[34..38].copy_from_slice(&16u32.to_le_bytes());
        bmp[54..].fill(value);
        Ok(bmp)
    }
}

/// Hold the real writer mutex from the first transfer. A blocking database
/// call inside the download stream would prevent the ninth request from ever
/// starting before the watchdog releases the mutex.
struct ContendedWriter {
    app: Arc<App>,
    calls: Arc<AtomicUsize>,
    progressed: Arc<std::sync::atomic::AtomicBool>,
    fixture: Fixture,
}
#[async_trait]
impl Provider for ContendedWriter {
    fn platform(&self) -> Platform {
        Platform::GooglePhotos
    }
    async fn whoami(&self) -> Result<String> {
        Ok("fixture".into())
    }
    async fn fetch_page(&self, _: Source, _: Option<String>) -> Result<Page> {
        unreachable!()
    }
    fn scanned_media(&self, _: &str) -> bool {
        true
    }
    async fn download_original(&self, key: &str) -> Result<Vec<u8>> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let (tx, rx) = std::sync::mpsc::channel();
            let (app, calls, progressed) =
                (self.app.clone(), self.calls.clone(), self.progressed.clone());
            std::thread::spawn(move || {
                let _guard = app.db.lock().unwrap();
                tx.send(()).unwrap();
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while calls.load(Ordering::SeqCst) < 9 && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
                progressed.store(calls.load(Ordering::SeqCst) >= 9, Ordering::SeqCst);
            });
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        self.fixture.download_original(key).await
    }
}

#[derive(Default)]
struct ExpiredSession(AtomicUsize);
#[async_trait]
impl Provider for ExpiredSession {
    fn platform(&self) -> Platform {
        Platform::GooglePhotos
    }
    async fn whoami(&self) -> Result<String> {
        Err(likes_providers::ProviderError::Auth("fixture expired".into()))
    }
    async fn fetch_page(&self, _: Source, _: Option<String>) -> Result<Page> {
        unreachable!()
    }
    fn scanned_media(&self, key: &str) -> bool {
        key.starts_with("fixture")
    }
    async fn download_original(&self, _: &str) -> Result<Vec<u8>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(likes_providers::ProviderError::Auth("fixture expired".into()))
    }
}

#[derive(Default)]
struct BlockDownload {
    started: Notify,
    calls: AtomicUsize,
}
#[async_trait]
impl Provider for BlockDownload {
    fn platform(&self) -> Platform {
        Platform::GooglePhotos
    }
    async fn whoami(&self) -> Result<String> {
        Ok("fixture".into())
    }
    async fn fetch_page(&self, _: Source, _: Option<String>) -> Result<Page> {
        unreachable!()
    }
    fn scanned_media(&self, key: &str) -> bool {
        key.starts_with("fixture")
    }
    async fn download_original(&self, _: &str) -> Result<Vec<u8>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.started.notify_one();
        std::future::pending().await
    }
}
struct FeedFixture {
    prefix: &'static str,
    block_second: bool,
    started: Notify,
}
#[async_trait]
impl Provider for FeedFixture {
    fn platform(&self) -> Platform {
        Platform::Reddit
    }
    async fn whoami(&self) -> Result<String> {
        Ok("fixture".into())
    }
    async fn fetch_page(&self, _: Source, cursor: Option<String>) -> Result<Page> {
        let second = cursor.is_some();
        if second && self.block_second {
            self.started.notify_one();
            std::future::pending().await
        } else {
            let id = format!("{}-{}", self.prefix, second as u8);
            let post = Post {
                platform: Platform::Reddit,
                id,
                author: "fixture".into(),
                title: String::new(),
                permalink: "https://example.test/fixture".into(),
                created_at: None,
                community: None,
                nsfw: false,
                media: vec![],
            };
            Ok(Page { posts: vec![post], next: (!second).then_some("next".into()) })
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_sample_saves_real_files_and_can_cancel_resume() {
    let dir = std::env::temp_dir().join(format!("likes-google-sample-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(dir.join("config/settings.toml"), "language = \"en\"\nonboarding = false\ndownload_delay_ms = 0\n[classifier]\nai = \"none\"\n").unwrap();
    // SAFETY: this test is the only test in its binary; set overrides before App starts.
    unsafe {
        std::env::set_var(likes_core::paths::ENV_CONFIG_DIR, dir.join("config"));
        std::env::set_var(likes_core::paths::ENV_DATA_DIR, dir.join("data"));
        std::env::set_var(likes_core::paths::ENV_STORAGE_DIR, dir.join("pictures"));
        std::env::set_var(likes_core::secrets::ENV_KEY_FILE, dir.join("key"));
    }
    let app = App::new(Mode::Desktop, Box::new(|| {}), Box::new(|| {})).unwrap();
    let settings = app.settings();
    assert_eq!(settings.ai(), AiLevel::None);
    for i in 0..10 {
        let id = if i == 9 { "outside".to_string() } else { format!("fixture{i}") };
        let url = format!("https://photos.google.com/photo/{id}");
        let post = Post {
            platform: Platform::GooglePhotos,
            id,
            author: "fixture".into(),
            title: String::new(),
            permalink: url.clone(),
            created_at: None,
            community: None,
            nsfw: false,
            media: vec![MediaRef {
                url,
                kind: if i == 8 { MediaKind::Video } else { MediaKind::Image },
            }],
        };
        app.db.lock().unwrap().upsert_post(&post, Source::GooglePhotosLibrary, i, false).unwrap();
    }
    // A genuine auth rejection opens the circuit, preserves the queue and allows
    // a later successful connection to download the same items without consuming retries.
    let expired = Arc::new(ExpiredSession::default());
    assert_eq!(
        sync::download_pending(
            &app,
            &settings,
            Some(expired.clone()),
            true,
            &SyncCancel::default()
        )
        .await
        .unwrap(),
        (0, 1)
    );
    assert_eq!(expired.0.load(Ordering::SeqCst), 1);
    assert_eq!(app.db.lock().unwrap().pending_media(100).unwrap().len(), 10);
    assert!(app.account_errors.lock().unwrap().contains_key(&Platform::GooglePhotos));
    let fixture = Arc::new(Fixture::default());
    assert_eq!(
        sync::download_pending(
            &app,
            &settings,
            Some(fixture.clone()),
            true,
            &likes_daemon::app::SyncCancel::default()
        )
        .await
        .unwrap(),
        (5, 0)
    );
    assert_eq!(fixture.0.load(Ordering::SeqCst), 5);
    let status = app.status.lock().unwrap();
    assert_eq!(
        (
            status.progress_total,
            status.progress_attempted,
            status.progress_saved,
            status.progress_failed,
            status.progress_skipped
        ),
        (5, 5, 5, 0, 0)
    );
    drop(status);
    let db = app.db.lock().unwrap();
    let records = db.recent_media(100).unwrap();
    assert_eq!(records.len(), 5);
    for record in records {
        let path = std::path::PathBuf::from(record.path.unwrap());
        assert!(path.starts_with(&dir));
        assert_eq!(std::fs::read(path).unwrap().len(), 70);
    }
    assert_eq!(db.pending_media(100).unwrap().len(), 5);
    drop(db);

    // Cancel a request blocked on a network response. No retry spent, no partial file,
    // other rows remain exactly as before; then resume the same queue successfully.
    let blocked = Arc::new(BlockDownload::default());
    let cancel = SyncCancel::default();
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(
            sync::download_pending(&app, &settings, Some(blocked.clone()), true, &cancel),
            async {
                blocked.started.notified().await;
                cancel.cancel();
            }
        )
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap(), (0, 0));
    assert_eq!(blocked.calls.load(Ordering::SeqCst), 1);
    assert_eq!(app.db.lock().unwrap().pending_media(100).unwrap().len(), 5);
    assert_eq!(app.status().progress_failed, 0);
    assert_eq!(app.status().progress_deferred, 3);
    assert!(
        std::fs::read_dir(&settings.storage_root).unwrap().all(|e| e
            .unwrap()
            .path()
            .extension()
            .is_none_or(|x| x != "part"))
    );
    assert_eq!(
        sync::download_pending(
            &app,
            &settings,
            Some(fixture.clone()),
            true,
            &SyncCancel::default()
        )
        .await
        .unwrap(),
        (3, 0)
    );
    assert_eq!(app.db.lock().unwrap().recent_media(100).unwrap().len(), 8);
    assert_eq!(app.db.lock().unwrap().pending_media(100).unwrap().len(), 2);

    // Initial feed must stay incomplete after cancellation. Reopen the database and
    // resume; then repeat for an incremental scan whose first page is already known.
    let source = Source::RedditSaved;
    for (prefix, already_synced) in [("initial", false), ("incremental", true)] {
        let feed = FeedFixture { prefix, block_second: true, started: Notify::new() };
        let cancel = SyncCancel::default();
        let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(
                sync::fetch_source(&app, &settings, &feed, source, false, &cancel),
                async {
                    feed.started.notified().await;
                    cancel.cancel();
                }
            )
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap(), 1);
        assert_eq!(app.db.lock().unwrap().initial_done(source).unwrap(), already_synced);
        assert!(
            !app.db
                .lock()
                .unwrap()
                .has_post_source(Platform::Reddit, &format!("{prefix}-1"), source)
                .unwrap()
        );
        // New App reads the same fixture DB, proving the resume marker was persisted.
        let resumed = App::new(Mode::Desktop, Box::new(|| {}), Box::new(|| {})).unwrap();
        let feed = FeedFixture { prefix, block_second: false, started: Notify::new() };
        assert_eq!(
            sync::fetch_source(&resumed, &settings, &feed, source, false, &SyncCancel::default())
                .await
                .unwrap(),
            1
        );
        assert!(app.db.lock().unwrap().initial_done(source).unwrap());
        assert!(
            app.db
                .lock()
                .unwrap()
                .has_post_source(Platform::Reddit, &format!("{prefix}-1"), source)
                .unwrap()
        );
    }

    // Exercise the real scheduler lifecycle without any credentials. Hold its fixture DB
    // briefly to force cancellation after activation (before any source or download).
    let guard = app.db.lock().unwrap();
    assert!(app.request_sync());
    let mut events = app.events.subscribe();
    let scheduler = tokio::spawn(likes_daemon::scheduler(app.clone()));
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut statuses = 0;
        while statuses < 2 {
            if matches!(events.recv().await.unwrap(), likes_core::protocol::Event::Status(_)) {
                statuses += 1;
            }
        }
    })
    .await
    .unwrap();
    assert!(app.cancel_sync());
    assert!(app.status().sync_cancelling);
    assert!(!app.request_sync());
    drop(guard);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let likes_core::protocol::Event::Status(s) = events.recv().await.unwrap()
                && s.phase == SyncPhase::Idle
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    let run = app.db.lock().unwrap().recent_runs(1).unwrap().remove(0);
    assert_eq!(run.message.as_deref(), Some("cancelled"));
    assert!(app.status().sync_cancelled);
    assert!(app.db.lock().unwrap().last_finished_run().unwrap().is_none());
    assert!(app.status().next_sync.is_none());
    assert!(app.request_sync());
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let likes_core::protocol::Event::Status(s) = events.recv().await.unwrap()
                && s.phase == SyncPhase::Idle
                && !s.sync_cancelled
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(app.db.lock().unwrap().last_finished_run().unwrap().is_some());
    assert!(app.db.lock().unwrap().recent_runs(1).unwrap()[0].message.is_none());
    scheduler.abort();
    let _ = scheduler.await;

    // Run a larger local fixture with a locked writer. The network driver must
    // continue polling and refill the eight transfer permits before the DB
    // unlocks, then commit every file normally.
    for ch in 'A'..='J' {
        let id = format!("fixture{ch}");
        let url = format!("https://example.test/{id}");
        let post = Post {
            platform: Platform::GooglePhotos,
            id,
            author: "fixture".into(),
            title: String::new(),
            permalink: url.clone(),
            created_at: None,
            community: None,
            nsfw: false,
            media: vec![MediaRef { url, kind: MediaKind::Image }],
        };
        app.db.lock().unwrap().upsert_post(&post, Source::GooglePhotosLibrary, 0, false).unwrap();
    }
    let mut settings = settings.clone();
    settings.max_parallel_downloads = 16;
    let provider = Arc::new(ContendedWriter {
        app: app.clone(),
        calls: Arc::new(AtomicUsize::new(0)),
        progressed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        fixture: Fixture::default(),
    });
    let outcome = sync::download_pending(
        &app,
        &settings,
        Some(provider.clone()),
        false,
        &SyncCancel::default(),
    )
    .await
    .unwrap();
    assert!(provider.progressed.load(Ordering::SeqCst), "writer stalled the download stream");
    assert_eq!(outcome.1, 0);
    assert_eq!(app.db.lock().unwrap().pending_media(100).unwrap().len(), 0);
}
