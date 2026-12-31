//! Looks for new versions of the program on GitHub and remembers what it has found.

mod install;
mod swap;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Utc};
use likes_core::i18n::{self, Lang};
use likes_core::model::{NewRelease, ReleaseNotes, UpdateFailure, UpdateStatus, UpdateWay};
use likes_core::updates::{PAGE, notes, version};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::app::App;

pub(crate) use install::run as install;
pub use swap::finish;

const RELEASES: &str = "https://api.github.com/repos/B1ays/likes-sync/releases?per_page=30";
/// Another address to ask, for tests.
const ENV_RELEASES: &str = "LIKES_SYNC_RELEASES_URL";
/// Most bytes in the answer.
const MAX_ANSWER: usize = 4 << 20;
/// After a failure, and how long the clock of the computer is trusted without a look:
/// it may have been asleep.
const RETRY: Duration = Duration::from_secs(3600);
const THIS: &str = env!("CARGO_PKG_VERSION");

/// A release as GitHub describes it; kept in the same form.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Release {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    published_at: Option<DateTime<Utc>>,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Asset {
    name: String,
    size: u64,
    browser_download_url: String,
}

/// updates.json in the data folder.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    checked_at: Option<DateTime<Utc>>,
    releases: Vec<Release>,
    /// The message about this version is put away.
    hidden: Option<String>,
    /// The version whose installation is no news to the user.
    seen: Option<String>,
    /// Why the last update did not work out.
    failure: Option<UpdateFailure>,
}

#[derive(Default)]
pub(crate) struct Updates {
    kept: Mutex<Kept>,
    checking: tokio::sync::Mutex<()>,
    /// How this copy is updated when a release has all it takes.
    way: OnceLock<UpdateWay>,
    installing: tokio::sync::Mutex<()>,
    pub(crate) cancel: Notify,
    /// The settings have changed.
    pub(crate) wake: Notify,
}

fn file() -> Result<PathBuf> {
    Ok(likes_core::paths::data_dir()?.join("updates.json"))
}

impl Kept {
    fn load() -> Self {
        let read = || serde_json::from_slice(&std::fs::read(file().ok()?).ok()?).ok();
        read().unwrap_or_default()
    }

    /// Losing it costs one more look at GitHub: not worth stopping anything.
    fn save(&self) {
        let write = || -> Result<()> {
            let file = file()?;
            let part = file.with_extension("part");
            std::fs::write(&part, serde_json::to_vec(self)?)?;
            Ok(std::fs::rename(part, file)?)
        };
        if let Err(e) = write() {
            tracing::warn!("updates.json: {e:#}");
        }
    }

    /// Published versions after `from` up to `to`, the newest first.
    fn between(&self, from: &str, to: Option<&str>) -> Vec<&Release> {
        let (from, to) = (version(from), to.and_then(version));
        let mut found: Vec<_> = self
            .releases
            .iter()
            .filter(|r| !r.draft && !r.prerelease)
            .filter_map(|r| Some((version(&r.tag_name)?, r)))
            .filter(|(v, _)| Some(*v) > from && to.is_none_or(|to| *v <= to))
            .collect();
        found.sort_by_key(|(v, _)| std::cmp::Reverse(*v));
        found.into_iter().map(|(_, r)| r).collect()
    }

    /// The program was updated since the user last put the message away.
    fn updated(&self, this: &str) -> bool {
        self.seen.as_deref().is_some_and(|seen| version(seen) < version(this))
    }

    /// Fills in what follows from the releases; the rest of the status stays.
    fn describe(&self, this: &str, way: UpdateWay, status: &mut UpdateStatus) {
        let newest = self.between(this, None).into_iter().next();
        status.checked_at = self.checked_at;
        status.way = match way {
            // without a signature it can only be downloaded by hand
            UpdateWay::Install if newest.is_none_or(|r| r.files().is_none()) => UpdateWay::Download,
            way => way,
        };
        status.release = newest.map(|r| r.describe(package_end(way)));
        status.failure = self.failure.clone().filter(|f| version(&f.version) > version(this));
        status.hidden = newest.is_some_and(|r| self.hidden.as_deref() == Some(r.number()));
        status.updated = self.updated(this);
    }

