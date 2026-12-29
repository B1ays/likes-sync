//! What the main bar of the overview counts, and about how long it has left.

use std::collections::VecDeque;
use std::time::Duration;

use likes_core::model::{DaemonStatus, SyncPhase};
use web_time::Instant;

/// The speed is measured over about this much of the latest progress.
const WINDOW: Duration = Duration::from_secs(60);
/// Before these there is too little to go by.
const MIN_SPAN: Duration = Duration::from_secs(5);
const MIN_ITEMS: u64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Work {
    Downloading,
    Classifying,
    Analysis,
    Reading,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counted {
    pub work: Work,
    pub done: u64,
    pub total: u64,
}

/// The sync comes first, then a pass over stored files, then the reading of text.
pub(crate) fn counted(s: &DaemonStatus) -> Option<Counted> {
    let (work, done, total) = match s.phase {
        SyncPhase::Fetching => return None,
        SyncPhase::Downloading => (Work::Downloading, s.progress_done, s.progress_total),
        SyncPhase::Classifying => (Work::Classifying, s.progress_done, s.progress_total),
        SyncPhase::Idle if s.sorting_total > 0 => (Work::Analysis, s.sorting_done, s.sorting_total),
        SyncPhase::Idle if s.reading_total > 0 => (Work::Reading, s.reading_done, s.reading_total),
        SyncPhase::Idle => return None,
    };
    Some(Counted { work, done, total })
}

#[derive(Default)]
pub(crate) struct Eta {
    of: Option<(Work, u64)>,
    /// When the count of finished items changed, and what it became.
    samples: VecDeque<(Instant, u64)>,
}

impl Eta {
    pub fn observe(&mut self, status: &DaemonStatus, now: Instant) {
        let stopping = |work| match work {
            Work::Downloading | Work::Classifying => status.sync_cancelling,
            Work::Analysis => status.sorting_cancelling,
            Work::Reading => false,
        };
        let Some(c) = counted(status).filter(|c| !stopping(c.work)) else {
            *self = Self::default();
            return;
        };
        let last = self.samples.back().map(|&(_, done)| done);
        if self.of != Some((c.work, c.total)) || last.is_some_and(|done| c.done < done) {
            self.samples.clear();
            self.of = Some((c.work, c.total));
        } else if last == Some(c.done) {
            return;
        }
        self.samples.push_back((now, c.done));
        // one sample older than the window stays to measure from
        while self.samples.len() > 2 && now.duration_since(self.samples[1].0) >= WINDOW {
            self.samples.pop_front();
        }
    }

    pub fn left(&self, now: Instant) -> Option<Duration> {
        let (_, total) = self.of?;
        let (&(start, first), &(_, done)) = (self.samples.front()?, self.samples.back()?);
        let (span, items) = (now.duration_since(start), done - first);
        if span < MIN_SPAN || items < MIN_ITEMS || done >= total {
            return None;
        }
        Some(span.mul_f64((total - done) as f64 / items as f64))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn status(phase: SyncPhase, done: u64) -> DaemonStatus {
        let mut s: DaemonStatus = serde_json::from_value(serde_json::json!({
            "version": "0", "phase": "idle", "current_source": null,
            "progress_done": 0, "progress_total": 0, "last_sync": null, "next_sync": null,
            "classifier_ready": true, "classifier_message": null
        }))
        .unwrap();
        s.phase = phase;
        (s.progress_done, s.progress_total) = (done, 100);
        s
    }

    #[test]
    fn counts_the_sync_before_the_passes() {
        let mut s = status(SyncPhase::Idle, 0);
        assert_eq!(counted(&s), None);
        (s.reading_done, s.reading_total) = (1, 9);
        assert_eq!(counted(&s).unwrap().work, Work::Reading);
        (s.sorting_done, s.sorting_total) = (2, 8);
        assert_eq!(counted(&s).unwrap().work, Work::Analysis);
        s.phase = SyncPhase::Downloading;
        assert_eq!(counted(&s).unwrap().work, Work::Downloading);
        s.phase = SyncPhase::Fetching;
        assert_eq!(counted(&s), None);
    }

    #[test]
    fn estimates_from_the_latest_speed() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut eta = Eta::default();
        eta.observe(&status(SyncPhase::Downloading, 0), at(0));
        eta.observe(&status(SyncPhase::Downloading, 2), at(4));
        assert_eq!(eta.left(at(4)), None);
        eta.observe(&status(SyncPhase::Downloading, 10), at(20));
        assert_eq!(eta.left(at(20)), Some(Duration::from_secs(180)));
        // ten times slower: the old speed leaves the window
        eta.observe(&status(SyncPhase::Downloading, 14), at(100));
        eta.observe(&status(SyncPhase::Downloading, 20), at(160));
        assert_eq!(eta.left(at(160)), Some(Duration::from_secs(800)));

        let mut stopping = status(SyncPhase::Downloading, 21);
        stopping.sync_cancelling = true;
        eta.observe(&stopping, at(170));
        assert_eq!(eta.left(at(170)), None);
    }
}
