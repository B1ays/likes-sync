//! Sync pipeline: fetch feeds -> record posts -> download media -> classify -> store.

use likes_core::t;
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
use likes_providers::{FileRequest, Provider, ProviderError, oauth};

use crate::app::{App, SyncCancel};
use crate::library;

#[derive(Default)]
struct Counters {
    new_posts: u64,
    new_files: u64,
    errors: u64,
}

/// Runs a full sync. Errors of individual sources/files are logged and counted.
pub async fn run(
    app: &Arc<App>,
    trigger: &str,
    only: Option<Platform>,
    sample: bool,
    cancel: &SyncCancel,
) {
    let settings = app.settings();
    let run_id = app.db.lock().unwrap().start_run(trigger).ok();
    let mut c = Counters::default();
    app.update_status(|s| reset_download_progress(s, 0));
    app.log(
        LogLevel::Info,
        if sample {
            t!(log.google_sample_start).to_string()
        } else if trigger == "manual" {
            t!(log.sync_manual).to_string()
        } else {
            t!(log.sync_scheduled).to_string()
        },
    );

    let google_auth_errors = sync_pass(app, &settings, only, sample, false, cancel, &mut c).await;
    // Retry at most once inside the same cancellable run, not by enqueueing a new
    // sync. The bounded five-file diagnostic never silently expands into another pass.
    if reconnect_allowed(
        &app.settings(),
        google_auth_errors,
        sample,
        cancel.cancelled(),
        google_cooldown(app).is_some(),
    ) {
        app.update_status(|s| {
            s.phase = SyncPhase::Fetching;
            s.current_source = Some(Source::GooglePhotosLibrary);
            reset_download_progress(s, 0);
        });
        if crate::accounts::reconnect_google(app, cancel).await && !cancel.cancelled() {
            let mut retry = Counters::default();
            // Re-scan with the new session: the provider's media URLs are session-local.
            let still_auth = sync_pass(
                app,
                &app.settings(),
                Some(Platform::GooglePhotos),
                false,
                true,
                cancel,
                &mut retry,
            )
            .await;
            c.new_posts += retry.new_posts;
            c.new_files += retry.new_files;
            if still_auth == 0 && retry.errors == 0 && !cancel.cancelled() {
                c.errors = c.errors.saturating_sub(google_auth_errors);
            }
            c.errors += retry.errors;
        }
    }

    app.finish_sync(|cancelled| {
        let now = chrono::Utc::now();
        if let Some(id) = run_id {
            let db = app.db.lock().unwrap();
            let _ = db.finish_run(
                id,
                c.new_posts,
                c.new_files,
                c.errors,
                cancelled.then_some("cancelled"),
            );
            if let Ok(runs) = db.recent_runs(1)
                && let Some(r) = runs.into_iter().next()
            {
                app.emit(Event::SyncFinished(r));
            }
        }
        app.update_status(|s| {
            s.phase = SyncPhase::Idle;
            s.current_source = None;
            s.progress_done = 0;
            s.progress_total = 0;
            s.sync_cancelling = false;
            s.sync_cancelled = cancelled;
            if !cancelled {
                s.last_sync = Some(now);
            }
        });
        app.log(
            LogLevel::sync_outcome(cancelled, c.new_files, c.errors),
            likes_core::protocol::sync_summary(
                trigger,
                cancelled,
                c.new_posts,
                c.new_files,
                c.errors,
            ),
        );
        if !sample && !cancelled {
            library::spawn(app, library::Pass::Missing);
            crate::reading::spawn(app);
        }
    });
}

fn reconnect_allowed(
    settings: &Settings,
    auth_errors: u64,
    sample: bool,
    cancelled: bool,
    rate_limited: bool,
) -> bool {
    settings.google_photos_auto_reconnect
        && settings.sources.enabled(Source::GooglePhotosLibrary)
        && auth_errors > 0
        && !sample
        && !cancelled
        && !rate_limited
}

#[cfg(test)]
#[test]
fn reconnect_only_on_real_rejection_during_enabled_full_sync() {
    let mut settings = Settings::default();
    assert!(reconnect_allowed(&settings, 1, false, false, false));
    assert!(!reconnect_allowed(&settings, 0, false, false, false));
    assert!(!reconnect_allowed(&settings, 1, true, false, false));
    assert!(!reconnect_allowed(&settings, 1, false, true, false));
    assert!(!reconnect_allowed(&settings, 1, false, false, true));
    settings.google_photos_auto_reconnect = false;
    assert!(!reconnect_allowed(&settings, 1, false, false, false));
    settings.google_photos_auto_reconnect = true;
    settings.sources.set(Source::GooglePhotosLibrary, false);
    assert!(!reconnect_allowed(&settings, 1, false, false, false));
}

