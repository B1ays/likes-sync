//! Downloaded files that wait for their analysis. Downloads are often faster than the
//! models, so the files wait on the disk; what a stopped sync leaves here is not
//! downloaded again.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use likes_core::db::PendingMedia;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::cancel::Cancel;

/// Downloads go on until this much waits, in KB.
const ROOM: usize = 1 << 20;

pub(crate) struct Incoming {
    dir: PathBuf,
    room: Arc<Semaphore>,
}

/// A downloaded file. It stays on the disk until it is removed.
pub(crate) struct Arrived {
    pub media: PendingMedia,
    pub path: PathBuf,
    _room: OwnedSemaphorePermit,
}

impl Incoming {
    /// Files of media no longer in the queue, and unfinished ones, are deleted.
    pub fn open(dir: PathBuf, pending: &[PendingMedia]) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let wanted: HashSet<String> = pending.iter().map(|m| m.id.to_string()).collect();
        for f in std::fs::read_dir(&dir)? {
            let f = f?;
            if !f.file_name().to_str().is_some_and(|name| wanted.contains(name))
                && let Err(e) = std::fs::remove_file(f.path())
            {
                // another program may hold it; the next sync tries again
                tracing::warn!("{} not removed: {e}", f.path().display());
            }
        }
        Ok(Self { dir, room: Arc::new(Semaphore::new(ROOM)) })
    }

    fn path(&self, m: &PendingMedia) -> PathBuf {
        self.dir.join(m.id.to_string())
    }

    /// Bytes of the file an earlier sync has left.
    pub async fn left_over(&self, m: &PendingMedia) -> Option<u64> {
        tokio::fs::metadata(self.path(m)).await.ok().map(|f| f.len())
    }

    /// Waits for room; None when cancelled meanwhile. `bytes`: None when the file is here.
    pub async fn put(
        &self,
        media: PendingMedia,
        size: u64,
        bytes: Option<&[u8]>,
        cancel: &Cancel,
    ) -> Result<Option<Arrived>> {
        let kb = (size as usize >> 10).clamp(1, ROOM) as u32;
        let Some(room) = cancel.unless(self.room.clone().acquire_many_owned(kb)).await else {
            return Ok(None);
        };
        let path = self.path(&media);
        if let Some(bytes) = bytes {
            let part = path.with_extension("part");
            tokio::fs::write(&part, bytes).await?;
            tokio::fs::rename(&part, &path).await?;
        }
        Ok(Some(Arrived { media, path, _room: room? }))
    }
}

pub(crate) async fn remove(path: &Path) {
    if let Err(e) = tokio::fs::remove_file(path).await {
        tracing::warn!("remove {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leftover_that_stays_does_not_stop_the_downloads() {
        let dir = std::env::temp_dir().join(format!("likes-incoming-{}", std::process::id()));
        // a folder is not removed as a file
        std::fs::create_dir_all(dir.join("held")).unwrap();
        std::fs::write(dir.join("7.part"), "x").unwrap();
        Incoming::open(dir.clone(), &[]).unwrap();
        assert!(dir.join("held").exists() && !dir.join("7.part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
