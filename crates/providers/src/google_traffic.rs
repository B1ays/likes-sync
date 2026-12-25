//! Separate bounded Google Photos metadata and image request budgets.
//! Both share one provider-wide circuit breaker and persistent cooldown.
use crate::{ProviderError, Result};
use std::{
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Duration,
};
use tokio::time::Instant;

const METADATA_GAP: Duration = Duration::from_millis(500);
const IMAGE_GAP: Duration = Duration::from_millis(125);

#[derive(Debug, Clone, Copy)]
pub(crate) enum RequestClass {
    Metadata,
    Image,
}

impl RequestClass {
    fn gap(self) -> Duration {
        match self {
            Self::Metadata => METADATA_GAP,
            Self::Image => IMAGE_GAP,
        }
    }
}
const MAX_BACKOFF: u64 = 3600;

struct State {
    next_metadata: Instant,
    next_image: Instant,
    paused_until: Option<Instant>,
    strikes: u32,
    epoch: u64,
}

pub(crate) struct Traffic {
    state: Mutex<State>,
    pause_file: Option<PathBuf>,
}

impl Traffic {
    fn new(pause_file: Option<PathBuf>) -> Self {
        let now = Instant::now();
        let paused_until = pause_file
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|value| value.trim().parse::<i64>().ok())
            .and_then(|until| {
                let ms = until.saturating_sub(chrono::Utc::now().timestamp_millis());
                (ms > 0).then(|| Duration::from_millis(ms as u64))
            })
            .and_then(|wait| now.checked_add(wait));
        Self {
            state: Mutex::new(State {
                next_metadata: now,
                next_image: now,
                paused_until,
                strikes: u32::from(paused_until.is_some()),
                epoch: 0,
            }),
            pause_file,
        }
    }

    pub(crate) fn remaining(&self) -> Option<Duration> {
        self.state
            .lock()
            .unwrap()
            .paused_until
            .and_then(|until| until.checked_duration_since(Instant::now()))
            .filter(|wait| !wait.is_zero())
    }

    /// Only actual request starts consume a slot; no burst or token accumulation.
    /// A cooldown supersedes already-waiting work and returns without sending.
    pub(crate) async fn admit(&self, class: RequestClass) -> Result<u64> {
        loop {
            let next = {
                let mut s = self.state.lock().unwrap();
                let now = Instant::now();
                if let Some(wait) = s
                    .paused_until
                    .and_then(|until| until.checked_duration_since(now))
                    .filter(|d| !d.is_zero())
                {
                    return Err(ProviderError::RateLimited(wait));
                }
                let epoch = s.epoch;
                let slot = match class {
                    RequestClass::Metadata => &mut s.next_metadata,
                    RequestClass::Image => &mut s.next_image,
                };
                if now >= *slot {
                    *slot = now + class.gap();
                    return Ok(epoch);
                }
                *slot
            };
            tokio::time::sleep_until(next).await;
        }
    }

    pub(crate) fn success(&self, epoch: u64) {
        let mut s = self.state.lock().unwrap();
        // A successful older in-flight response must not clear a newer pause.
        if s.epoch == epoch && s.paused_until.is_none_or(|until| until <= Instant::now()) {
            s.strikes = 0;
        }
    }

    /// Respect Retry-After (including long delays) and coalesce concurrent overload
    /// responses so one burst does not multiply the exponential backoff eight times.
    pub(crate) fn reject(&self, retry_after: Option<Duration>, minimum: Duration) -> Duration {
        let mut s = self.state.lock().unwrap();
        let now = Instant::now();
        let current = s.paused_until.filter(|until| *until > now);
        if current.is_none() {
            s.strikes = s.strikes.saturating_add(1);
            s.epoch = s.epoch.wrapping_add(1);
        }
        let delay =
            Duration::from_secs((60u64 << s.strikes.saturating_sub(1).min(6)).min(MAX_BACKOFF))
                .max(minimum);
        // An existing cooldown is extended only by a real longer server instruction.
        let requested = match (current, retry_after) {
            (Some(until), None) => until,
            (old, specified) => {
                let wait = specified.unwrap_or_default().max(delay);
                let deadline =
                    now.checked_add(wait).unwrap_or(now + Duration::from_secs(365 * 86400));
                old.map_or(deadline, |until| until.max(deadline))
            }
        };
        s.paused_until = Some(requested);
        let remaining = requested.saturating_duration_since(now);
        if current != Some(requested)
            && let Some(path) = &self.pause_file
        {
            let until = chrono::Utc::now()
                .timestamp_millis()
                .saturating_add(remaining.as_millis().min(i64::MAX as u128) as i64);
            let tmp = path.with_extension("tmp");
            // Non-secret timestamp only. Keep the pause across application restarts.
            if let Err(e) =
                std::fs::write(&tmp, until.to_string()).and_then(|_| std::fs::rename(&tmp, path))
            {
                tracing::warn!("Google Photos: could not persist request cooldown: {e}");
            }
        }
        remaining
    }
}

pub(crate) fn shared() -> &'static Traffic {
    static TRAFFIC: OnceLock<Traffic> = OnceLock::new();
    TRAFFIC.get_or_init(|| {
        Traffic::new(
            likes_core::paths::data_dir().ok().map(|dir| dir.join("google-photos-cooldown.txt")),
        )
    })
}