/// One pass over the requested sources plus their pending media. Returns the
/// number of Google authentication failures (not rate limits or transient errors).
async fn sync_pass(
    app: &Arc<App>,
    settings: &Settings,
    only: Option<Platform>,
    sample: bool,
    retry_google_only: bool,
    cancel: &SyncCancel,
    c: &mut Counters,
) -> u64 {
    let mut google_photos = None;
    let mut google_auth_errors = 0u64;
    for platform in Platform::ALL {
        if cancel.cancelled() {
            break;
        }
        if only.is_some_and(|o| o != platform) {
            continue;
        }
        if platform == Platform::GooglePhotos
            && let Some(wait) = google_cooldown(app)
        {
            app.log(LogLevel::Warn, t!(log.google_cooldown, secs = wait.as_secs().max(1)));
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
                    if platform == Platform::GooglePhotos {
                        google_auth_errors += 1;
                    }
                    app.set_account_error(platform, Some(t!(error.session_expired).into()));
                }
                app.log(LogLevel::Error, format!("{}: {e:#}", platform.title()));
                continue;
            }
        };
        let mut platform_ok = true;
        for source in sources {
            if cancel.cancelled() {
                platform_ok = false;
                break;
            }
            app.update_status(|s| {
                s.phase = SyncPhase::Fetching;
                s.current_source = Some(source);
                s.progress_done = 0;
                s.progress_total = 0;
            });
            match fetch_source(app, &settings, provider.as_ref(), source, sample, cancel).await {
                Ok(n) => {
                    c.new_posts += n;
                    if cancel.cancelled() {
                        platform_ok = false;
                        break;
                    }
                    app.log(
                        LogLevel::Info,
                        if platform == Platform::GooglePhotos {
                            t!(log.google_feed_new, n = n)
                        } else {
                            t!(
                                log.feed_new,
                                platform = platform.title(),
                                feed = source.title(),
                                n = n
                            )
                        },
                    );
                }
                Err(e) => {
                    platform_ok = false;
                    c.errors += 1;
                    if platform == Platform::GooglePhotos {
                        set_google_cooldown(app, &e);
                    }
                    if is_auth_error(&e) {
                        if platform == Platform::GooglePhotos {
                            google_auth_errors += 1;
                        }
                        app.set_account_error(platform, Some(t!(error.session_expired).into()));
                    }
                    app.log(
                        LogLevel::Error,
                        format!("{} {}: {e:#}", platform.title(), source.title()),
                    );
                }
            }
        }
        if platform_ok {
            app.set_account_error(platform, None);
            if platform == Platform::GooglePhotos {
                google_photos = Some(provider);
            }
        }
    }

    if !cancel.cancelled() {
        match download_pending_inner(
            app,
            settings,
            google_photos,
            sample,
            retry_google_only,
            cancel,
        )
        .await
        {
            Ok((files, errs, auth)) => {
                google_auth_errors += auth;
                c.new_files += files;
                c.errors += errs;
            }
            Err(e) => {
                c.errors += 1;
                app.log(LogLevel::Error, t!(log.downloads_failed, e = format_args!("{e:#}")));
            }
        }
    }
    google_auth_errors
}

/// Builds a provider from the stored credential, refreshing OAuth tokens when needed.
async fn provider_for(
    app: &App,
    settings: &Settings,
    platform: Platform,
) -> Result<Option<Arc<dyn Provider>>> {
    let ps = settings.platform(platform);
    let Some(mut cred) = app.secrets.get(platform, ps.mode)? else { return Ok(None) };
    if ps.mode == AuthMode::OAuth && oauth::needs_refresh(&cred) {
        // A refresh token works once (Tumblr): concurrent syncs must not both spend it.
        static REFRESHING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _refreshing = REFRESHING.lock().await;
        let Some(current) = app.secrets.get(platform, ps.mode)? else { return Ok(None) };
        cred = current;
        if oauth::needs_refresh(&cred) {
            cred = oauth::refresh(platform, &ps.client_id, &cred)
                .await
                .context("refresh OAuth token")?;
            app.secrets.set(platform, ps.mode, cred.clone())?;
        }
    }
    Ok(Some(likes_providers::build(platform, ps.mode, cred)?))
}

