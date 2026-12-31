//! Sync pipeline: fetch feeds -> record posts -> download media -> classify -> store.

use likes_core::t;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::StreamExt;
use likes_core::config::{Settings, sanitize_component};
use likes_core::db::PendingMedia;
use likes_core::model::*;
use likes_ipc::{Event, LogLevel};
use likes_providers::{FileRequest, Provider, ProviderError, oauth};

use crate::app::App;
use crate::cancel::Cancel;
use crate::incoming::{Arrived, Incoming};
use crate::library;
use crate::limits::{Asked, LONGEST_WAIT, Limits};

#[derive(Default)]
struct Counters {
    new_posts: u64,
    new_files: u64,
    errors: u64,
}

/// Runs a full sync. Errors of individual sources/files are logged and counted.
/// Once cancelled it finishes the files being sorted; the rest stays in the queue.
pub(crate) async fn run(app: &Arc<App>, trigger: &str, only: Option<Platform>, cancel: &Cancel) {
    let settings = app.settings();
    let run_id = app.db.lock().unwrap().start_run(trigger).ok();
    let mut c = Counters::default();
    app.log(
        LogLevel::Info,
        if trigger == "manual" {
            t!(log.sync_manual).to_string()
        } else {
            t!(log.sync_scheduled).to_string()
        },
    );

    'feeds: for platform in Platform::all() {
        if cancel.is_cancelled() {
            break;
        }
        if only.is_some_and(|o| o != platform) {
            continue;
        }
        let sources: Vec<Source> =
            platform.sources().filter(|s| settings.sources.enabled(*s)).collect();
        if sources.is_empty() {
            continue;
        }
        let provider = match provider_for(app, &settings, platform).await {
            Ok(Some(p)) => p,
            Ok(None) => continue, // not connected
            Err(e) => {
                c.errors += 1;
                if is_auth_error(&e) {
                    app.set_account_error(platform, Some(t!(error.session_expired).into()));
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
            match fetch_source(app, &settings, provider.as_ref(), source, cancel).await {
                Ok(n) => {
                    c.new_posts += n;
                    if cancel.is_cancelled() {
                        break 'feeds;
                    }
                    app.log(
                        LogLevel::Info,
                        t!(log.feed_new, platform = platform.title(), feed = source.title(), n = n),
                    );
                }
                Err(e) => {
                    platform_ok = false;
                    c.errors += 1;
                    if is_auth_error(&e) {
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
        }
    }

    if only != Some(Platform::LOCAL) {
        match download_pending(app, &settings, cancel).await {
            Ok((files, errs)) => {
                c.new_files += files;
                c.errors += errs;
            }
            Err(e) => {
                c.errors += 1;
                app.log(LogLevel::Error, t!(log.downloads_failed, e = format_args!("{e:#}")));
            }
        }
    }
    if only.is_none_or(|o| o == Platform::LOCAL) && !cancel.is_cancelled() {
        match crate::local::check_all(app, cancel).await {
            Ok((files, errs)) => {
                c.new_files += files;
                c.errors += errs;
            }
            Err(e) => {
                c.errors += 1;
                app.log(LogLevel::Error, format!("{}: {e:#}", Platform::LOCAL.title()));
            }
        }
    }

    let cancelled = app.end_sync();
    if !cancelled {
        library::spawn(app, library::Pass::Missing);
    }

    let now = chrono::Utc::now();
    if let Some(id) = run_id {
        let db = app.db.lock().unwrap();
        let _ = db.finish_run(
            id,
            c.new_posts,
            c.new_files,
            c.errors,
            cancelled.then_some(SyncRun::CANCELLED),
        );
        if let Ok(runs) = db.recent_runs(1)
            && let Some(r) = runs.into_iter().next()
        {
            app.emit(Event::SyncFinished(r));
        }
    }
    app.update_status(|s| {
        s.phase = SyncPhase::Idle;
        s.sync_cancelling = false;
        s.current_source = None;
        s.adding = None;
        s.progress_done = 0;
        s.progress_total = 0;
        if !cancelled {
            s.last_sync = Some(now);
        }
    });
    app.log(
        LogLevel::Info,
        if cancelled {
            t!(log.sync_cancelled, posts = c.new_posts, files = c.new_files)
        } else {
            t!(log.sync_done, posts = c.new_posts, files = c.new_files, errors = c.errors)
        },
    );
    crate::looking::spawn(app);
    crate::reading::spawn(app);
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

/// Pages through a feed until it reaches already known posts. Returns the number of new
/// posts; a cancelled scan stays unfinished, and the next one makes up for it.
async fn fetch_source(
    app: &App,
    settings: &Settings,
    provider: &dyn Provider,
    source: Source,
    cancel: &Cancel,
) -> Result<u64> {
    let scan = app.db.lock().unwrap().begin_scan(source)?;
    let limit = if scan.initial && settings.initial_limit > 0 {
        settings.initial_limit as u64
    } else {
        u64::MAX
    };
    let started = chrono::Utc::now().timestamp_micros();
    let mut cursor = None;
    let mut new_posts = 0u64;
    let mut seen = 0u64;
    loop {
        let answer = cancel.unless(provider.fetch_page(source, cursor.clone())).await;
        let Some(answer) = answer else { return Ok(new_posts) };
        let page = match answer {
            Err(ProviderError::RateLimited(wait)) if wait <= LONGEST_WAIT => {
                app.log(
                    LogLevel::Warn,
                    t!(
                        log.rate_limited,
                        platform = provider.platform().title(),
                        feed = source.title(),
                        secs = wait.as_secs()
                    ),
                );
                // cancelled meanwhile: the next turn of the loop returns
                let _ = cancel.unless(tokio::time::sleep(wait)).await;
                continue;
            }
            other => other?,
        };
        // 18+ media is stored too; download_pending skips or requeues it per setting.
        // Feeds are newest-first: a page of posts known before means we caught up.
        let (posts, scan, top) = (page.posts, scan.clone(), started - seen as i64);
        let on_page = posts.len() as u64;
        let (new_on_page, caught_up) =
            app.with_db(move |db| db.record_page(&posts, source, &scan, top)).await?;
        new_posts += new_on_page;
        seen += on_page;
        app.update_status(|s| s.progress_done = seen);

        if caught_up || page.next.is_none() || on_page == 0 || seen >= limit {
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
async fn download_pending(
    app: &Arc<App>,
    settings: &Settings,
    cancel: &Cancel,
) -> Result<(u64, u64)> {
    if cancel.is_cancelled() {
        return Ok((0, 0));
    }
    let mut pending = {
        let db = app.db.lock().unwrap();
        for p in Platform::all() {
            db.set_nsfw_allowed(
                p,
                settings.platform(p).download_nsfw,
                settings.classifier.nsfw_from_image,
            )?;
        }
        let mut pending = db.pending_media(100_000)?;
        // files of a service the program no longer has stay in the queue
        pending.retain(|m| m.platform.is_known());
        pending
    };
    let incoming = Incoming::open(likes_core::paths::incoming_dir()?, &pending)?;
    for (p, home) in &settings.homes().own {
        if pending.iter().any(|m| m.platform == *p) && crate::moving::away(settings, *p) {
            pending.retain(|m| m.platform != *p);
            let path = home.display();
            app.log(LogLevel::Warn, t!(log.folder_away, service = p.title(), path = path));
        }
    }
    if pending.is_empty() {
        return Ok((0, 0));
    }
    // the models are loaded only when there is something to analyze
    ensure_classifier_ready(app, settings).await;
    if !has_models(app) {
        // files the user wants checked for 18+ are not stored unchecked
        let all = pending.len();
        pending.retain(|m| !checked_for_nsfw(settings, m.platform));
        if pending.len() < all {
            app.log(LogLevel::Warn, t!(log.unchecked_wait, n = all - pending.len()));
        }
        if pending.is_empty() {
            return Ok((0, 0));
        }
    }
    let total = pending.len() as u64;
    app.update_status(|s| {
        s.phase = SyncPhase::Downloading;
        s.current_source = None;
        s.progress_done = 0;
        s.progress_downloaded = 0;
        s.progress_total = total;
    });
    let http = reqwest::Client::builder()
        .user_agent(likes_providers::BROWSER_UA)
        .timeout(Duration::from_secs(120))
        .build()?;
    let parallel = settings.max_parallel_downloads.max(1) as usize;
    let pacer = Arc::new(Pacer::new(Duration::from_millis(settings.download_delay_ms as u64)));

    let limits = Limits::default();
    // downloads do not wait for the models: what has come is sorted next to them
    let (arrived, waiting) = tokio::sync::mpsc::unbounded_channel();
    let step = Step { app, settings, cancel };

    let downloads = async {
        let mut errors = 0;
        let mut queue = pending;
        loop {
            let done: Vec<Got> = futures::stream::iter(queue)
                .take_while(|_| std::future::ready(!cancel.is_cancelled()))
                .map(|m| step.get_file(&http, &pacer, &limits, &incoming, m))
                .buffer_unordered(parallel)
                .inspect(|got| {
                    if !matches!(got, Got::Later(_)) {
                        app.update_status(|s| {
                            s.progress_downloaded += 1;
                            s.progress_done += u64::from(!matches!(got, Got::File(_)));
                        });
                    }
                })
                .filter_map(|got| {
                    std::future::ready(match got {
                        Got::File(f) => {
                            let _ = arrived.send(*f);
                            None
                        }
                        other => Some(other),
                    })
                })
                .collect()
                .await;
            queue = Vec::new();
            for d in done {
                match d {
                    Got::Failed => errors += 1,
                    Got::Later(m) => queue.push(*m),
                    Got::File(_) | Got::Nothing => {}
                }
            }
            // the other services are finished: now the pauses are waited for
            queue.retain(|m| limits.pause(m.platform).is_some());
            let Some(wait) = queue.iter().filter_map(|m| limits.pause(m.platform)).min() else {
                break;
            };
            if cancel.unless(tokio::time::sleep(wait)).await.is_none() {
                break;
            }
        }
        drop(arrived);
        if settings.ai() != AiLevel::None {
            app.update_status(|s| s.phase = SyncPhase::Classifying);
        }
        errors
    };

    // one file at a time is in the models, the others are prepared for them, compared and written
    let sorting = futures::stream::unfold(waiting, async |mut w| Some((w.recv().await?, w)))
        .map(|f| step.sort_file(f))
        .buffer_unordered(prepared_at_once())
        .fold((0, 0), |(files, errors), stored| {
            std::future::ready(match stored {
                Some(true) => (files + 1, errors),
                Some(false) => (files, errors),
                None => (files, errors + 1),
            })
        });

    let (failed, (files, errors)) = tokio::join!(downloads, sorting);
    Ok((files, errors + failed))
}

/// Whether pictures of the service that look 18+ are not to be stored.
fn checked_for_nsfw(settings: &Settings, p: Platform) -> bool {
    settings.ai() == AiLevel::Full
        && settings.classifier.nsfw_from_image
        && !settings.platform(p).download_nsfw
}

enum Got {
    File(Box<Arrived>),
    /// A skipped or a cancelled one.
    Nothing,
    Failed,
    /// Its service asked to wait.
    Later(Box<PendingMedia>),
}

/// What the steps of a file share.
struct Step<'a> {
    app: &'a Arc<App>,
    settings: &'a Settings,
    cancel: &'a Cancel,
}

impl Step<'_> {
    /// Downloads a file, minding the pauses its service asked for.
    async fn get_file(
        &self,
        http: &reqwest::Client,
        pacer: &Pacer,
        limits: &Limits,
        incoming: &Incoming,
        m: PendingMedia,
    ) -> Got {
        let app = self.app;
        if let Some(size) = incoming.left_over(&m).await {
            let id = m.id;
            return match incoming.put(m, size, None, self.cancel).await {
                Ok(Some(f)) => Got::File(Box::new(f)),
                Ok(None) => Got::Nothing,
                Err(e) => self.failed(id, &e).await,
            };
        }
        if limits.pause(m.platform) != Some(Duration::ZERO) {
            return Got::Later(Box::new(m));
        }
        match self.fetch(http, pacer, incoming, &m).await {
            Ok(file) => {
                limits.answered(m.platform);
                file.map_or(Got::Nothing, |f| Got::File(Box::new(f)))
            }
            Err(e) => {
                let Some(wait) = asked_to_wait(&e) else { return self.failed(m.id, &e).await };
                // the file is not to blame: it keeps its attempts
                let platform = m.platform.title();
                match limits.asked(m.platform, wait) {
                    Asked::Pause => app.log(
                        LogLevel::Warn,
                        t!(log.files_paused, platform = platform, secs = wait.as_secs()),
                    ),
                    Asked::Over => {
                        app.log(LogLevel::Warn, t!(log.files_put_off, platform = platform))
                    }
                    Asked::Again => {}
                }
                Got::Later(Box::new(m))
            }
        }
    }

    async fn failed(&self, id: i64, e: &anyhow::Error) -> Got {
        tracing::warn!("media {id}: {e:#}");
        let error = format!("{e:#}");
        let _ = self.app.with_db(move |db| db.mark_attempt_failed(id, &error)).await;
        Got::Failed
    }

    /// Sorts and stores a downloaded file: whether it was a new one, None when it failed.
    /// Those a cancelled sync has not begun wait for the next one.
    async fn sort_file(&self, f: Arrived) -> Option<bool> {
        // a file whose folder is not there waits, too
        if self.cancel.is_cancelled() || crate::moving::away(&self.app.settings(), f.media.platform)
        {
            return Some(false);
        }
        let r = self.store(&f).await;
        crate::incoming::remove(&f.path).await;
        let stored = match r {
            Ok(stored) => Some(stored),
            Err(e) => {
                self.failed(f.media.id, &e).await;
                None
            }
        };
        self.app.update_status(|s| s.progress_done += 1);
        stored
    }
}

fn asked_to_wait(e: &anyhow::Error) -> Option<Duration> {
    e.chain().find_map(|c| match c.downcast_ref() {
        Some(ProviderError::RateLimited(wait)) => Some(*wait),
        _ => None,
    })
}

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

impl Step<'_> {
    /// None: skipped or cancelled.
    async fn fetch(
        &self,
        http: &reqwest::Client,
        pacer: &Pacer,
        incoming: &Incoming,
        m: &PendingMedia,
    ) -> Result<Option<Arrived>> {
        let Self { app, settings, cancel } = *self;
        let id = m.id;
        if m.kind == MediaKind::Video || (m.kind == MediaKind::Gif && m.url.contains(".mp4")) {
            app.with_db(move |db| db.mark_skipped(id, "video is not supported yet")).await?;
            return Ok(None);
        }
        // nothing is on the disk yet, so a cancelled download is simply dropped
        let bytes = async {
            pacer.wait().await;
            let mode = settings.platform(m.platform).mode;
            let login = app.secrets.get(m.platform, mode)?.map(|cred| (mode, cred));
            let requests = likes_providers::file_requests(m.platform, login, &m.url).await?;
            let own = likes_providers::file_client(m.platform);
            download(own.as_ref().unwrap_or(http), requests, OPTIONAL_WAIT).await
        };
        let Some(bytes) = cancel.unless(bytes).await else { return Ok(None) };
        let bytes = bytes?;
        sniff_ext(&bytes).context("not an image")?;
        incoming.put(m.clone(), bytes.len() as u64, Some(&bytes), cancel).await
    }

    /// Returns true when a new file was stored.
    async fn store(&self, f: &Arrived) -> Result<bool> {
        let Self { app, settings, .. } = *self;
        let m = &f.media;
        let (id, platform) = (m.id, m.platform);
        let bytes = axum::body::Bytes::from(tokio::fs::read(&f.path).await?);
        let hash = blake3::hash(&bytes).to_hex().to_string();
        let same = hash.clone();
        let known = app.with_db(move |db| {
            // a stored file that is gone from the disk is stored again below
            let Some((original, path)) = db.find_by_hash(&same, platform)? else {
                return Ok(false);
            };
            let there = std::path::Path::new(&path).is_file();
            if there {
                db.mark_duplicate(id, &same, original)?;
            }
            Ok(there)
        });
        if known.await? {
            return Ok(false);
        }
        let ext = sniff_ext(&bytes).context("not an image")?;

        // tags, characters, rating and folder; without a ready model the file goes to
        // "other" and is analyzed later (analyzed_at stays empty)
        let checked = checked_for_nsfw(settings, platform);
        let analysis = if has_models(app) {
            // the models follow the present settings, not those the sync began with
            match picture(bytes.clone(), &app.settings()).await? {
                Ok(p) => match analyze(app, p).await? {
                    Some(Err(e)) if !checked => {
                        tracing::warn!("analyze media {}: {e:#}", m.id);
                        None
                    }
                    found => found.transpose()?,
                },
                Err(e) => {
                    tracing::warn!("analyze media {}: {e:#}", m.id);
                    None
                }
            }
        } else {
            None
        };
        if checked && analysis.is_none() && !has_models(app) {
            bail!("no models to check the picture for 18+");
        }
        if let Some(a) = &analysis
            && a.explicit()
            && checked
        {
            app.with_db(move |db| db.mark_skipped(id, likes_core::db::NSFW_IMAGE_SKIP)).await?;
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
        let category =
            (known.is_some() || app.settings().ai() != AiLevel::None).then(|| folder.key());
        let data: Vec<u8> = match &analysis {
            Some(a) if settings.classifier.write_tags && a.tagged() => {
                let kw = likes_classifier::keywords(&a.tags, settings.classifier.tag_threshold);
                likes_core::xmp::embed(&bytes, &kw).unwrap_or_else(|| bytes.to_vec())
            }
            _ => bytes.to_vec(),
        };

        let name = file_name(platform, &m.author, &m.post_id, m.idx, ext);
        // the folder may have been changed since the sync began
        let dir = library::folder_dir(&app.settings(), platform, folder);
        tokio::fs::create_dir_all(&dir).await?;
        let path = unique_path(dir.join(name));
        let tmp = path.with_extension("part");
        tokio::fs::write(&tmp, &data).await?;
        tokio::fs::rename(&tmp, &path).await?;

        let size = data.len() as u64;
        let record = app.with_db(move |db| {
            let path_str = path.to_string_lossy();
            let mut id = id;
            match db.find_by_hash(&hash, platform)? {
                // the same file came from another post while this one was being analyzed
                Some((original, stored)) if std::path::Path::new(&stored).is_file() => {
                    let _ = std::fs::remove_file(&path);
                    db.mark_duplicate(id, &hash, original)?;
                    return Ok(None);
                }
                // its file was gone: this one takes its place
                Some((original, _)) => {
                    db.update_file(original, &path_str, folder.key())?;
                    db.update_size(original, size)?;
                    db.mark_duplicate(id, &hash, original)?;
                    id = original;
                }
                None => db.mark_done(id, &hash, &path_str, size, category, None)?,
            }
            if let Some(a) = &analysis {
                library::store_analysis(db, id, a)?;
            }
            db.set_fingerprint(id, fingerprint.as_ref().ok())?;
            Ok(Some(db.media_by_id(id)?))
        });
        let Some(record) = record.await? else { return Ok(false) };
        if let Some(r) = record {
            app.emit(Event::MediaSaved(r));
        }
        Ok(true)
    }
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
            let mut req = http.get(&r.url).headers(r.headers.clone());
            if let Some(referer) = r.referer.as_deref() {
                req = req.header(reqwest::header::REFERER, referer);
            }
            let resp = if r.optional {
                tokio::time::timeout(wait, req.send())
                    .await
                    .with_context(|| format!("no answer in {} s", wait.as_secs()))??
            } else {
                req.send().await?
            };
            if let Some(wait) = likes_providers::http::asked_to_wait(&resp) {
                return Err(ProviderError::RateLimited(wait).into());
            }
            read_file(resp.error_for_status()?).await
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

/// Far above any picture; what is larger would only fill the memory.
pub(crate) const MAX_FILE: usize = 512 << 20;

async fn read_file(mut resp: reqwest::Response) -> Result<axum::body::Bytes> {
    let mut all = Vec::with_capacity(resp.content_length().unwrap_or(0).min(64 << 20) as usize);
    while let Some(chunk) = resp.chunk().await? {
        anyhow::ensure!(all.len() + chunk.len() <= MAX_FILE, "larger than {} MB", MAX_FILE >> 20);
        all.extend_from_slice(&chunk);
    }
    Ok(all.into())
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

/// The name a post's file is stored under.
pub(crate) fn file_name(p: Platform, author: &str, post: &str, index: i64, ext: &str) -> String {
    let (author, post) = (sanitize_component(author), sanitize_component(post));
    format!("{}_{author}_{post}_{index}.{ext}", p.as_str())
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

/// Pictures prepared for the models at the same time: enough to keep a graphics card busy.
pub(crate) fn prepared_at_once() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(2, 4)
}

/// Decodes and shrinks a file for the models. The inner error is about the file.
pub(crate) async fn picture(
    bytes: axum::body::Bytes,
    settings: &Settings,
) -> Result<Result<likes_classifier::Picture>> {
    let (level, pixai) = (settings.ai(), wants_pixai(settings));
    let work = move || likes_classifier::Picture::new(&bytes, level, pixai);
    Ok(tokio::task::spawn_blocking(work).await?)
}

/// Does not wait for a model at work: then it is there.
fn has_models(app: &App) -> bool {
    app.classifier.try_lock().map_or(true, |c| c.is_some())
}

/// None when no models are loaded.
pub(crate) async fn analyze(
    app: &App,
    picture: likes_classifier::Picture,
) -> Result<Option<Result<likes_classifier::Analysis>>> {
    app.touch_classifier();
    let clf = app.classifier.clone();
    let work = move || {
        let mut clf = clf.lock().unwrap();
        let c = clf.as_mut()?;
        Some((c.analyze(picture), c.pixai_error.take(), c.tensorrt_error.take()))
    };
    let Some((analysis, pixai_error, tensorrt_error)) = tokio::task::spawn_blocking(work).await?
    else {
        return Ok(None);
    };
    if let Some(e) = tensorrt_error {
        app.update_status(|s| s.classifier_runtime = Some(Component::DirectMl));
        app.log(LogLevel::Warn, t!(log.tensorrt_unavailable, e = e));
    }
    if let Some(e) = pixai_error {
        app.log(LogLevel::Warn, t!(log.pixai_unavailable, e = e));
        app.update_status(|s| s.classifier_pixai = false);
    }
    Ok(Some(analysis))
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
    let level = settings.ai();
    let loaded = tokio::task::spawn_blocking(move || {
        likes_classifier::Analyzer::load(&paths, &accel, level)
    })
    .await;
    // the journal says it once; later loads (after an idle unload) only go to the log file
    static ANNOUNCED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    match loaded {
        Ok(Ok(mut c)) => {
            let device = match &c.gpu {
                Some(name) => name.clone(),
                None => "CPU".to_string(),
            };
            if let Some(e) = &c.gpu_error {
                app.log(LogLevel::Warn, t!(log.gpu_unavailable, e = e));
            }
            if let Some(e) = c.tensorrt_error.take() {
                app.log(LogLevel::Warn, t!(log.tensorrt_unavailable, e = e));
            }
            if let Some(e) = c.pixai_error.take() {
                app.log(LogLevel::Warn, t!(log.pixai_unavailable, e = e));
            }
            let pixai = c.uses_pixai();
            let runtime = if c.uses_tensorrt() {
                Component::TensorRt
            } else if c.gpu.is_some() {
                Component::DirectMl
            } else {
                Component::Runtime
            };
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
                s.classifier_pixai = pixai;
                s.classifier_runtime = Some(runtime);
            });
            // a model may have just been made for the graphics card
            crate::components::refresh(app);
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
        let full = settings.ai() == AiLevel::Full;
        let rt =
            if full && likes_classifier::fits_tensorrt() { rt.with_tensorrt(models) } else { rt };
        let pixai = full && likes_classifier::gpu::fits_pixai();
        likes_classifier::Accel::Gpu(if pixai { rt.with_pixai(models) } else { rt })
    } else {
        likes_classifier::Accel::Cpu
    }
}

/// PixAI is installed and is to find the tags.
pub(crate) fn wants_pixai(settings: &Settings) -> bool {
    let accel = likes_core::paths::models_dir().map(|dir| accel(settings, &dir));
    matches!(accel, Ok(likes_classifier::Accel::Gpu(rt)) if rt.pixai.is_some())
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
            s.classifier_pixai = false;
            s.classifier_runtime = None;
        });
    }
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
            headers: Default::default(),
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
                referer: Some("https://example.com/".into()),
                ..req("/guarded", false)
            }])
            .await
            .unwrap(),
            PNG
        );
        assert!(run(vec![]).await.is_err());
    }
}

