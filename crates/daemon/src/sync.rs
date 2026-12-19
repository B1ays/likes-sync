//! Sync pipeline: fetch feeds -> record posts -> download media -> classify -> store.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use futures::StreamExt;
use likes_classifier::PostText;
use likes_core::config::{Settings, sanitize_component};
use likes_core::db::PendingMedia;
use likes_core::model::*;
use likes_ipc::{Event, LogLevel};
use likes_providers::{Provider, ProviderError, oauth};

use crate::app::App;
use crate::library;

#[derive(Default)]
struct Counters {
    new_posts: u64,
    new_files: u64,
    errors: u64,
}

/// Runs a full sync. Errors of individual sources/files are logged and counted.
pub async fn run(app: &Arc<App>, trigger: &str, only: Option<Platform>) {
    let settings = app.settings();
    let run_id = app.db.lock().unwrap().start_run(trigger).ok();
    let mut c = Counters::default();
    app.log(LogLevel::Info, if trigger == "manual" { "Синхронизация запущена вручную".to_string() } else { "Синхронизация запущена по расписанию".to_string() });

    for platform in Platform::ALL {
        if only.is_some_and(|o| o != platform) {
            continue;
        }
        let sources: Vec<Source> =
            platform.sources().iter().copied().filter(|s| settings.sources.enabled(*s)).collect();
        if sources.is_empty() {
            continue;
        }
        let provider = match provider_for(app, &settings, platform).await {
            Ok(Some(p)) => p,
            Ok(None) => continue, // not connected
            Err(e) => {
                c.errors += 1;
                if is_auth_error(&e) {
                    app.set_account_error(platform, Some("Сессия истекла — войдите снова".into()));
                }
                app.log(LogLevel::Error, format!("{}: {e:#}", platform.title()));
                continue;
            }
        };
        let mut platform_ok = true;
        for source in sources {
            app.update_status(|s| {
                s.phase = SyncPhase::Fetching;
                s.current_source = Some(source);
                s.progress_done = 0;
                s.progress_total = 0;
            });
            match fetch_source(app, &settings, provider.as_ref(), source).await {
                Ok(n) => {
                    c.new_posts += n;
                    app.log(LogLevel::Info, format!("{} · {}: новых постов {n}", platform.title(), source.title()));
                }
                Err(e) => {
                    platform_ok = false;
                    c.errors += 1;
                    if is_auth_error(&e) {
                        app.set_account_error(platform, Some("Сессия истекла — войдите снова".into()));
                    }
                    app.log(LogLevel::Error, format!("{} {}: {e:#}", platform.title(), source.title()));
                }
            }
        }
        if platform_ok {
            app.set_account_error(platform, None);
        }
    }

    match download_pending(app, &settings).await {
        Ok((files, errs)) => {
            c.new_files += files;
            c.errors += errs;
        }
        Err(e) => {
            c.errors += 1;
            app.log(LogLevel::Error, format!("Загрузка файлов: {e:#}"));
        }
    }

    library::spawn(app, library::Pass::Missing);

    let now = chrono::Utc::now();
    if let Some(id) = run_id {
        let db = app.db.lock().unwrap();
        let _ = db.finish_run(id, c.new_posts, c.new_files, c.errors, None);
        if let Ok(runs) = db.recent_runs(1)
            && let Some(r) = runs.into_iter().next() {
                app.emit(Event::SyncFinished(r));
            }
    }
    app.update_status(|s| {
        s.phase = SyncPhase::Idle;
        s.current_source = None;
        s.progress_done = 0;
        s.progress_total = 0;
        s.last_sync = Some(now);
    });
    app.log(
        LogLevel::Info,
        format!("Синхронизация завершена: новых постов {}, файлов {}, ошибок {}", c.new_posts, c.new_files, c.errors),
    );
}