/// Pages through a feed until it reaches already known posts. Returns the number of new posts.
pub async fn fetch_source(
    app: &App,
    settings: &Settings,
    provider: &dyn Provider,
    source: Source,
    sample: bool,
    cancel: &SyncCancel,
) -> Result<u64> {
    let (initial, interrupted) = {
        let db = app.db.lock().unwrap();
        (!db.initial_done(source)?, !sample && db.begin_source_scan(source)?)
    };
    // Google Photos is an archive, not a likes feed: scan the whole timeline,
    // including media newly uploaded with an old capture date.
    let full_library = source == Source::GooglePhotosLibrary;
    let limit = if !full_library && initial && settings.initial_limit > 0 {
        settings.initial_limit as u64
    } else {
        u64::MAX
    };
    let started = chrono::Utc::now().timestamp_micros();
    let mut cursor = None;
    let mut used_cursors = std::collections::HashSet::new();
    let mut new_posts = 0u64;
    let mut seen = 0u64;
    loop {
        let response = tokio::select! { biased; _ = cancel.wait() => return Ok(new_posts), result = provider.fetch_page(source, cursor.clone()) => result };
        let page = match response {
            Err(ProviderError::RateLimited(wait))
                if !full_library && wait <= Duration::from_secs(900) =>
            {
                app.log(
                    LogLevel::Warn,
                    t!(
                        log.rate_limited,
                        platform = source.platform().title(),
                        feed = source.title(),
                        secs = wait.as_secs()
                    ),
                );
                tokio::select! { biased; _ = cancel.wait() => return Ok(new_posts), _ = tokio::time::sleep(wait) => {} }
                continue;
            }
            other => other?,
        };
        let mut new_on_page = 0u64;
        {
            let mut db = app.db.lock().unwrap();
            if full_library {
                new_on_page = db.upsert_google_page(
                    &page.posts,
                    started - seen as i64,
                    initial && !sample,
                    || cancel.cancelled(),
                )?;
            } else {
                for (post, i) in page.posts.iter().zip(seen as i64..) {
                    if cancel.cancelled() {
                        return Ok(new_posts + new_on_page);
                    }
                    // 18+ media is stored too; download_pending skips or requeues it per setting.
                    if db.upsert_post(post, source, started - i, initial && !sample)? {
                        new_on_page += 1;
                    }
                }
            }
            if cancel.cancelled() {
                return Ok(new_posts + new_on_page);
            }
        }
        new_posts += new_on_page;
        seen += page.posts.len() as u64;
        app.update_status(|s| s.progress_done = seen);

        // Feeds are newest-first: a page without anything new means we caught up.
        let caught_up =
            !full_library && !initial && !interrupted && !page.posts.is_empty() && new_on_page == 0;
        if (full_library && sample)
            || caught_up
            || page.next.is_none()
            || page.posts.is_empty()
            || seen >= limit
        {
            break;
        }
        if full_library && !used_cursors.insert(page.next.clone().unwrap_or_default()) {
            anyhow::bail!("Google Photos repeated a pagination cursor");
        }
        cursor = page.next;
    }
    if !sample && !cancel.cancelled() {
        app.db.lock().unwrap().set_source_synced(source)?;
    }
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

const GOOGLE_FAIL_LIMIT: u32 = 5;
const GOOGLE_SAMPLE_LIMIT: usize = 5;

fn rate_limit(e: &anyhow::Error) -> Option<Duration> {
    e.chain().find_map(|cause| match cause.downcast_ref::<ProviderError>() {
        Some(ProviderError::RateLimited(wait)) => Some(*wait),
        _ => None,
    })
}

fn set_google_cooldown(app: &App, e: &anyhow::Error) {
    if let Some(wait) = rate_limit(e) {
        let mut deadline = app.google_retry_at.lock().unwrap();
        let next = tokio::time::Instant::now() + wait;
        *deadline = Some(deadline.map_or(next, |old| old.max(next)));
    }
}

fn google_cooldown(app: &App) -> Option<Duration> {
    app.google_retry_at
        .lock()
        .unwrap()
        .and_then(|at| at.checked_duration_since(tokio::time::Instant::now()))
        .max(likes_providers::google_photos::request_cooldown())
}

#[derive(Default)]
struct GoogleGate {
    consecutive_failures: u32,
    succeeded: bool,
    blocked: bool,
}

impl GoogleGate {
    fn success(&mut self) {
        self.succeeded = true;
        self.consecutive_failures = 0;
    }
    /// Returns (opened circuit now, spend an individual retry). Before the route
    /// is proven to work, preserve every pending item's existing retry budget.
    fn failure(&mut self, immediate: bool) -> (bool, bool) {
        self.consecutive_failures += 1;
        let opened = !self.blocked && (immediate || self.consecutive_failures >= GOOGLE_FAIL_LIMIT);
        self.blocked |= opened;
        (opened, self.succeeded && !self.blocked && !immediate)
    }
}

/// Limit actual Google network transfers separately from the bounded local
/// processing pipeline. Retain the permit on a network failure until the
/// caller has updated the provider circuit; the diagnostic remains sequential.
struct GoogleTransfer<'a> {
    permit: Option<tokio::sync::SemaphorePermit<'a>>,
    gate: &'a std::sync::Mutex<GoogleGate>,
    sequential: bool,
    completed: bool,
}