    fn notes(&self, this: &str, lang: Lang) -> Vec<ReleaseNotes> {
        let mut list = self.between(this, None);
        if list.is_empty()
            && let Some(seen) = self.seen.as_deref().filter(|_| self.updated(this))
        {
            list = self.between(seen, Some(this));
        }
        list.into_iter()
            .map(|r| ReleaseNotes {
                version: r.number().into(),
                published: r.published_at,
                text: notes(r.body.as_deref().unwrap_or_default(), lang),
            })
            .collect()
    }

    fn hide(&mut self, this: &str) {
        self.failure = None;
        match self.between(this, None).first().map(|r| r.number().to_string()) {
            Some(newest) => self.hidden = Some(newest),
            None => self.seen = Some(this.into()),
        }
    }
}

impl Release {
    fn number(&self) -> &str {
        self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name)
    }

    fn describe(&self, package: &str) -> NewRelease {
        // the answer may come from anywhere the address leads: only pages of the program
        let own = self.html_url.strip_prefix(PAGE).is_some_and(|rest| rest.starts_with('/'));
        NewRelease {
            version: self.number().into(),
            published: self.published_at,
            size: self.assets.iter().find(|a| a.name.ends_with(package)).map(|a| a.size),
            url: if own { self.html_url.clone() } else { PAGE.into() },
        }
    }
}

/// How the name of the package for this copy of the program ends.
fn package_end(way: UpdateWay) -> &'static str {
    if cfg!(windows) {
        "-win-x64.zip"
    } else if way == UpdateWay::Package {
        "_amd64.deb"
    } else if crate::app_image().is_some() {
        "-x86_64.AppImage"
    } else {
        "-linux-x64.tar.gz"
    }
}

fn way(app: &App) -> UpdateWay {
    if install::possible(app) {
        UpdateWay::Install
    } else if cfg!(windows) {
        UpdateWay::Download
    } else if ["/.dockerenv", "/run/.containerenv"].iter().any(|f| std::path::Path::new(f).exists())
    {
        UpdateWay::Image
    } else if from_deb() {
        UpdateWay::Package
    } else {
        UpdateWay::Download
    }
}

/// The archive may be unpacked to the same folder, so the folder alone says little.
fn from_deb() -> bool {
    std::env::current_exe().is_ok_and(|e| e.starts_with("/opt/likes-sync"))
        && std::path::Path::new("/var/lib/dpkg/info/likes-sync.list").exists()
}

fn show(app: &App, change: impl FnOnce(&mut UpdateStatus)) {
    let kept = app.updates.kept.lock().unwrap().clone();
    app.update_status(|s| {
        change(&mut s.updates);
        kept.describe(THIS, app.updates.way.get().copied().unwrap_or_default(), &mut s.updates);
    });
}

async fn fetch() -> Result<Vec<Release>> {
    let url = std::env::var(ENV_RELEASES);
    let http = reqwest::Client::builder()
        .user_agent("likes-sync")
        .timeout(Duration::from_secs(30))
        .build()?;
    let mut answer = http
        .get(url.as_deref().unwrap_or(RELEASES))
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?;
    let mut all = Vec::new();
    while let Some(chunk) = answer.chunk().await? {
        anyhow::ensure!(all.len() + chunk.len() <= MAX_ANSWER, "the answer is too long");
        all.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&all)?)
}

/// Asks GitHub now, unless that is being done already.
pub(crate) async fn check(app: &App) {
    let Ok(_one) = app.updates.checking.try_lock() else { return };
    show(app, |s| s.checking = true);
    let found = fetch().await;
    let failed = found.is_err();
    match found {
        Ok(releases) => {
            let mut kept = app.updates.kept.lock().unwrap();
            kept.releases = releases;
            kept.checked_at = Some(Utc::now());
            kept.save();
        }
        Err(e) => tracing::warn!("new versions: {e:#}"),
    }
    show(app, |s| (s.checking, s.failed) = (false, failed));
}

pub(crate) fn release_notes(app: &App) -> Vec<ReleaseNotes> {
    app.updates.kept.lock().unwrap().notes(THIS, i18n::current())
}

pub(crate) fn hide(app: &App) {
    {
        let mut kept = app.updates.kept.lock().unwrap();
        kept.hide(THIS);
        kept.save();
    }
    show(app, |_| {});
}

/// How long to wait for the next look, the last one being at `checked`. A clock that was
/// set back does not put it off.
fn wait(checked: Option<DateTime<Utc>>, now: DateTime<Utc>, every_hours: u32) -> Duration {
    let every = chrono::Duration::hours(every_hours.into());
    let next = checked.filter(|at| *at <= now).map_or(now, |at| at + every);
    (next - now).to_std().unwrap_or_default()
}