#[cfg(test)]
mod cancel_tests {
    use super::*;
    use crate::Mode;
    use axum::extract::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    const SOURCE: Source = Source::REDDIT_SAVED;
    const SOON: Duration = Duration::from_secs(5);

    fn posts(ids: std::ops::RangeInclusive<u32>, base: &str) -> Vec<Post> {
        ids.rev()
            .map(|id| Post {
                platform: Platform::REDDIT,
                id: id.to_string(),
                author: "alice".into(),
                title: String::new(),
                permalink: String::new(),
                created_at: None,
                community: None,
                nsfw: false,
                media: vec![MediaRef { url: format!("{base}/{id}"), kind: MediaKind::Image }],
            })
            .collect()
    }

    /// Two posts a page, newest first. `stuck`: the page that never comes.
    struct Feed {
        newest: u32,
        base: String,
        stuck: Option<u32>,
        limited: bool,
        asked: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl Provider for Feed {
        fn platform(&self) -> Platform {
            Platform::REDDIT
        }
        async fn whoami(&self) -> likes_providers::Result<String> {
            Ok("alice".into())
        }
        async fn fetch_page(
            &self,
            _: Source,
            cursor: Option<String>,
        ) -> likes_providers::Result<likes_providers::Page> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let page = cursor.map_or(0, |c| c.parse().unwrap());
            if self.limited {
                return Err(ProviderError::RateLimited(Duration::from_secs(600)));
            }
            if self.stuck == Some(page) {
                std::future::pending::<()>().await;
            }
            let top = self.newest - page * 2;
            Ok(likes_providers::Page {
                posts: posts(top - 1..=top, &self.base),
                next: (top > 2).then(|| (page + 1).to_string()),
            })
        }
    }