impl GoogleTransfer<'_> {
    fn downloaded(&mut self) {
        self.completed = true;
        self.gate.lock().unwrap().success();
        if !self.sequential {
            self.permit.take();
        }
    }
}

fn reset_download_progress(s: &mut DaemonStatus, total: u64) {
    s.progress_done = 0;
    s.progress_total = total;
    s.progress_attempted = 0;
    s.progress_saved = 0;
    s.progress_failed = 0;
    s.progress_skipped = 0;
    s.progress_deferred = 0;
}

fn unsupported_video(m: &PendingMedia) -> bool {
    m.kind == MediaKind::Video || (m.kind == MediaKind::Gif && m.url.contains(".mp4"))
}

/// Download against the very same Google provider that scanned the timeline.
/// No login or per-item fallback on a disabled, unscanned, or failed Google feed.
pub async fn download_pending(
    app: &Arc<App>,
    settings: &Settings,
    google_photos: Option<Arc<dyn Provider>>,
    sample: bool,
    cancel: &SyncCancel,
) -> Result<(u64, u64)> {
    download_pending_inner(app, settings, google_photos, sample, false, cancel)
        .await
        .map(|(saved, failed, _)| (saved, failed))
}

async fn download_pending_inner(
    app: &Arc<App>,
    settings: &Settings,
    google_photos: Option<Arc<dyn Provider>>,
    sample: bool,
    only_google: bool,
    cancel: &SyncCancel,
) -> Result<(u64, u64, u64)> {
    if cancel.cancelled() {
        return Ok((0, 0, 0));
    }
    let mut pending = {
        let db = app.db.lock().unwrap();
        for p in Platform::ALL {
            if !(sample || only_google) || p == Platform::GooglePhotos {
                db.set_nsfw_allowed(
                    p,
                    settings.platform(p).download_nsfw,
                    settings.classifier.nsfw_from_image,
                )?;
            }
        }
        db.pending_media(100_000)?
    };
    if only_google {
        pending.retain(|m| m.platform == Platform::GooglePhotos);
    }
    if google_photos.is_none() {
        pending.retain(|m| m.platform != Platform::GooglePhotos);
    }
    if sample {
        pending.retain(|m| {
            m.platform == Platform::GooglePhotos
                && !unsupported_video(m)
                && google_photos.as_ref().is_some_and(|g| g.scanned_media(&m.post_id))
        });
        pending.truncate(GOOGLE_SAMPLE_LIMIT);
    }
    if pending.is_empty() {
        if sample {
            app.log(LogLevel::Info, t!(log.google_sample_empty));
        }
        return Ok((0, 0, 0));
    }
    ensure_classifier_ready(app, settings).await;
    if cancel.cancelled() {
        return Ok((0, 0, 0));
    }
    let total = pending.len() as u64;
    app.update_status(|s| {
        s.phase = SyncPhase::Downloading;
        s.current_source = None;
        reset_download_progress(s, total);
    });
    let http = reqwest::Client::builder()
        .user_agent(likes_providers::BROWSER_UA)
        .timeout(Duration::from_secs(120))
        .build()?;
    let parallel = settings.max_parallel_downloads.max(1) as usize;
    let pacer = Arc::new(Pacer::new(Duration::from_millis(settings.download_delay_ms as u64)));
    let gate = Arc::new(std::sync::Mutex::new(GoogleGate::default()));
    let deferred = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let auth_errors = Arc::new(std::sync::atomic::AtomicU64::new(0));
    // Bound active Google transfers separately from local classification.
    // buffer_unordered still bounds the combined network + local pipeline.
    let google_limit = Arc::new(tokio::sync::Semaphore::new(if sample { 1 } else { 8 }));

    futures::stream::iter(pending)
        .take_while(|_| futures::future::ready(!cancel.cancelled()))
        .map(|m| {
            let (app, http, settings, pacer) =
                (app.clone(), http.clone(), settings.clone(), pacer.clone());
            let (google_photos, gate, google_limit, deferred) =
                (google_photos.clone(), gate.clone(), google_limit.clone(), deferred.clone());
            let auth_errors = auth_errors.clone();
            let cancel = cancel.clone();
            async move {
                if cancel.cancelled() { return; }
                let google = m.platform == Platform::GooglePhotos;
                let video = unsupported_video(&m);
                let mut transfer = if google && !video {
                    Some(GoogleTransfer {
                        permit: Some(tokio::select! { biased; _ = cancel.wait() => return, permit = google_limit.acquire() => permit.expect("open semaphore") }),
                        gate: &gate,
                        sequential: sample,
                        completed: false,
                    })
                } else {
                    None
                };
                if cancel.cancelled() { return; }
                if google && !video && gate.lock().unwrap().blocked {
                    // Deferred, not failed: no HTTP request or database mutation.
                    // Count it separately from completed/attempted files.
                    deferred.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return;
                }
                let id = m.id;
                if !video {
                    app.update_status(|s| s.progress_attempted += 1);
                }
                let result =
                    process_media(&app, &http, &settings, &pacer, google_photos.as_deref(), m, &cancel, transfer.as_mut())
                        .await;
                if result.is_err() && cancel.cancelled() { return; }
                match &result {
                    Ok(_) if google && !video && transfer.as_ref().is_some_and(|t| !t.completed) => gate.lock().unwrap().success(),
                    Err(e) if google && transfer.as_ref().is_none_or(|t| !t.completed) => {
                        let auth = is_auth_error(e);
                        let rate = rate_limit(e).is_some();
                        set_google_cooldown(&app, e);
                        let (opened, consume) = gate.lock().unwrap().failure(auth || rate);
                        if auth {
                            auth_errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            app.set_account_error(
                                Platform::GooglePhotos,
                                Some(t!(error.session_expired).into()),
                            );
                        }
                        let deferred_error = e.chain().any(|cause| {
                            matches!(
                                cause.downcast_ref::<ProviderError>(),
                                Some(ProviderError::Deferred(_))
                            )
                        });
                        if consume && !sample && !deferred_error {
                            let error = format!("{e:#}");
                            let _ = media_db(&app, move |db| db.mark_attempt_failed(id, &error).map(|_| ())).await;
                        }
                        if opened {
                            if !auth && !rate && let Some(provider) = google_photos.as_ref() {
                                provider.pause_after_repeated_errors();
                            }
                            app.log(
                                LogLevel::Error,
                                t!(log.google_paused, e = format_args!("{e:#}")),
                            );
                        } else {
                            tracing::warn!("Google Photos media {id}: {e:#}");
                        }
                    }
                    Err(e) => {
                        // A local failure after a successful download should
                        // not trip Google's network circuit.
                        if !sample {
                            let error = format!("{e:#}");
                            let _ = media_db(&app, move |db| db.mark_attempt_failed(id, &error).map(|_| ())).await;
                        }
                        tracing::warn!("media {id}: {e:#}");
                    }
                    _ => {}
                }
                app.update_status(|s| {
                    s.progress_done += 1;
                    match result {
                        Ok(true) => s.progress_saved += 1,
                        Ok(false) => s.progress_skipped += 1,
                        Err(_) => s.progress_failed += 1,
                    }
                });
            }
        })
        .buffer_unordered(parallel)
        .for_each(|_| async {})
        .await;
    app.update_status(|s| {
        s.progress_deferred = if cancel.cancelled() {
            total.saturating_sub(s.progress_done)
        } else {
            deferred.load(std::sync::atomic::Ordering::Relaxed)
        }
    });
    let st = app.status();
    app.log(
        LogLevel::sync_outcome(cancel.cancelled(), st.progress_saved, st.progress_failed),
        t!(
            log.download_summary,
            attempted = st.progress_attempted,
            saved = st.progress_saved,
            failed = st.progress_failed,
            skipped = st.progress_skipped,
            deferred = st.progress_deferred
        ),
    );
    Ok((
        st.progress_saved,
        st.progress_failed,
        auth_errors.load(std::sync::atomic::Ordering::Relaxed),
    ))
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

/// SQLite work (including waiting for its mutex) must not block polling other
/// futures in the single download stream. Writes still use the same serialized
/// connection and are awaited before reporting progress or finishing a run.
async fn media_db<T: Send + 'static>(
    app: &Arc<App>,
    f: impl FnOnce(&likes_core::db::Db) -> Result<T> + Send + 'static,
) -> Result<T> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || f(&app.db.lock().unwrap())).await?
}

