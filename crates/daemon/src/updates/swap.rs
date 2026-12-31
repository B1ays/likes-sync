//! Puts a new version in place of the old one, and the old one back when the new one does
//! not start. Done by a copy of the old program in the folder `.update` next to it: the
//! program itself has to be stopped, and code that is known to work decides.
//!
//! `.update` holds `new` (what is unpacked), `old` (what was replaced), `plan.json` while
//! a replacement is not finished, and `started`, which the new version writes.
//!
//! An AppImage is the same with a single file, which keeps its name: menus and the
//! autostart lead to it.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use likes_core::db::Db;
use likes_core::instance::SingleInstance;
use likes_core::model::{UpdateFailure, UpdateTrouble};
use serde::{Deserialize, Serialize};

use super::{Kept, THIS};

/// Held by the helper while it works.
const HELPER: &str = "likes-sync-update";
/// Of these folders a package has only some files: models that were put there stay.
const SHARED: &str = "components";
/// The first start may have a large database to change.
const START: Duration = Duration::from_secs(15 * 60);
/// A program that ends with an error this soon after its start does not work.
const WATCH: Duration = Duration::from_secs(20);

/// The folder of the program, the file that is started, and the folder for the update.
pub(super) struct Place {
    pub(super) program: PathBuf,
    pub(super) exe: PathBuf,
    pub(super) work: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Plan {
    version: String,
    /// The version that is replaced.
    from: String,
    /// What is replaced, from the folder of the program; the program itself is the last.
    files: Vec<PathBuf>,
}

impl Place {
    fn at(program: &Path, exe: &Path) -> Self {
        let work = match exe.extension() {
            Some(e) if e == "exe" => ".update".into(),
            // there may be anything next to an AppImage
            _ => format!(".{}.update", exe.display()),
        };
        Self { program: program.into(), exe: exe.into(), work: program.join(work) }
    }

    pub(super) fn of_this() -> Option<Self> {
        let file = match crate::app_image() {
            Some(image) => image.canonicalize().ok()?,
            None => std::env::current_exe().ok()?,
        };
        Some(Self::at(file.parent()?, Path::new(file.file_name()?)))
    }

    pub(super) fn new_files(&self) -> PathBuf {
        self.work.join("new")
    }

    fn plan_file(&self) -> PathBuf {
        self.work.join("plan.json")
    }

    /// Writes down what is going to be replaced.
    pub(super) fn plan(&self, version: &str) -> Result<()> {
        let new = self.new_files();
        let names = |dir: &Path| -> Result<Vec<PathBuf>> {
            std::fs::read_dir(dir)?.map(|e| Ok(e?.file_name().into())).collect()
        };
        let mut files = Vec::new();
        for name in names(&new)? {
            if name == Path::new(SHARED) {
                files.extend(names(&new.join(&name))?.into_iter().map(|n| name.join(n)));
            } else {
                files.push(name);
            }
        }
        files.sort_by_key(|f| *f == self.exe);
        ensure!(files.last() == Some(&self.exe), "no program");
        let plan = Plan { version: version.into(), from: THIS.into(), files };
        std::fs::write(self.plan_file(), serde_json::to_vec(&plan)?)?;
        on_disk(&self.plan_file())
    }

    fn read_plan(&self) -> Result<Plan> {
        Ok(serde_json::from_slice(&std::fs::read(self.plan_file())?)?)
    }

    fn paths(&self, file: &Path) -> [PathBuf; 3] {
        [self.program.join(file), self.work.join("old").join(file), self.new_files().join(file)]
    }

    fn put_in_place(&self, plan: &Plan) -> Result<()> {
        for file in &plan.files {
            let [here, old, new] = self.paths(file);
            for path in [&here, &old] {
                std::fs::create_dir_all(path.parent().context("no folder")?)?;
            }
            if *file == self.exe {
                // replaced in one step: there is a program to start at any moment
                std::fs::copy(&here, &old)?;
                on_disk(&old)?;
            } else if here.exists() {
                rename(&here, &old)?;
            }
            rename(&new, &here)?;
        }
        Ok(())
    }

