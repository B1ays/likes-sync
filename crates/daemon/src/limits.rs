//! Services that asked to slow down while their files were being downloaded.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use likes_core::model::Platform;
use tokio::time::Instant;

/// A longer wait is left to the next sync.
pub(crate) const LONGEST_WAIT: Duration = Duration::from_secs(900);
/// Pauses in a row, without a file between them, before the service is left alone.
const GIVE_UP: u32 = 5;

/// The pauses of one run.
#[derive(Default)]
pub(crate) struct Limits(Mutex<HashMap<Platform, Limit>>);

struct Limit {
    until: Instant,
    in_a_row: u32,
    over: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Asked {
    /// A pause began.
    Pause,
    /// Nothing more from this service in this run.
    Over,
    /// Known already: another file was on its way.
    Again,
}

impl Limits {
    pub fn asked(&self, p: Platform, wait: Duration) -> Asked {
        let now = Instant::now();
        let mut all = self.0.lock().unwrap();
        let l = all.entry(p).or_insert(Limit { until: now, in_a_row: 0, over: false });
        if l.over {
            return Asked::Again;
        }
        let new = l.until <= now;
        l.until = l.until.max(now + wait);
        l.in_a_row += u32::from(new);
        l.over = wait > LONGEST_WAIT || l.in_a_row >= GIVE_UP;
        match (l.over, new) {
            (true, _) => Asked::Over,
            (_, true) => Asked::Pause,
            _ => Asked::Again,
        }
    }

    /// A file came.
    pub fn answered(&self, p: Platform) {
        if let Some(l) = self.0.lock().unwrap().get_mut(&p) {
            l.in_a_row = 0;
        }
    }

    /// How long the service is not to be asked; None when not again in this run.
    pub fn pause(&self, p: Platform) -> Option<Duration> {
        match self.0.lock().unwrap().get(&p) {
            Some(l) if l.over => None,
            Some(l) => Some(l.until.saturating_duration_since(Instant::now())),
            None => Some(Duration::ZERO),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn pauses_end_and_do_not_go_on_forever() {
        let (l, p, secs) = (Limits::default(), Platform::REDDIT, Duration::from_secs);
        assert_eq!(l.pause(p), Some(secs(0)));
        assert_eq!(l.asked(p, secs(10)), Asked::Pause);
        assert_eq!(l.asked(p, secs(30)), Asked::Again);
        assert_eq!(l.pause(p), Some(secs(30)));
        assert_eq!(l.pause(Platform::X), Some(secs(0)));
        tokio::time::advance(secs(30)).await;
        assert_eq!(l.pause(p), Some(secs(0)));
        // a file in between starts the count anew
        l.answered(p);
        for _ in 1..GIVE_UP {
            assert_eq!(l.asked(p, secs(1)), Asked::Pause);
            tokio::time::advance(secs(1)).await;
        }
        assert_eq!(l.asked(p, secs(1)), Asked::Over);
        assert_eq!(l.pause(p), None);
        assert_eq!(l.asked(p, secs(1)), Asked::Again);
        // too long to wait for
        assert_eq!(l.asked(Platform::X, LONGEST_WAIT + secs(1)), Asked::Over);
    }
}