async fn process_media(
    app: &Arc<App>,
    http: &reqwest::Client,
    settings: &Settings,
    pacer: &Pacer,
    google_photos: Option<&dyn Provider>,
    m: PendingMedia,
    cancel: &SyncCancel,
    google_transfer: Option<&mut GoogleTransfer<'_>>,
) -> Result<bool> {
    anyhow::ensure!(!cancel.cancelled(), "cancelled");
    if unsupported_video(&m) {
        let id = m.id;
        media_db(app, move |db| db.mark_skipped(id, "video is not supported yet")).await?;
        return Ok(false);
    }
    tokio::select! { biased; _ = cancel.wait() => anyhow::bail!("cancelled"), _ = pacer.wait() => {} };
    let bytes = tokio::select! { biased; _ = cancel.wait() => anyhow::bail!("cancelled"), bytes = async { let bytes = if m.platform == Platform::GooglePhotos {
        let google = google_photos.context("connect Google Photos to download the library")?;
        match google.download_original(&m.post_id).await {
            Ok(bytes) => axum::body::Bytes::from(bytes),
            Err(e) => return Err(e.into()),
        }
    } else {
        download(http, likes_providers::file_requests(m.platform, &m.url), OPTIONAL_WAIT).await?
    }; Ok::<_, anyhow::Error>(bytes) } => bytes };
    anyhow::ensure!(!cancel.cancelled(), "cancelled");
    let bytes = match bytes {
        Err(e)
            if matches!(
                e.downcast_ref::<ProviderError>(),
                Some(ProviderError::UnsupportedMedia)
            ) =>
        {
            let id = m.id;
            media_db(app, move |db| db.mark_skipped(id, "unsupported image format")).await?;
            return Ok(false);
        }
        other => other?,
    };
    // Validated bytes are in memory. Give the network slot to another image
    // while this file hashes, classifies, fingerprints and saves locally.
    if let Some(transfer) = google_transfer {
        transfer.downloaded();
    }
    // From here, finish the classification and atomic save; never drop a file writer.
    let hash = blake3::hash(&bytes).to_hex().to_string();
    let id = m.id;
    let check_hash = hash.clone();
    if media_db(app, move |db| {
        // a stored file that is gone from the disk is stored again below
        if let Some((original, path)) = db.find_by_hash(&check_hash)?
            && std::path::Path::new(&path).is_file()
        {
            db.mark_duplicate(id, &check_hash, original)?;
            return Ok(true);
        }
        Ok(false)
    })
    .await?
    {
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
            clf.lock().unwrap().as_mut().map(|c| {
                c.analyze(&data, &PostText { title: &title, community: community.as_deref() })
            })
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
        let id = m.id;
        media_db(app, move |db| db.mark_skipped(id, likes_core::db::NSFW_IMAGE_SKIP)).await?;
        return Ok(false);
    }
    let fingerprint = {
        let data = bytes.clone();
        tokio::task::spawn_blocking(move || likes_core::fingerprint::of_bytes(&data)).await?
    };
    if let Err(e) = &fingerprint {
        tracing::warn!("fingerprint of media {}: {e:#}", m.id);
    }
    // without AI features the file has no folder at all
    let known = analysis.as_ref().map(|a| a.folder);
    let folder = known.unwrap_or(FolderKind::Other);
    let category = (known.is_some() || app.settings().ai() != AiLevel::None).then(|| folder.key());
    let data: Vec<u8> = match &analysis {
        Some(a) if settings.classifier.write_tags && a.tagged() => {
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
    let size = data.len() as u64;
    let (saved, record) = media_db(app, move |db| {
        let mut id = m.id;
        match db.find_by_hash(&hash)? {
            // the same file came from another post while this one was being analyzed
            Some((original, stored)) if std::path::Path::new(&stored).is_file() => {
                let _ = std::fs::remove_file(&path);
                db.mark_duplicate(m.id, &hash, original)?;
                return Ok((false, None));
            }
            // its file was gone: this one takes its place
            Some((original, _)) => {
                db.update_file(original, &path_str, folder.key())?;
                db.update_size(original, size)?;
                db.mark_duplicate(m.id, &hash, original)?;
                id = original;
            }
            None => db.mark_done(m.id, &hash, &path_str, size, category, None)?,
        }
        if let Some(a) = &analysis {
            library::store_analysis(db, id, a)?;
        }
        db.set_fingerprint(id, fingerprint.as_ref().ok())?;
        Ok((true, db.media_by_id(id)?))
    })
    .await?;
    if let Some(r) = record {
        app.emit(Event::MediaSaved(r));
    }
    Ok(saved)
}

/// How long an optional address may take to start answering.
const OPTIONAL_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Tries the addresses in turn (see [`FileRequest`]). `wait` limits the time to
/// the first bytes of an optional one, not the transfer of a large file.
async fn download(
    http: &reqwest::Client,
    requests: Vec<FileRequest>,
    wait: std::time::Duration,
) -> Result<axum::body::Bytes> {
    let mut failed = None;
    for r in requests {
        let get = async {
            let mut req = http.get(&r.url);
            if let Some(referer) = r.referer {
                req = req.header(reqwest::header::REFERER, referer);
            }
            let resp = if r.optional {
                tokio::time::timeout(wait, req.send())
                    .await
                    .with_context(|| format!("no answer in {} s", wait.as_secs()))??
            } else {
                req.send().await?
            };
            Ok::<_, anyhow::Error>(resp.error_for_status()?.bytes().await?)
        };
        let error = match get.await {
            Ok(b) if !r.optional || sniff_ext(&b).is_some() => return Ok(b),
            Ok(_) => anyhow::anyhow!("the answer is not a known image"),
            Err(e) if r.optional || not_found(&e) => e,
            Err(e) => return Err(e),
        };
        tracing::debug!("trying the next address: {error:#}");
        failed = Some(error);
    }
    Err(failed.context("no address")?)
}

fn not_found(e: &anyhow::Error) -> bool {
    e.downcast_ref::<reqwest::Error>().and_then(|e| e.status())
        == Some(reqwest::StatusCode::NOT_FOUND)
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

/// Serialize model installation, loading and idle unloading.
pub(crate) static PREPARING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
        let dropped = tokio::task::spawn_blocking(move || clf.lock().unwrap().take().is_some())
            .await
            .unwrap_or(false);
        if dropped {
            tracing::info!("models unloaded after {} s without work", idle.as_secs());
        }
    }
}

/// Loads installed models on first use. Only the component manager starts downloads.
pub async fn ensure_classifier_ready(app: &Arc<App>, settings: &Settings) {
    if settings.ai() == AiLevel::None {
        return;
    }
    app.touch_classifier();
    if app.classifier.lock().unwrap().is_some() {
        return;
    }
    let _preparing = PREPARING.lock().await;
    // the choice may have changed during the wait
    let settings = &app.settings();
    if settings.ai() == AiLevel::None || app.classifier.lock().unwrap().is_some() {
        return;
    }
    let Some((paths, accel)) = prepare(app, settings) else { return };
    app.update_status(|s| {
        if !s.classifier_ready {
            s.classifier_message = Some(t!(components.preparing).into());
        }
    });
    let custom = settings.classifier.characters.clone();
    let level = settings.ai();
    let loaded = tokio::task::spawn_blocking(move || {
        likes_classifier::Analyzer::load(&paths, &custom, &accel, level)
    })
    .await;
    // the journal says it once; later loads (after an idle unload) only go to the log file
    static ANNOUNCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    match loaded {
        Ok(Ok(c)) => {
            let device = match &c.gpu {
                Some(name) => name.clone(),
                None => "CPU".to_string(),
            };
            if let Some(e) = &c.gpu_error {
                app.log(LogLevel::Warn, t!(log.gpu_unavailable, e = e));
            }
            if ANNOUNCED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                tracing::info!("models loaded · {device}");
            } else {
                app.log(LogLevel::Info, t!(log.classifier_ready, device = device));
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
                s.classifier_message = Some(t!(components.model_failed, e = format_args!("{e:#}")));
            });
            app.log(LogLevel::Error, t!(components.model_failed, e = format_args!("{e:#}")));
        }
        Err(e) => app.log(LogLevel::Error, format!("Classifier task: {e}")),
    }
}

