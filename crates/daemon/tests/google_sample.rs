//! Bounded Google download: actual synthetic files, never a Google account.
use async_trait::async_trait;
use likes_core::model::*;
use likes_daemon::{App, Mode, sync};
use likes_providers::{Page, Provider, Result};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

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

#[tokio::test]
async fn bounded_sample_saves_real_files_and_leaves_rest_pending() {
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
    let fixture = Arc::new(Fixture::default());
    assert_eq!(
        sync::download_pending(&app, &settings, Some(fixture.clone()), true).await.unwrap(),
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
}
