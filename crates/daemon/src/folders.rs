//! Whether the folders of the library are in place. A disk that does not answer can take
//! long to say so: it is asked away from the database, and nobody waits for it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use likes_core::model::StorageFolder;

use crate::app::App;

const FRESH: Duration = Duration::from_secs(15);
/// The longest a page waits for the disk.
const PATIENCE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy)]
struct Seen {
    present: bool,
    at: Instant,
    looking: bool,
}

/// What was seen last, by the folder's path.
#[derive(Clone, Default)]
pub struct Folders(Arc<Mutex<HashMap<String, Seen>>>);

impl Folders {
    /// Whether it is time to look at the folder; the caller does so then.
    fn due(&self, path: &str) -> bool {
        let mut all = self.0.lock().unwrap();
        let now = Instant::now();
        match all.get_mut(path) {
            Some(seen) if seen.looking || now - seen.at < FRESH => false,
            Some(seen) => {
                seen.looking = true;
                true
            }
            None => {
                all.insert(path.to_string(), Seen { present: true, at: now, looking: true });
                true
            }
        }
    }

    fn saw(&self, path: String, present: bool) {
        let seen = Seen { present, at: Instant::now(), looking: false };
        self.0.lock().unwrap().insert(path, seen);
    }

    fn present(&self, path: &str) -> bool {
        self.0.lock().unwrap().get(path).is_none_or(|s| s.present)
    }
}

/// Fills in which folders are in place, as far as it is known by now.
pub(crate) async fn look(app: &Arc<App>, folders: &mut [StorageFolder]) {
    let mut looks = Vec::new();
    for f in folders.iter().filter(|f| app.folders.due(&f.path)) {
        let (app, path) = (app.clone(), f.path.clone());
        looks.push(tokio::spawn(async move {
            let of = path.clone();
            let files = app.read_db(move |db| db.folder_files(&of)).await;
            let at = path.clone();
            let present = match files {
                Ok(files) => tokio::task::spawn_blocking(move || {
                    likes_core::db::folder_in_place(&at, &files)
                })
                .await
                .unwrap_or(true),
                Err(_) => true,
            };
            app.folders.saw(path, present);
        }));
    }
    let all = async {
        for look in looks {
            let _ = look.await;
        }
    };
    let _ = tokio::time::timeout(PATIENCE, all).await;
    for f in folders {
        f.present = app.folders.present(&f.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_looked_at_once_and_then_remembered() {
        let folders = Folders::default();
        assert!(folders.due("/a"));
        assert!(!folders.due("/a"), "someone is looking already");
        assert!(folders.present("/a"), "no warning before the answer");
        folders.saw("/a".into(), false);
        assert!(!folders.due("/a") && !folders.present("/a"));
        folders.0.lock().unwrap().get_mut("/a").unwrap().at -= FRESH;
        assert!(folders.due("/a"));
        assert!(!folders.present("/a"), "the last answer stands meanwhile");
    }
}