/// Builds a provider from the stored credential, refreshing OAuth tokens when needed.
async fn provider_for(app: &App, settings: &Settings, platform: Platform) -> Result<Option<Arc<dyn Provider>>> {
    let ps = settings.platform(platform);
    let Some(mut cred) = app.secrets.get(platform, ps.mode)? else { return Ok(None) };
    if ps.mode == AuthMode::OAuth && oauth::needs_refresh(&cred) {
        cred = oauth::refresh(platform, &ps.client_id, &cred).await.context("refresh OAuth token")?;
        app.secrets.set(platform, ps.mode, cred.clone())?;
    }
    Ok(Some(likes_providers::build(platform, ps.mode, cred)?))
}

/// Pages through a feed until it reaches already known posts. Returns the number of new posts.
async fn fetch_source(app: &App, settings: &Settings, provider: &dyn Provider, source: Source) -> Result<u64> {
    let initial = !app.db.lock().unwrap().initial_done(source)?;
    let limit = if initial && settings.initial_limit > 0 { settings.initial_limit as u64 } else { u64::MAX };
    let mut cursor = None;
    let mut new_posts = 0u64;
    let mut seen = 0u64;
    loop {
        let page = match provider.fetch_page(source, cursor.clone()).await {
            Err(ProviderError::RateLimited(wait)) if wait <= Duration::from_secs(900) => {
                app.log(LogLevel::Warn, format!("{} · {}: сервис попросил подождать, повтор через {} с", source.platform().title(), source.title(), wait.as_secs()));
                tokio::time::sleep(wait).await;
                continue;
            }
            other => other?,
        };
        let mut new_on_page = 0u64;
        {
            let mut db = app.db.lock().unwrap();
            for post in &page.posts {
                // 18+ media is stored too; download_pending skips or requeues it per setting.
                if db.upsert_post(post, source)? {
                    new_on_page += 1;
                }
            }
        }
        new_posts += new_on_page;
        seen += page.posts.len() as u64;
        app.update_status(|s| s.progress_done = seen);

        // Feeds are newest-first: a page without anything new means we caught up.
        let caught_up = !initial && !page.posts.is_empty() && new_on_page == 0;
        if caught_up || page.next.is_none() || page.posts.is_empty() || seen >= limit {
            break;
        }
        cursor = page.next;
    }
    app.db.lock().unwrap().set_source_synced(source)?;
    Ok(new_posts)
}

#[cfg(test)]
mod pacer_tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn pacer_spaces_out_starts() {
        let p = Arc::new(Pacer::new(Duration::from_millis(500)));
        let t0 = tokio::time::Instant::now();
        let starts: Vec<Duration> = futures::future::join_all((0..3).map(|_| {
            let p = p.clone();
            async move {
                p.wait().await;
                t0.elapsed()
            }
        }))
        .await;
        let mut ms: Vec<u128> = starts.iter().map(|d| d.as_millis()).collect();
        ms.sort();
        assert_eq!(ms, vec![0, 500, 1000]);
    }
}

/// Only a rejected session means the user has to sign in again; network,
/// rate-limit and parse errors are logged but leave the account status alone.
fn is_auth_error(e: &anyhow::Error) -> bool {
    e.chain().any(|c| matches!(c.downcast_ref::<ProviderError>(), Some(ProviderError::Auth(_))))
}

