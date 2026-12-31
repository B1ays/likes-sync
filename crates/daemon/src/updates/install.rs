//! Gets a new version ready: downloads the package, checks its signature, unpacks it next
//! to the program and tries whether it starts. [`super::swap`] puts it in place.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use likes_core::instance::SingleInstance;
use likes_core::model::{SyncPhase, UpdateFailure, UpdateStep, UpdateTrouble};
use likes_signature::{SIGNATURE, SUMS, is_signed, keys, sum_of};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncWriteExt as _;

use super::swap::Place;
use super::{Asset, PAGE, Release, THIS, show};
use crate::app::App;

/// Most bytes in a package, and in what is unpacked from it.
const MAX_PACKAGE: u64 = 1 << 30;
const MAX_UNPACKED: u64 = 4 << 30;
const PROGRESS: Duration = Duration::from_millis(250);

/// Whether this copy of the program can replace itself: the unpacked package or an AppImage
/// in a folder it may write to, not a build to work on the program.
pub(super) fn possible(app: &App) -> bool {
    let can = || {
        let place = Place::of_this()?;
        let own = if cfg!(windows) {
            place.program.join("licenses/Likes-Sync.txt").is_file()
                && place.exe == Path::new("likes-sync.exe")
        } else {
            crate::app_image().is_some() && !has_models()
        };
        let probe = place.program.join(".likes-sync-update-check");
        let writable = std::fs::write(&probe, "").is_ok();
        std::fs::remove_file(probe).ok();
        Some(own && writable)
    };
    !app.is_server() && !keys().is_empty() && can() == Some(true)
}

/// The models are inside this AppImage: the one from the release page has none.
fn has_models() -> bool {
    let dir = likes_core::paths::bundled_dir().and_then(|d| std::fs::read_dir(d).ok());
    dir.is_some_and(|mut d| d.any(|e| e.is_ok_and(|e| e.path().is_dir())))
}

/// The package of a version that installs itself.
fn package_name(version: &str) -> String {
    if cfg!(windows) {
        format!("LikesSync-{version}-win-x64.zip")
    } else {
        format!("LikesSync-{version}-x86_64.AppImage")
    }
}

/// The files of a release that installing it takes.
pub(super) struct Files<'a> {
    package: &'a Asset,
    sums: &'a Asset,
    signature: &'a Asset,
}

impl Release {
    pub(super) fn files(&self) -> Option<Files<'_>> {
        let name = package_name(self.number());
        let find = |name: &str| {
            self.assets.iter().find(|a| a.name == name && !a.browser_download_url.is_empty())
        };
        Some(Files { package: find(&name)?, sums: find(SUMS)?, signature: find(SIGNATURE)? })
    }
}

type Step<T> = std::result::Result<T, (UpdateTrouble, anyhow::Error)>;

fn because<T>(why: UpdateTrouble, result: Result<T>) -> Step<T> {
    result.map_err(|e| (why, e))
}

/// Installs the newest version. Ends with the program stopping, or with the reason why not.
pub(crate) async fn run(app: Arc<App>) {
    let Ok(_one) = app.updates.installing.try_lock() else { return };
    if !possible(&app) {
        return;
    }
    let release = {
        let mut kept = app.updates.kept.lock().unwrap();
        kept.failure = None;
        kept.save();
        kept.between(THIS, None).first().map(|r| (*r).clone())
    };
    let Some(release) = release.filter(|r| r.files().is_some()) else { return };
    // a wish to cancel left from the last time
    let _ = futures::FutureExt::now_or_never(app.updates.cancel.notified());
    let done = install(&app, &release).await;
    std::fs::remove_dir_all(download_dir().unwrap_or_default()).ok();
    match done {
        // the program is stopping
        Ok(true) => {}
        Ok(false) => {
            clean();
            show(&app, |s| s.step = None);
        }
        Err((why, e)) => {
            tracing::error!("update to {}: {e:#}", release.number());
            clean();
            {
                let mut kept = app.updates.kept.lock().unwrap();
                kept.failure = Some(UpdateFailure { version: release.number().into(), why });
                kept.save();
            }
            show(&app, |s| s.step = None);
        }
    }
}

fn clean() {
    if let Some(place) = Place::of_this() {
        std::fs::remove_dir_all(place.work).ok();
    }
}

fn download_dir() -> Result<PathBuf> {
    Ok(likes_core::paths::data_dir()?.join("update"))
}