/// Looks for new versions as often as the settings say.
pub(crate) async fn watch(app: Arc<App>) {
    {
        let mut kept = app.updates.kept.lock().unwrap();
        *kept = Kept::load();
        // the first start of a version that keeps this, or an older version than before
        if kept.seen.as_deref().is_none_or(|seen| version(seen) > version(THIS)) {
            kept.seen = Some(THIS.into());
            kept.save();
        }
    }
    let _ = app.updates.way.set(way(&app));
    show(&app, |_| {});
    tokio::spawn(swap::settle());
    // the start has enough to do
    tokio::time::sleep(Duration::from_secs(20)).await;
    loop {
        let settings = app.settings();
        let checked = app.updates.kept.lock().unwrap().checked_at;
        let mut pause = RETRY;
        if settings.updates.check && !settings.onboarding {
            let left = wait(checked, Utc::now(), settings.updates.every_hours);
            if left.is_zero() {
                check(&app).await;
            } else {
                pause = pause.min(left);
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(pause) => {}
            _ = app.updates.wake.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            html_url: format!("{PAGE}/tag/{tag}"),
            body: Some(format!("About {tag}")),
            assets: vec![
                Asset { name: "LikesSync-win-x64.zip".into(), size: 7, ..Default::default() },
                Asset { name: "LikesSync-linux-x64.tar.gz".into(), size: 7, ..Default::default() },
            ],
            ..Default::default()
        }
    }

    fn kept(tags: &[&str]) -> Kept {
        Kept { releases: tags.iter().map(|t| release(t)).collect(), ..Default::default() }
    }

    fn status(k: &Kept, this: &str) -> UpdateStatus {
        let mut s = UpdateStatus::default();
        k.describe(this, UpdateWay::Download, &mut s);
        s
    }

    #[test]
    fn the_newest_published_version_is_offered() {
        let mut k = kept(&["v0.3.0", "v0.10.0", "v0.4.0", "nightly", "v0.11.0", "v0.12.0"]);
        k.releases[4].draft = true;
        k.releases[5].prerelease = true;
        let found = status(&k, "0.3.0").release.unwrap();
        assert_eq!((found.version.as_str(), found.size), ("0.10.0", Some(7)));
        assert_eq!(found.url, format!("{PAGE}/tag/v0.10.0"));
        let notes = k.notes("0.3.0", Lang::En);
        let versions: Vec<_> = notes.iter().map(|n| n.version.as_str()).collect();
        assert_eq!(versions, ["0.10.0", "0.4.0"]);
        assert_eq!(notes[1].text, "About v0.4.0");
        // the newest already, or one that is not out yet
        for this in ["0.10.0", "1.0.0"] {
            assert_eq!(status(&k, this), UpdateStatus::default());
        }
        k.releases[1].html_url = format!("{PAGE}.example.com/x");
        assert_eq!(status(&k, "0.3.0").release.unwrap().url, PAGE);
    }

    #[test]
    fn a_message_put_away_comes_back_with_the_next_version() {
        let mut k = kept(&["v0.4.0"]);
        assert!(!status(&k, "0.3.0").hidden);
        k.hide("0.3.0");
        assert!(status(&k, "0.3.0").hidden);
        k.releases.push(release("v0.5.0"));
        assert!(!status(&k, "0.3.0").hidden);
    }

    #[test]
    fn an_update_is_told_once() {
        let mut k = kept(&["v0.3.0", "v0.4.0", "v0.5.0"]);
        k.seen = Some("0.3.0".into());
        assert!(status(&k, "0.5.0").updated);
        let versions: Vec<_> = k.notes("0.5.0", Lang::En).into_iter().map(|n| n.version).collect();
        assert_eq!(versions, ["0.5.0", "0.4.0"]);
        k.hide("0.5.0");
        assert!(!status(&k, "0.5.0").updated && k.notes("0.5.0", Lang::En).is_empty());
    }

    #[test]
    fn looks_as_often_as_asked() {
        let now = Utc::now();
        let ago = |hours| Some(now - chrono::Duration::hours(hours));
        assert!(wait(None, now, 72).is_zero());
        assert!(wait(ago(13), now, 12).is_zero());
        assert_eq!(wait(ago(23), now, 24), Duration::from_secs(3600));
        assert!(wait(ago(-5), now, 168).is_zero(), "the clock was set back");
    }
}