/// Downloads every pending media item. Returns (stored files, errors).
pub async fn download_pending(app: &Arc<App>, settings: &Settings) -> Result<(u64, u64)> {
    let pending = {
        let db = app.db.lock().unwrap();
        for p in Platform::ALL {
            db.set_nsfw_allowed(p, settings.platform(p).download_nsfw, settings.classifier.nsfw_from_image)?;
        }
        db.pending_media(100_000)?
    };
    if pending.is_empty() {
        return Ok((0, 0));
    }
    // the models are loaded only when there is something to analyze
    ensure_classifier_ready(app, settings).await;
    let total = pending.len() as u64;
    app.update_status(|s| {
        s.phase = SyncPhase::Downloading;
        s.current_source = None;
        s.progress_done = 0;
        s.progress_total = total;
    });
    let http = reqwest::Client::builder()
        .user_agent(likes_providers::BROWSER_UA)
        .timeout(Duration::from_secs(120))
        .build()?;
    let parallel = settings.max_parallel_downloads.max(1) as usize;
    let pacer = Arc::new(Pacer::new(Duration::from_millis(settings.download_delay_ms as u64)));

    let results: Vec<Result<bool>> = futures::stream::iter(pending)
        .map(|m| {
            let (app, http, settings, pacer) = (app.clone(), http.clone(), settings.clone(), pacer.clone());
            async move {
                let id = m.id;
                let r = process_media(&app, &http, &settings, &pacer, m).await;
                if let Err(e) = &r {
                    let _ = app.db.lock().unwrap().mark_attempt_failed(id, &format!("{e:#}"));
                    tracing::warn!("media {id}: {e:#}");
                }
                app.update_status(|s| s.progress_done += 1);
                r
            }
        })
        .buffer_unordered(parallel)
        .collect()
        .await;

    let files = results.iter().filter(|r| matches!(r, Ok(true))).count() as u64;
    let errors = results.iter().filter(|r| r.is_err()).count() as u64;
    Ok((files, errors))
}

/// Returns true when a new file was stored.
/// Spaces out the starts of downloads, shared by all parallel workers.
pub struct Pacer {
    gap: Duration,
    next: tokio::sync::Mutex<tokio::time::Instant>,
}

impl Pacer {
    pub fn new(gap: Duration) -> Self {
        Self { gap, next: tokio::sync::Mutex::new(tokio::time::Instant::now()) }
    }

    /// Waits for this download's turn.
    pub async fn wait(&self) {
        if self.gap.is_zero() {
            return;
        }
        let mut next = self.next.lock().await;
        tokio::time::sleep_until(*next).await;
        *next = tokio::time::Instant::now() + self.gap;
    }
}

async fn process_media(app: &Arc<App>, http: &reqwest::Client, settings: &Settings, pacer: &Pacer, m: PendingMedia) -> Result<bool> {
    if m.kind == MediaKind::Video || (m.kind == MediaKind::Gif && m.url.contains(".mp4")) {
        app.db.lock().unwrap().mark_skipped(m.id, "video is not supported yet")?;
        return Ok(false);
    }
    pacer.wait().await;
    let bytes = http.get(&m.url).send().await?.error_for_status()?.bytes().await?;
    let hash = blake3::hash(&bytes).to_hex().to_string();
    let existing = app.db.lock().unwrap().find_by_hash(&hash)?;
    if let Some(existing) = existing {
        app.db.lock().unwrap().mark_duplicate(m.id, &hash, &existing)?;
        return Ok(false);
    }
    let ext = sniff_ext(&bytes).context("not an image")?;

    // tags, characters, rating and folder; without a ready model the file goes to
    // "other" and is analyzed later (analyzed_at stays empty)
    let analysis = {
        app.update_status(|s| s.phase = SyncPhase::Classifying);
        app.touch_classifier();
        let clf = app.classifier.clone();
        let data = bytes.clone();
        let (title, community) = (m.title.clone(), m.community.clone());
        let r = tokio::task::spawn_blocking(move || {
            clf.lock().unwrap().as_mut().map(|c| c.analyze(&data, &PostText { title: &title, community: community.as_deref() }))
        })
        .await?;
        app.update_status(|s| s.phase = SyncPhase::Downloading);
        match r {
            Some(Ok(a)) => Some(a),
            Some(Err(e)) => {
                tracing::warn!("analyze media {}: {e:#}", m.id);
                None
            }
            None => None,
        }
    };
    if let Some(a) = &analysis
        && a.explicit()
        && settings.classifier.nsfw_from_image
        && !settings.platform(m.platform).download_nsfw
    {
        app.db.lock().unwrap().mark_skipped(m.id, likes_core::db::NSFW_IMAGE_SKIP)?;
        return Ok(false);
    }
    let folder = analysis.as_ref().map(|a| a.folder).unwrap_or(FolderKind::Other);
    let data: Vec<u8> = match &analysis {
        Some(a) if settings.classifier.write_tags => {
            let kw = likes_classifier::keywords(&a.tags, settings.classifier.tag_threshold);
            likes_core::xmp::embed(&bytes, &kw).unwrap_or_else(|| bytes.to_vec())
        }
        _ => bytes.to_vec(),
    };

    let name = format!(
        "{}_{}_{}_{}.{ext}",
        m.platform.as_str(),
        sanitize_component(&m.author),
        sanitize_component(&m.post_id),
        m.idx
    );
    let dir = library::folder_dir(settings, folder);
    tokio::fs::create_dir_all(&dir).await?;
    let path = unique_path(dir.join(name));
    let tmp = path.with_extension("part");
    tokio::fs::write(&tmp, &data).await?;
    tokio::fs::rename(&tmp, &path).await?;

    let path_str = path.to_string_lossy().to_string();
    let record = {
        let db = app.db.lock().unwrap();
        db.mark_done(m.id, &hash, &path_str, data.len() as u64, Some(folder.key()), None)?;
        if let Some(a) = &analysis {
            db.set_analysis(m.id, &a.tags, Some(&a.rating))?;
        }
        db.media_by_id(m.id)?
    };
    if let Some(r) = record {
        app.emit(Event::MediaSaved(r));
    }
    Ok(true)
}