fn prepare(
    app: &Arc<App>,
    settings: &Settings,
) -> Option<(likes_classifier::AssetPaths, likes_classifier::Accel)> {
    let dir = match likes_core::paths::models_dir() {
        Ok(d) => d,
        Err(e) => {
            app.log(LogLevel::Error, format!("{e:#}"));
            return None;
        }
    };
    let paths = likes_classifier::AssetPaths::in_dir(&dir);
    if !paths.all_present(settings.ai()) {
        crate::components::refresh(app);
        return None;
    }
    let accel = accel(settings, &dir);
    if let likes_classifier::Accel::Gpu(rt) = &accel
        && likes_classifier::loaded_runtime().is_some_and(|p| p != rt.onnxruntime)
    {
        app.log(LogLevel::Info, t!(log.gpu_restart));
        (app.restart)();
        return None;
    }
    Some((paths, accel))
}

/// Where the models are to run by the settings and the installed components.
pub(crate) fn accel(settings: &Settings, models: &std::path::Path) -> likes_classifier::Accel {
    let rt = likes_classifier::GpuRuntime::in_dir(models);
    if cfg!(windows) && settings.classifier.gpu && rt.runtime_present() {
        likes_classifier::Accel::Gpu(rt)
    } else {
        likes_classifier::Accel::Cpu
    }
}

