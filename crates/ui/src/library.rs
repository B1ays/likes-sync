//! `likes-sync library …`: the folders that stored files are in, and pointing one at its
//! new place.

use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail};
use likes_core::{Settings, db::Db, paths, t};

/// `args`: what follows `library` on the command line. Returns the exit code.
pub fn main(args: &[String]) -> i32 {
    let done = match args {
        [command] if command == "folders" => folders(),
        [command, old, new] if command == "move" => moved(old, new),
        _ => {
            eprintln!("{}", t!(cli.library_usage));
            return 2;
        }
    };
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}", t!(cli.error, e = format_args!("{e:#}")));
            1
        }
    }
}

/// The database with the files of the storage folder kept relative to it. Not while the
/// program works: it would not learn of a change to its folders or settings.
fn open() -> Result<(Db, Settings)> {
    if likes_ipc::is_running(&paths::ipc_endpoint(), Duration::from_secs(2)) {
        bail!("{}", t!(cli.library_running));
    }
    let settings = Settings::load()?;
    let mut db = Db::open(&paths::db_file()?)?;
    db.set_homes(&settings.homes())?;
    Ok((db, settings))
}

fn folders() -> Result<()> {
    for root in open()?.0.roots()? {
        let missing = if root.present { String::new() } else { t!(cli.folder_missing).to_string() };
        println!("{:>8}  {}  {missing}", root.files, root.path);
    }
    Ok(())
}

fn moved(old: &str, new: &str) -> Result<()> {
    let (db, mut settings) = open()?;
    let new = std::path::absolute(new)?;
    let now = settings.homes();
    // new files go on to the same library
    let current = settings.folder_moved(Path::new(old), &new);
    likes_daemon::check_folders(&db, &now, &settings.clone().normalized(), None)?;
    db.move_root(old, &new, || {
        if !current {
            return Ok(());
        }
        // settings never saved before: a library with files is past the first-run steps
        settings.onboarding &= paths::config_file()?.exists();
        settings.save()
    })?;
    println!("{}", t!(cli.folder_moved, path = new.display()));
    Ok(())
}