    /// Puts everything back. Can be repeated from any point it was cut short at: a file is
    /// in place of the old one only while it is missing among the new ones.
    fn undo(&self, plan: &Plan) -> Result<()> {
        for file in &plan.files {
            let [here, old, new] = self.paths(file);
            if !new.exists() && here.exists() {
                rename(&here, &new)?;
            }
            if old.exists() && !here.exists() {
                rename(&old, &here)?;
            }
        }
        std::fs::remove_file(self.plan_file())?;
        Ok(())
    }
}

/// Waits until a file is written for good: the power may fail any moment.
pub(super) fn on_disk(file: &Path) -> Result<()> {
    Ok(std::fs::File::options().write(true).open(file)?.sync_all()?)
}

/// A file that was in use a moment ago may still be held, by an antivirus too.
fn rename(from: &Path, to: &Path) -> Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(_) if tries < 40 => tries += 1,
            Err(e) => return Err(e).with_context(|| format!("move {}", from.display())),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Waits until nobody holds `name`, and takes it.
fn take(name: &str, limit: Duration) -> Option<SingleInstance> {
    let start = Instant::now();
    loop {
        let got = SingleInstance::acquire(name);
        if got.is_some() || start.elapsed() > limit {
            return got;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `likes-sync --finish-update`, the helper. `window`: it was open and has to open again.
pub fn finish(window: bool) -> i32 {
    let _log = crate::init_logging(Some("update.log")).ok().flatten();
    let Some(_only) = SingleInstance::acquire(HELPER) else { return 0 };
    crate::wait_for_previous();
    match replace(window) {
        Ok(()) => 0,
        Err(e) => {
            tracing::error!("{e:#}");
            1
        }
    }
}

fn replace(window: bool) -> Result<()> {
    // this copy is in the folder for the update already
    let helper = Place::of_this().context("no folder")?;
    let place = Place::at(helper.program.parent().context("no folder")?, &helper.exe);
    let plan = place.read_plan()?;
    let stopped = take("likes-sync-daemon", Duration::from_secs(60));
    let stopped = stopped.context("the program has not stopped")?;
    drop(take("likes-sync-ui", Duration::from_secs(10)));
    tracing::info!("replacing {THIS} with {}", plan.version);
    let why = match place.put_in_place(&plan) {
        Ok(()) => {
            drop(stopped);
            match start_new(&place, &plan, window) {
                Ok(()) => {
                    tracing::info!("{} works", plan.version);
                    return Ok(());
                }
                Err(e) => {
                    tracing::error!("{} does not work: {e:#}", plan.version);
                    UpdateTrouble::Start
                }
            }
        }
        Err(e) => {
            tracing::error!("cannot replace: {e:#}");
            UpdateTrouble::Files
        }
    };
    let undone = place.undo(&plan);
    if let Err(e) = likes_core::paths::db_file().and_then(|f| Db::go_back(&f)) {
        tracing::error!("the database: {e:#}");
    }
    let mut kept = Kept::load();
    kept.failure = Some(UpdateFailure { version: plan.version, why });
    kept.save();
    // whatever could be put back
    start(&place, &["--background"])?;
    if window {
        start(&place, &[])?;
    }
    undone
}

fn start(place: &Place, args: &[&str]) -> Result<Child> {
    crate::let_go_of_image();
    let mut command = Command::new(place.program.join(&place.exe));
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.args(args).current_dir(&place.program).spawn().context("start the program")
}

fn stop(mut child: Child) {
    // an AppImage that cannot be mounted unpacks itself and runs the program as a child
    #[cfg(unix)]
    if let Ok(Some(group)) = i32::try_from(child.id()).map(rustix::process::Pid::from_raw) {
        rustix::process::kill_process_group(group, rustix::process::Signal::KILL).ok();
    }
    child.kill().ok();
    child.wait().ok();
}

/// Starts the new version and waits until it says that it works.
fn start_new(place: &Place, plan: &Plan, window: bool) -> Result<()> {
    let mut service = start(place, &["--background"])?;
    let mut shown = None;
    let begun = Instant::now();
    let mut works = None;
    let result = loop {
        // the end without an error is fine once it has worked: the user quit it
        match (service.try_wait()?, works) {
            (Some(code), Some(_)) if code.success() => break Ok(()),
            (Some(code), _) => break Err(anyhow::anyhow!("it ended with {code}")),
            (None, Some(since)) if Instant::now() - since > WATCH => break Ok(()),
            (None, None) if begun.elapsed() > START => break Err(anyhow::anyhow!("no answer")),
            _ => {}
        }
        if works.is_none() && has_started(place, &plan.version) {
            works = Some(Instant::now());
            if window {
                shown = start(place, &[]).ok();
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if result.is_err() {
        [Some(service), shown].into_iter().flatten().for_each(stop);
    }
    result
}

fn has_started(place: &Place, version: &str) -> bool {
    std::fs::read_to_string(place.work.join("started")).is_ok_and(|v| v == version)
}

/// At the start of the program: tells the helper that this version works, then removes what
/// is left of the update. One that was cut short, by a power failure say, is undone, unless
/// yet another version was put here by hand.
pub(super) async fn settle() {
    let Some(place) = Place::of_this().filter(|p| p.work.is_dir()) else { return };
    if let Err(e) = std::fs::write(place.work.join("started"), THIS) {
        tracing::error!("update: {e}");
    }
    while SingleInstance::acquire(HELPER).is_none() {
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    if let Ok(plan) = place.read_plan()
        && plan.from == THIS
    {
        tracing::warn!("the update to {} was cut short", plan.version);
        if let Err(e) = place.undo(&plan) {
            // what is in the folder may still be needed
            tracing::error!("update: {e:#}");
            return;
        }
    }
    if let Err(e) = std::fs::remove_dir_all(&place.work) {
        tracing::warn!("{}: {e}", place.work.display());
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const EXE: &str = "likes-sync.exe";

    fn files(dir: &Path) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let name = entry.file_name().into_string().unwrap();
            if name.starts_with('.') && name.ends_with("update") {
                continue;
            }
            if entry.path().is_dir() {
                found.extend(
                    files(&entry.path()).into_iter().map(|(k, v)| (format!("{name}/{k}"), v)),
                );
            } else {
                found.insert(name, std::fs::read_to_string(entry.path()).unwrap());
            }
        }
        found
    }

    fn fill(dir: &Path, files: &[(&str, &str)]) {
        for (name, text) in files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    fn place(name: &str) -> (Place, Plan) {
        let dir = std::env::temp_dir().join(format!("likes-swap-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let place = Place::at(&dir, Path::new(EXE));
        fill(
            &dir,
            &[
                (EXE, "old"),
                ("web/gone.js", "old"),
                ("web/app.js", "old"),
                ("components/folders.bin", "old"),
                ("components/model/big.onnx", "model"),
                ("notes.txt", "of the user"),
            ],
        );
        fill(
            &place.new_files(),
            &[
                (EXE, "new"),
                ("web/app.js", "new"),
                ("components/folders.bin", "new"),
                ("components/more.bin", "new"),
                ("licenses/a.txt", "new"),
            ],
        );
        place.plan("9.9.9").unwrap();
        let plan = place.read_plan().unwrap();
        (place, plan)
    }

    #[test]
    fn the_new_version_replaces_only_its_own_files() {
        let (place, plan) = place("new");
        place.put_in_place(&plan).unwrap();
        let expected = [
            ("components/folders.bin", "new"),
            ("components/model/big.onnx", "model"),
            ("components/more.bin", "new"),
            ("licenses/a.txt", "new"),
            (EXE, "new"),
            ("notes.txt", "of the user"),
            ("web/app.js", "new"),
        ];
        assert_eq!(files(&place.program), expected.map(|(k, v)| (k.into(), v.into())).into());
        std::fs::remove_dir_all(&place.program).unwrap();
    }

    #[test]
    fn everything_comes_back_from_any_point() {
        let (before, plan) = place("undo");
        let start = files(&before.program);
        std::fs::remove_dir_all(&before.program).unwrap();
        for done in 0..=plan.files.len() {
            let (place, plan) = place("undo");
            let part = Plan {
                version: String::new(),
                from: String::new(),
                files: plan.files[..done].to_vec(),
            };
            place.put_in_place(&part).unwrap();
            place.undo(&plan).unwrap();
            assert_eq!(files(&place.program), start, "after {done} files");
            // once more, as after a power failure
            place.plan("9.9.9").unwrap();
            place.undo(&plan).unwrap();
            assert_eq!(files(&place.program), start, "again after {done} files");
            std::fs::remove_dir_all(&place.program).unwrap();
        }
    }

    #[test]
    fn an_app_image_is_replaced_alone() {
        let dir = std::env::temp_dir().join(format!("likes-swap-image-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let place = Place::at(&dir, Path::new("Likes Sync"));
        assert_eq!(place.work, dir.join(".Likes Sync.update"));
        fill(&dir, &[("Likes Sync", "old"), ("components/a.txt", "of the user")]);
        let start = files(&dir);
        fill(&place.new_files(), &[("Likes Sync", "new")]);
        place.plan("9.9.9").unwrap();
        let plan = place.read_plan().unwrap();
        place.put_in_place(&plan).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("Likes Sync")).unwrap(), "new");
        place.undo(&plan).unwrap();
        assert_eq!(files(&dir), start);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