/// Drops the loaded models and loads them again with the current settings.
pub async fn reload_classifier(app: &Arc<App>) {
    {
        // a load in progress would put back the models of the previous settings
        let _preparing = PREPARING.lock().await;
        let clf = app.classifier.clone();
        // waits for an analysis in progress
        let _ = tokio::task::spawn_blocking(move || clf.lock().unwrap().take()).await;
        app.update_status(|s| {
            s.classifier_ready = false;
            s.classifier_device = None;
        });
    }
    let settings = app.settings();
    ensure_classifier_ready(app, &settings).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_circuit_preserves_unproven_retry_budget_and_blocks_after_five() {
        let mut gate = GoogleGate::default();
        for _ in 0..4 {
            assert_eq!(gate.failure(false), (false, false));
        }
        assert_eq!(gate.failure(false), (true, false));
        assert!(gate.blocked);
        gate.success();
        assert!(gate.blocked, "late in-flight success cannot reopen circuit");
        let mut gate = GoogleGate::default();
        gate.success();
        assert_eq!(gate.failure(false), (false, true));
        gate.success();
        assert_eq!(gate.consecutive_failures, 0);
        assert_eq!(gate.failure(true), (true, false));
    }

    #[tokio::test]
    async fn network_slot_is_released_before_local_processing_but_sample_stays_sequential() {
        let gate = std::sync::Mutex::new(GoogleGate::default());
        let slots = tokio::sync::Semaphore::new(8);
        let mut transfers = Vec::new();
        for _ in 0..8 {
            transfers.push(GoogleTransfer {
                permit: Some(slots.acquire().await.unwrap()),
                gate: &gate,
                sequential: false,
                completed: false,
            });
        }
        assert!(slots.try_acquire().is_err());
        // The first file is still in the local pipeline, but another download
        // may start immediately. No ninth simultaneous network transfer.
        transfers[0].downloaded();
        let replacement = slots.try_acquire().unwrap();
        assert!(transfers[0].completed);
        assert!(slots.try_acquire().is_err());
        drop(replacement);
        drop(transfers);
        assert_eq!(slots.available_permits(), 8);
        let one = tokio::sync::Semaphore::new(1);
        let mut sample = GoogleTransfer {
            permit: Some(one.acquire().await.unwrap()),
            gate: &gate,
            sequential: true,
            completed: false,
        };
        sample.downloaded();
        assert!(one.try_acquire().is_err());
        drop(sample);
        assert!(one.try_acquire().is_ok());
    }

    #[test]
    fn sniffs_formats() {
        assert_eq!(sniff_ext(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(sniff_ext(b"\x89PNG\r\n"), Some("png"));
        assert_eq!(sniff_ext(b"RIFF1234WEBPVP8 "), Some("webp"));
        assert_eq!(sniff_ext(b"<html>"), None);
    }
}

#[cfg(test)]
mod download_tests {
    use super::*;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::get;

    const PNG: &[u8] = b"\x89PNG\r\n";

    #[tokio::test]
    async fn moves_on_only_when_it_may() {
        let app = axum::Router::new()
            .route("/ok", get(|| async { PNG }))
            .route(
                "/slow",
                get(|| async {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    PNG
                }),
            )
            .route("/page", get(|| async { "<html>" }))
            .route("/broken", get(|| async { StatusCode::INTERNAL_SERVER_ERROR }))
            .route(
                "/guarded",
                get(|h: HeaderMap| async move {
                    if h.contains_key("referer") { Ok(PNG) } else { Err(StatusCode::FORBIDDEN) }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let req = |path: &str, optional| FileRequest {
            url: format!("{base}{path}"),
            referer: None,
            optional,
        };
        let run = async |list: Vec<FileRequest>| {
            download(&http, list, std::time::Duration::from_secs(1)).await.map(|b| b.to_vec())
        };

        // a vital address: only "not found" moves on
        assert_eq!(run(vec![req("/none", false), req("/ok", false)]).await.unwrap(), PNG);
        assert!(run(vec![req("/broken", false), req("/ok", false)]).await.is_err());
        assert!(run(vec![req("/none", false)]).await.is_err());
        // an optional one: any failure and anything but a picture does
        for first in ["/none", "/broken", "/page"] {
            assert_eq!(
                run(vec![req(first, true), req("/ok", false)]).await.unwrap(),
                PNG,
                "{first}"
            );
        }
        // a silent optional address is left early, a vital one is waited for
        let started = std::time::Instant::now();
        assert_eq!(run(vec![req("/slow", true), req("/ok", false)]).await.unwrap(), PNG);
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        assert_eq!(run(vec![req("/slow", false)]).await.unwrap(), PNG);
        assert!(run(vec![req("/guarded", false)]).await.is_err());
        assert_eq!(
            run(vec![FileRequest {
                referer: Some("https://example.com/"),
                ..req("/guarded", false)
            }])
            .await
            .unwrap(),
            PNG
        );
        assert!(run(vec![]).await.is_err());
    }
}