/// False when it was cancelled.
async fn install(app: &Arc<App>, release: &Release) -> Step<bool> {
    let package = tokio::select! {
        got = download(app, release) => got?,
        _ = app.updates.cancel.notified() => return Ok(false),
    };
    show(app, |s| s.step = Some(UpdateStep::Preparing));
    let version = release.number().to_string();
    let ready = tokio::task::spawn_blocking(move || prepare(&package, &version)).await;
    because(UpdateTrouble::Files, ready.context("unpacking").flatten())?;
    show(app, |s| s.step = Some(UpdateStep::Waiting));
    let quiet = tokio::select! {
        quiet = quiet(app) => quiet,
        _ = app.updates.cancel.notified() => return Ok(false),
    };
    show(app, |s| s.step = Some(UpdateStep::Restarting));
    if let Err(e) = hand_over() {
        app.resort_running.store(false, Ordering::SeqCst);
        return Err((UpdateTrouble::Files, e));
    }
    // nothing starts any more: the lock goes away with the process
    std::mem::forget(quiet);
    app.quit_all();
    Ok(true)
}

/// Downloads the package and checks it. The answer is the file.
async fn download(app: &App, release: &Release) -> Step<PathBuf> {
    let files = release.files().context("no package");
    let files = because(UpdateTrouble::Download, files)?;
    let total = files.package.size;
    show(app, |s| s.step = Some(UpdateStep::Downloading { done: 0, total }));
    let sums = because(UpdateTrouble::Download, small(files.sums).await)?;
    let signature = because(UpdateTrouble::Download, small(files.signature).await)?;
    // before a byte of the package
    let expected = because(UpdateTrouble::Signature, expected(&sums, &signature, files.package))?;
    let got = because(UpdateTrouble::Download, large(app, files.package).await);
    let (file, sum) = got?;
    if sum != expected {
        let e = anyhow::anyhow!("the package has checksum {sum}, the list {expected}");
        return Err((UpdateTrouble::Signature, e));
    }
    Ok(file)
}

fn expected(sums: &[u8], signature: &[u8], package: &Asset) -> Result<String> {
    ensure!(is_signed(sums, std::str::from_utf8(signature)?, &keys()), "wrong signature");
    let sum = sum_of(std::str::from_utf8(sums)?, &package.name).context("not in the list")?;
    Ok(sum.to_ascii_lowercase())
}

async fn get(asset: &Asset) -> Result<reqwest::Response> {
    let url = &asset.browser_download_url;
    let own = url.strip_prefix(PAGE).is_some_and(|rest| rest.starts_with("/download/"));
    ensure!(own || std::env::var_os(super::ENV_RELEASES).is_some(), "a strange address: {url}");
    let http = reqwest::Client::builder()
        .user_agent("likes-sync")
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()?;
    Ok(http.get(url).send().await?.error_for_status()?)
}

async fn small(asset: &Asset) -> Result<Vec<u8>> {
    let mut answer = get(asset).await?;
    let mut all = Vec::new();
    while let Some(chunk) = answer.chunk().await? {
        ensure!(all.len() + chunk.len() <= 1 << 20, "{} is too long", asset.name);
        all.extend_from_slice(&chunk);
    }
    Ok(all)
}

async fn large(app: &App, asset: &Asset) -> Result<(PathBuf, String)> {
    let dir = download_dir()?;
    tokio::fs::create_dir_all(&dir).await?;
    let path = dir.join("package");
    let mut file = tokio::fs::File::create(&path).await?;
    let mut answer = get(asset).await?;
    let total = asset.size;
    let (mut done, mut hash, mut shown) = (0u64, Sha256::new(), tokio::time::Instant::now());
    while let Some(chunk) = answer.chunk().await? {
        done += chunk.len() as u64;
        ensure!(done <= MAX_PACKAGE, "the package is too large");
        hash.update(&chunk);
        file.write_all(&chunk).await?;
        if shown.elapsed() > PROGRESS {
            shown = tokio::time::Instant::now();
            show(app, |s| s.step = Some(UpdateStep::Downloading { done, total }));
        }
    }
    file.flush().await?;
    Ok((path, hash.finalize().iter().map(|b| format!("{b:02x}")).collect()))
}

/// Puts what is in the package next to the program and sees that it runs here.
fn prepare(package: &Path, version: &str) -> Result<()> {
    let place = Place::of_this().context("no folder")?;
    if place.work.exists() {
        std::fs::remove_dir_all(&place.work).context("the last update is still there")?;
    }
    let new = place.new_files();
    let program = new.join(&place.exe);
    if cfg!(windows) {
        unpack(std::fs::File::open(package)?, &new)?;
        ensure!(program.is_file(), "no program in the package");
    } else {
        std::fs::create_dir_all(&new)?;
        std::fs::copy(package, &program)?;
        // to be started by the same users
        let rights = std::fs::metadata(place.program.join(&place.exe))?.permissions();
        std::fs::set_permissions(&program, rights)?;
        std::fs::File::open(&program)?.sync_all()?;
    }
    let said = answer(&program, Duration::from_secs(60))?;
    ensure!(said.trim().ends_with(&format!(" {version}")), "it says {said:?}");
    std::fs::copy(place.program.join(&place.exe), place.work.join(&place.exe))?;
    place.plan(version)
}