pub fn sniff_ext(b: &[u8]) -> Option<&'static str> {
    match b {
        [0xFF, 0xD8, 0xFF, ..] => Some("jpg"),
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        [b'B', b'M', ..] => Some("bmp"),
        _ => None,
    }
}

pub fn unique_path(p: PathBuf) -> PathBuf {
    if !p.exists() {
        return p;
    }
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let ext = p.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    (1..).map(|i| p.with_file_name(format!("{stem} ({i}).{ext}"))).find(|c| !c.exists()).unwrap()
}

/// Serializes preparing and loading: the start-up check and the first sync both
/// get there, one downloads and the other waits.
static PREPARING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// At start: downloads the models if they are missing, without loading them.
pub async fn prepare_classifier(app: &Arc<App>) {
    let settings = app.settings();
    let _preparing = PREPARING.lock().await;
    if app.classifier.lock().unwrap().is_some() {
        return;
    }
    if prepare(app, &settings).await.is_some() {
        app.update_status(|s| {
            s.classifier_ready = true;
            s.classifier_message = None;
        });
    }
}

/// Unloads the models after `idle` without work; they load again when needed.
/// Loaded, they take 500 MB–1 GB, and between syncs nothing uses them.
pub async fn unload_idle_classifier(app: Arc<App>, idle: std::time::Duration) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        let busy = {
            let st = app.status.lock().unwrap();
            st.phase != SyncPhase::Idle || st.sorting_total > 0
        };
        if busy
            || app.resort_running.load(std::sync::atomic::Ordering::SeqCst)
            || app.classifier_used.lock().unwrap().elapsed() < idle
            || app.classifier.lock().unwrap().is_none()
        {
            continue;
        }
        let _preparing = PREPARING.lock().await;
        let clf = app.classifier.clone();
        // waits for an analysis in progress
        let dropped = tokio::task::spawn_blocking(move || clf.lock().unwrap().take().is_some()).await.unwrap_or(false);
        if dropped {
            tracing::info!("models unloaded after {} s without work", idle.as_secs());
        }
    }
}