    async fn until(what: impl Fn() -> bool) {
        tokio::time::timeout(SOON, async {
            while !what() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("in time");
    }

    /// A picture of one point: only what can be decoded goes to the models.
    const DOT: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\0\0\0\0:~\x9bU\
        \0\0\0\nIDATx\x9cc`\0\0\0\x02\0\x01H\xaf\xa4q\0\0\0\0IEND\xaeB`\x82";

    /// One test: the directories come from the environment of the process.
    #[tokio::test]
    async fn stops_at_once_and_goes_on_later() {
        let dir = std::env::temp_dir().join(format!("likes-cancel-test-{}", std::process::id()));
        // left by an earlier process with the same number: the open database keeps it there
        let _ = std::fs::remove_dir_all(&dir);
        // SAFETY: no other test of this binary uses these variables
        unsafe {
            std::env::set_var(likes_core::paths::ENV_CONFIG_DIR, dir.join("config"));
            std::env::set_var(likes_core::paths::ENV_DATA_DIR, dir.join("data"));
            std::env::set_var(likes_core::paths::ENV_STORAGE_DIR, dir.join("pictures"));
            std::env::set_var(likes_core::secrets::ENV_KEY_FILE, dir.join("key"));
        }
        std::fs::create_dir_all(dir.join("config")).unwrap();
        let app = App::new(Mode::Desktop, Box::new(|| {}), Box::new(|| {})).unwrap();
        {
            let mut s = app.settings.lock().unwrap();
            s.classifier.ai = AiLevel::None;
            s.storage_root = dir.join("pictures");
            s.max_parallel_downloads = 2;
        }
        let settings = app.settings();

        // every download hangs until the server is opened
        let served = Arc::new(AtomicUsize::new(0));
        let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (count, is_open) = (served.clone(), open.clone());
        let files = axum::Router::new().route(
            "/{id}",
            axum::routing::get(move |Path(id): Path<u32>| {
                let (count, is_open) = (count.clone(), is_open.clone());
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    if !is_open.load(Ordering::SeqCst) {
                        std::future::pending::<()>().await;
                    }
                    [DOT, &id.to_le_bytes()].concat()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, files).await.unwrap() });
        let feed = |newest, stuck, limited| Feed {
            newest,
            base: base.clone(),
            stuck,
            limited,
            asked: Default::default(),
        };
        // starts the scan and cancels it at the given request
        let cancelled_at = async |feed: Feed, request: usize| {
            let cancel = Cancel::default();
            let started = Instant::now();
            let (n, ()) =
                tokio::join!(fetch_source(&app, &settings, &feed, SOURCE, &cancel), async {
                    until(|| feed.asked.load(Ordering::SeqCst) == request).await;
                    cancel.cancel();
                });
            assert!(started.elapsed() < SOON);
            n.unwrap()
        };
        let whole = async |newest| {
            let feed = feed(newest, None, false);
            let n = fetch_source(&app, &settings, &feed, SOURCE, &Cancel::default()).await;
            (n.unwrap(), feed.asked.load(Ordering::SeqCst))
        };

        // the feed: an ordinary scan, one cancelled on its second page, one that makes up
        assert_eq!(whole(4).await, (4, 2));
        assert_eq!(cancelled_at(feed(10, Some(1), false), 2).await, 2);
        assert_eq!(whole(10).await, (4, 4));
        assert_eq!(whole(10).await, (0, 1));
        // the wait a service asked for
        assert_eq!(cancelled_at(feed(10, None, true), 1).await, 0);

        // the files: two downloads hang, the rest has not begun
        let cancel = Cancel::default();
        let (r, ()) = tokio::join!(download_pending(&app, &settings, &cancel), async {
            until(|| served.load(Ordering::SeqCst) == 2).await;
            cancel.cancel();
        });
        assert_eq!(r.unwrap(), (0, 0));
        // the pause between downloads
        let mut slow = settings.clone();
        slow.download_delay_ms = 60_000;
        let cancel = Cancel::default();
        let (r, ()) = tokio::join!(download_pending(&app, &slow, &cancel), async {
            until(|| served.load(Ordering::SeqCst) == 3).await;
            cancel.cancel();
        });
        assert_eq!(r.unwrap(), (0, 0));
        // a stop before the start
        let cancel = Cancel::default();
        cancel.cancel();
        assert_eq!(download_pending(&app, &settings, &cancel).await.unwrap(), (0, 0));

        let pending = app.db.lock().unwrap().pending_media(100).unwrap();
        assert_eq!(pending.len(), 10, "everything stays in the queue");
        // an attempt spent on a stopped download would run out here
        for m in pending.iter().filter(|m| m.post_id.parse::<u32>().unwrap() > 4) {
            app.db.lock().unwrap().mark_attempt_failed(m.id, "x").unwrap();
            app.db.lock().unwrap().mark_attempt_failed(m.id, "x").unwrap();
        }
        assert_eq!(app.db.lock().unwrap().pending_count().unwrap(), 10);
        for m in pending.iter().filter(|m| m.post_id.parse::<u32>().unwrap() > 4) {
            app.db.lock().unwrap().mark_attempt_failed(m.id, "x").unwrap();
        }
        open.store(true, Ordering::SeqCst);
        // what an earlier sync has left is not asked for again, or deleted when not wanted
        let left = likes_core::paths::incoming_dir().unwrap();
        let first = app.db.lock().unwrap().pending_media(1).unwrap()[0].id;
        std::fs::write(left.join(first.to_string()), b"\x89PNG\r\nleft").unwrap();
        std::fs::write(left.join("999999"), "x").unwrap();
        std::fs::write(left.join("5.part"), "x").unwrap();
        let before = served.load(Ordering::SeqCst);
        let r = download_pending(&app, &settings, &Cancel::default()).await;
        assert_eq!(r.unwrap(), (4, 0));
        assert_eq!(served.load(Ordering::SeqCst), before + 3);
        assert_eq!(std::fs::read_dir(&left).unwrap().count(), 0);
        let stored: Vec<_> = std::fs::read_dir(&settings.storage_root)
            .unwrap()
            .map(|f| f.unwrap().path().extension().unwrap().to_owned())
            .collect();
        assert_eq!(stored, ["png"; 4], "no unfinished files");

        // busy models do not hold the downloads back; a stop leaves the files for the next sync
        for p in posts(21..=30, &base) {
            app.db.lock().unwrap().upsert_post(&p, SOURCE, 0, false).unwrap();
        }
        let before = served.load(Ordering::SeqCst);
        let cancel = Cancel::default();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (locked, is_locked) = std::sync::mpsc::channel();
        let models = app.classifier.clone();
        let busy = std::thread::spawn(move || {
            let _models = models.lock().unwrap();
            locked.send(()).unwrap();
            let _ = held.recv();
        });
        is_locked.recv().unwrap();
        let (r, ()) = tokio::join!(download_pending(&app, &settings, &cancel), async {
            until(|| app.status().progress_downloaded == 10).await;
            assert_eq!(app.status().progress_done, 0);
            cancel.cancel();
            drop(release);
        });
        busy.join().unwrap();
        let (stored, errors) = r.unwrap();
        assert!(stored < 10 && errors == 0);
        let r = download_pending(&app, &settings, &Cancel::default()).await;
        assert_eq!(r.unwrap(), (10 - stored, 0));
        assert_eq!(served.load(Ordering::SeqCst), before + 10, "each is downloaded once");

        // a service that asks to wait: its files keep their attempts and come after the pause
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let limited = axum::Router::new().route(
            "/{wait}/{id}",
            axum::routing::get(move |Path((wait, id)): Path<(String, u32)>| {
                let n = count.fetch_add(1, Ordering::SeqCst);
                async move {
                    use axum::http::{StatusCode, header::RETRY_AFTER};
                    if n < 2 || wait == "1000" {
                        return Err((StatusCode::TOO_MANY_REQUESTS, [(RETRY_AFTER, wait)]));
                    }
                    Ok([b"\x89PNG\r\n".as_slice(), &id.to_le_bytes()].concat())
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, limited).await.unwrap() });
        let add = |ids, wait: &str| {
            let mut db = app.db.lock().unwrap();
            for p in posts(ids, &format!("{base}/{wait}")) {
                db.upsert_post(&p, SOURCE, 0, false).unwrap();
            }
        };
        add(101..=104, "1");
        let started = Instant::now();
        let r = download_pending(&app, &settings, &Cancel::default()).await;
        assert_eq!(r.unwrap(), (4, 0));
        assert!(started.elapsed() >= Duration::from_secs(1));
        assert_eq!(asked.load(Ordering::SeqCst), 6);
        // too long: left to the next sync, untouched
        add(105..=109, "1000");
        let r = download_pending(&app, &settings, &Cancel::default()).await;
        assert_eq!(r.unwrap(), (0, 0));
        assert!(asked.load(Ordering::SeqCst) <= 8, "the rest is not asked for");
        assert_eq!(app.db.lock().unwrap().pending_count().unwrap(), 5);

        // requests: one taken back before its start, then a whole cancelled run
        app.request_sync();
        app.cancel_sync();
        assert!(app.begin_sync(true).is_none());
        assert!(!app.status().sync_cancelling);
        app.request_sync();
        let cancel = app.begin_sync(true).unwrap();
        app.cancel_sync();
        assert!(app.status().sync_cancelling);
        run(&app, "manual", None, &cancel).await;
        let st = app.status();
        assert!(!st.sync_cancelling && st.phase == SyncPhase::Idle && st.last_sync.is_none());
        let db = app.db.lock().unwrap();
        assert_eq!(db.recent_runs(1).unwrap()[0].message.as_deref(), Some(SyncRun::CANCELLED));
        assert!(db.last_finished_run().unwrap().is_none());
        drop(db);
        // too late: nothing is left behind
        app.cancel_sync();
        app.cancel_sorting();
        assert!(!app.status().sync_cancelling && !app.status().sorting_cancelling);
        // the next scheduled one is not affected
        assert!(!app.begin_sync(false).unwrap().is_cancelled());

        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }
}
