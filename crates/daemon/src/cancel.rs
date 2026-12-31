//! Stopping a sync or a sorting pass at the user's request.

use tokio::sync::watch;

use crate::app::App;

/// The stop signal of one run. It holds for good, so waiting for it after it was
/// given returns at once.
#[derive(Clone)]
pub struct Cancel(watch::Sender<bool>);

impl Default for Cancel {
    fn default() -> Self {
        Self(watch::Sender::new(false))
    }
}

impl Cancel {
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    /// The result of the work, or None when it was stopped halfway. Only for work that
    /// may be dropped at any point.
    pub async fn unless<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut stop = self.0.subscribe();
        tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => None,
            r = work => Some(r),
        }
    }
}

/// Status changes are made under the lock of the signal: a late stop must not leave
/// "stopping" behind a finished run.
impl App {
    /// The sync to run now with its stop signal; None when a requested one was taken back.
    pub(crate) fn begin_sync(&self, manual: bool) -> Option<Cancel> {
        let mut running = self.sync_cancel.lock().unwrap();
        let asked = self.sync_requested.swap(false, std::sync::atomic::Ordering::SeqCst);
        if manual && !asked {
            return None;
        }
        Some(running.insert(Cancel::default()).clone())
    }

    /// From here on the sync cannot be stopped. Returns whether it was.
    pub(crate) fn end_sync(&self) -> bool {
        let cancelled = self.sync_cancel.lock().unwrap().take();
        cancelled.is_some_and(|c| c.is_cancelled())
    }

    /// Stops the sync in progress, or takes back one that has not started yet.
    pub fn cancel_sync(&self) {
        match &*self.sync_cancel.lock().unwrap() {
            Some(c) => {
                c.cancel();
                self.sync_requested.store(false, std::sync::atomic::Ordering::SeqCst);
                self.update_status(|s| s.sync_cancelling = true);
            }
            None => self.sync_requested.store(false, std::sync::atomic::Ordering::SeqCst),
        }
    }

    pub(crate) fn begin_sorting(&self) -> Cancel {
        let mut running = self.sorting_cancel.lock().unwrap();
        self.update_status(|s| s.sorting_cancellable = true);
        running.insert(Cancel::default()).clone()
    }

    pub(crate) fn end_sorting(&self) {
        let mut running = self.sorting_cancel.lock().unwrap();
        *running = None;
        self.update_status(|s| {
            s.sorting_cancellable = false;
            s.sorting_cancelling = false;
        });
    }

    /// Stops the analysis of stored files after the file in progress. Passes that apply
    /// changed settings go on to the end.
    pub fn cancel_sorting(&self) {
        if let Some(c) = &*self.sorting_cancel.lock().unwrap() {
            c.cancel();
            self.update_status(|s| s.sorting_cancelling = true);
        }
    }
}