/// HTTP Retry-After supports both delta-seconds and an RFC HTTP date.
pub(crate) fn retry_after(value: &str, now: chrono::DateTime<chrono::Utc>) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let when = chrono::DateTime::parse_from_rfc2822(value).ok()?.with_timezone(&chrono::Utc);
    Some((when - now).to_std().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn concurrent_callers_are_spaced_and_cooldown_blocks_waiters() {
        let limiter = Traffic::new(None);
        let start = Instant::now();
        let (a, b, c) = tokio::join!(
            async {
                limiter.admit(RequestClass::Metadata).await.unwrap();
                start.elapsed()
            },
            async {
                limiter.admit(RequestClass::Metadata).await.unwrap();
                start.elapsed()
            },
            async {
                limiter.admit(RequestClass::Metadata).await.unwrap();
                start.elapsed()
            },
        );
        let mut starts = [a, b, c];
        starts.sort();
        assert_eq!(starts, [Duration::ZERO, METADATA_GAP, METADATA_GAP * 2]);
        let old = limiter.admit(RequestClass::Metadata).await.unwrap();
        assert_eq!(limiter.reject(None, Duration::ZERO), Duration::from_secs(60));
        limiter.success(old);
        assert!(matches!(
            limiter.admit(RequestClass::Metadata).await,
            Err(ProviderError::RateLimited(_))
        ));
        assert_eq!(limiter.reject(None, Duration::ZERO), Duration::from_secs(60));
        tokio::time::advance(Duration::from_secs(60)).await;
        limiter.admit(RequestClass::Metadata).await.unwrap();
        assert_eq!(limiter.reject(None, Duration::ZERO), Duration::from_secs(120));
        assert_eq!(
            limiter.reject(Some(Duration::from_secs(7200)), Duration::ZERO),
            Duration::from_secs(7200)
        );
        tokio::time::advance(Duration::from_secs(7200)).await;
        let epoch = limiter.admit(RequestClass::Metadata).await.unwrap();
        limiter.success(epoch);
        assert_eq!(limiter.reject(None, Duration::ZERO), Duration::from_secs(60));
    }

    #[tokio::test(start_paused = true)]
    async fn eight_workers_cannot_burst_and_queued_work_cannot_escape_a_pause() {
        let limiter = std::sync::Arc::new(Traffic::new(None));
        let start = Instant::now();
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let limiter = limiter.clone();
            tasks.spawn(async move {
                limiter.admit(RequestClass::Image).await.unwrap();
                start.elapsed()
            });
        }
        let mut starts = Vec::new();
        while let Some(result) = tasks.join_next().await {
            starts.push(result.unwrap());
        }
        starts.sort();
        assert_eq!(starts, (0..8).map(|i| IMAGE_GAP * i).collect::<Vec<_>>());
        let next = {
            let limiter = limiter.clone();
            tokio::spawn(async move { limiter.admit(RequestClass::Image).await })
        };
        tokio::task::yield_now().await;
        limiter.reject(None, Duration::ZERO);
        tokio::time::advance(IMAGE_GAP).await;
        assert!(matches!(next.await.unwrap(), Err(ProviderError::RateLimited(_))));
    }

    #[tokio::test(start_paused = true)]
    async fn separate_clocks_share_the_same_overload_pause() {
        let t = Traffic::new(None);
        let start = Instant::now();
        let (metadata, images) = tokio::join!(
            async {
                let mut times = Vec::new();
                for _ in 0..3 {
                    t.admit(RequestClass::Metadata).await.unwrap();
                    times.push(start.elapsed());
                }
                times
            },
            async {
                let mut times = Vec::new();
                for _ in 0..8 {
                    t.admit(RequestClass::Image).await.unwrap();
                    times.push(start.elapsed());
                }
                times
            },
        );
        assert_eq!(metadata, [Duration::ZERO, METADATA_GAP, METADATA_GAP * 2]);
        assert_eq!(images, (0..8).map(|i| IMAGE_GAP * i).collect::<Vec<_>>());
        t.reject(Some(Duration::from_secs(120)), Duration::ZERO);
        assert!(matches!(
            t.admit(RequestClass::Metadata).await,
            Err(ProviderError::RateLimited(_))
        ));
        assert!(matches!(t.admit(RequestClass::Image).await, Err(ProviderError::RateLimited(_))));
    }

    #[test]
    fn parse_retry_after_and_preserve_long_server_delays() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-25T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(retry_after("7200", now), Some(Duration::from_secs(7200)));
        assert_eq!(
            retry_after("Fri, 25 Dec 2026 12:00:00 GMT", now),
            Some(Duration::from_secs(7200))
        );
        assert_eq!(retry_after("bad", now), None);
    }

    #[tokio::test(start_paused = true)]
    async fn cooldown_survives_recreating_traffic_state() {
        let file =
            std::env::temp_dir().join(format!("likes-google-rate-test-{}.txt", std::process::id()));
        let limiter = Traffic::new(Some(file.clone()));
        limiter.reject(Some(Duration::from_secs(7200)), Duration::ZERO);
        let second = Traffic::new(Some(file.clone()));
        assert!(second.remaining().is_some_and(|d| d > Duration::from_secs(7190)));
        assert!(matches!(
            second.admit(RequestClass::Image).await,
            Err(ProviderError::RateLimited(_))
        ));
        std::fs::remove_file(file).ok();
    }
}