/// Loads the models on first use (downloading them if needed).
pub async fn ensure_classifier_ready(app: &Arc<App>, settings: &Settings) {
    app.touch_classifier();
    let _preparing = PREPARING.lock().await;
    if app.classifier.lock().unwrap().is_some() {
        return;
    }
    let Some((paths, accel)) = prepare(app, settings).await else { return };
    app.update_status(|s| {
        if !s.classifier_ready {
            s.classifier_message = Some("Подготовка автосортировки…".into());
        }
    });
    let custom = settings.classifier.characters.clone();
    let loaded = tokio::task::spawn_blocking(move || likes_classifier::Analyzer::load(&paths, &custom, &accel)).await;
    // the journal says it once; later loads (after an idle unload) only go to the log file
    static ANNOUNCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    match loaded {
        Ok(Ok(c)) => {
            let device = match &c.gpu {
                Some(name) => name.clone(),
                None => "Процессор".to_string(),
            };
            if let Some(e) = &c.gpu_error {
                app.log(LogLevel::Warn, format!("Видеокарта недоступна, модели работают на процессоре: {e}"));
            }
            if ANNOUNCED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                tracing::info!("models loaded · {device}");
            } else {
                app.log(LogLevel::Info, format!("Автосортировка готова · {device}"));
            }
            *app.classifier.lock().unwrap() = Some(c);
            app.touch_classifier();
            app.update_status(|s| {
                s.classifier_ready = true;
                s.classifier_message = None;
                s.classifier_device = Some(device);
            });
        }
        Ok(Err(e)) => {
            app.update_status(|s| {
                s.classifier_ready = false;
                s.classifier_message = Some(format!("Модель не загрузилась: {e:#}"));
            });
            app.log(LogLevel::Error, format!("Модель не загрузилась: {e:#}"));
        }
        Err(e) => app.log(LogLevel::Error, format!("Classifier task: {e}")),
    }
}

/// Downloads what the models need; None when that failed (or the service restarts).
async fn prepare(app: &Arc<App>, settings: &Settings) -> Option<(likes_classifier::AssetPaths, likes_classifier::Accel)> {
    let dir = match likes_core::paths::models_dir() {
        Ok(d) => d,
        Err(e) => {
            app.log(LogLevel::Error, format!("{e:#}"));
            return None;
        }
    };
    let app2 = app.clone();
    let progress = move |msg: String| app2.update_status(|s| s.classifier_message = Some(msg));
    let paths = match likes_classifier::ensure_assets(&dir, &progress).await {
        Ok(p) => p,
        Err(e) => {
            app.update_status(|s| {
                s.classifier_ready = false;
                s.classifier_message = Some(format!("Не удалось скачать модели: {e:#}"));
            });
            app.log(LogLevel::Error, format!("Не удалось скачать модели: {e:#}"));
            return None;
        }
    };
    // DirectML exists on Windows only
    let accel = if settings.classifier.gpu && cfg!(windows) {
        match likes_classifier::ensure_gpu_runtime(&dir, &progress).await {
            Ok(rt) => {
                // the processor-only onnxruntime is already loaded: only a restart can swap it
                if likes_classifier::loaded_runtime().is_some_and(|p| p != rt.onnxruntime) {
                    app.log(LogLevel::Info, "Включаю ускорение на видеокарте: служба перезапускается");
                    (app.restart)();
                    return None;
                }
                likes_classifier::Accel::Gpu(rt)
            }
            Err(e) => {
                app.log(LogLevel::Error, format!("Не удалось скачать ускорение для видеокарты: {e:#}"));
                likes_classifier::Accel::Cpu
            }
        }
    } else {
        likes_classifier::Accel::Cpu
    };
    app.update_status(|s| {
        if s.classifier_ready {
            s.classifier_message = None;
        }
    });
    Some((paths, accel))
}

/// Drops the loaded models and loads them again with the current settings.
pub async fn reload_classifier(app: &Arc<App>) {
    let clf = app.classifier.clone();
    // waits for an analysis in progress
    let _ = tokio::task::spawn_blocking(move || clf.lock().unwrap().take()).await;
    app.update_status(|s| {
        s.classifier_ready = false;
        s.classifier_device = None;
    });
    let settings = app.settings();
    ensure_classifier_ready(app, &settings).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_formats() {
        assert_eq!(sniff_ext(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(sniff_ext(b"\x89PNG\r\n"), Some("png"));
        assert_eq!(sniff_ext(b"RIFF1234WEBPVP8 "), Some("webp"));
        assert_eq!(sniff_ext(b"<html>"), None);
    }
}