/// What the program prints for --version.
fn answer(exe: &Path, limit: Duration) -> Result<String> {
    let mut child = std::process::Command::new(exe)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .context("it does not start")?;
    let start = std::time::Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() > limit {
            child.kill().ok();
            bail!("no answer to --version");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut said = String::new();
    child.stdout.take().context("no output")?.take(1000).read_to_string(&mut said)?;
    Ok(said)
}

/// The path of an entry without the folder everything in the package is in. None for that
/// folder itself; an error for a path that leads anywhere else.
fn inside(name: &str) -> Result<Option<PathBuf>> {
    // archives made by Windows PowerShell have backslashes
    let name = name.replace('\\', "/");
    let mut parts = name.trim_end_matches('/').split('/');
    let ok = |p: &&str| !p.is_empty() && *p != "." && *p != ".." && !p.contains(':');
    ensure!(parts.clone().all(|p| ok(&p)), "a strange path in the package: {name}");
    parts.next();
    let path: PathBuf = parts.collect();
    Ok((!path.as_os_str().is_empty()).then_some(path))
}

fn unpack(package: impl std::io::Read + std::io::Seek, to: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(package)?;
    let mut left = MAX_UNPACKED;
    std::fs::create_dir_all(to)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name()?.into_owned();
        let Some(path) = inside(&name)? else { continue };
        let path = to.join(path);
        if name.ends_with(['/', '\\']) {
            std::fs::create_dir_all(path)?;
            continue;
        }
        std::fs::create_dir_all(path.parent().context("no folder")?)?;
        let mut file = std::fs::File::create_new(&path)?;
        let written = std::io::copy(&mut (&mut entry).take(left + 1), &mut file)?;
        left = left.checked_sub(written).context("the package is too large")?;
        file.sync_all()?;
    }
    Ok(())
}

/// Waits until the program does nothing that a restart would cut short, and keeps syncs and
/// sorting from starting.
async fn quiet(app: &App) -> tokio::sync::MutexGuard<'_, ()> {
    loop {
        let running = app.syncing.lock().await;
        // nobody would go on with these after the restart
        let wanted =
            app.resort_all.load(Ordering::SeqCst) || app.placing.load(Ordering::SeqCst) > 0;
        let signing_in = app.login_running.lock().unwrap().is_some();
        let s = app.status();
        let busy = s.phase != SyncPhase::Idle
            || s.moving.is_some()
            || s.adding.is_some()
            || s.components.as_ref().is_some_and(|c| c.download.is_some())
            || signing_in
            || wanted;
        if !busy && !app.resort_running.swap(true, Ordering::SeqCst) {
            return running;
        }
        // the analysis of new files goes on by itself after the restart
        if !busy && s.sorting_cancellable && !s.sorting_cancelling {
            app.cancel_sorting();
        }
        drop(running);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Starts the copy of this program that waits for this one to stop and does the rest.
fn hand_over() -> Result<()> {
    crate::let_go_of_image();
    let place = Place::of_this().context("no folder")?;
    let mut command = std::process::Command::new(place.work.join(&place.exe));
    command.arg("--finish-update").arg("--after").arg(std::process::id().to_string());
    // the window holds this while it is open; it closes with the program
    if SingleInstance::acquire("likes-sync-ui").is_none() {
        command.arg("--window");
    }
    command.current_dir(&place.program).spawn().context("the helper does not start")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write as _};

    use zip::write::SimpleFileOptions;

    use super::*;

    fn pack(files: &[(&str, &str)]) -> Cursor<Vec<u8>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    }

    #[test]
    fn a_package_is_unpacked_without_its_folder() {
        let to = std::env::temp_dir().join(format!("likes-unpack-test-{}", std::process::id()));
        std::fs::remove_dir_all(&to).ok();
        unpack(pack(&[("App-1/a.exe", "a"), ("App-1\\web\\b.js", "b")]), &to).unwrap();
        assert_eq!(std::fs::read_to_string(to.join("a.exe")).unwrap(), "a");
        assert_eq!(std::fs::read_to_string(to.join("web").join("b.js")).unwrap(), "b");
        std::fs::remove_dir_all(&to).unwrap();
        for wrong in ["App/../../x", "/x", "C:/x", "App/c:x", "App//x", "App\\..\\x"] {
            assert!(unpack(pack(&[(wrong, "x")]), &to).is_err(), "{wrong}");
        }
        std::fs::remove_dir_all(&to).ok();
    }

    #[test]
    fn a_release_needs_the_signature() {
        let asset = |name: &str| Asset {
            name: name.into(),
            size: 1,
            browser_download_url: "https://example.com".into(),
        };
        let mut r = Release {
            tag_name: "v0.4.0".into(),
            assets: vec![asset(&package_name("0.4.0")), asset(SUMS)],
            ..Default::default()
        };
        assert!(r.files().is_none());
        r.assets.push(asset(SIGNATURE));
        assert!(r.files().is_some());
        r.tag_name = "v0.4.1".into();
        assert!(r.files().is_none(), "the package of another version");
    }
}
