use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Default login rate limit: 10 failed attempts per 15-minute window.
pub const DEFAULT_LOGIN_MAX_ATTEMPTS: u32 = 10;
pub const DEFAULT_LOGIN_WINDOW_MS: u64 = 15 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitDecision {
    Allowed,
    Denied { retry_after_seconds: u64 },
}

impl LimitDecision {
    pub fn is_allowed(self) -> bool {
        matches!(self, Self::Allowed)
    }
}

#[derive(Debug, Clone, Copy)]
struct Hit {
    count: u32,
    reset_at: u64,
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Counts failed attempts per key within a window, matching `server/src/util/rateLimit.ts`.
/// Only failures count — succeeding resets the key's counter.
pub struct AttemptLimiter {
    max: u32,
    window_ms: u64,
    hits: Mutex<HashMap<String, Hit>>,
}

impl AttemptLimiter {
    pub fn new(max: u32, window_ms: u64) -> Self {
        Self {
            max,
            window_ms,
            hits: Mutex::new(HashMap::new()),
        }
    }

    /// Standard login limiter: 10 failures per 15 minutes.
    pub fn login_default() -> Self {
        Self::new(DEFAULT_LOGIN_MAX_ATTEMPTS, DEFAULT_LOGIN_WINDOW_MS)
    }

    /// Whether `key` may attempt again now, and how long to wait if not.
    pub fn check(&self, key: &str) -> LimitDecision {
        self.check_at(key, now_millis())
    }

    /// Deterministic variant of [`check`](Self::check) for testing.
    pub fn check_at(&self, key: &str, now_ms: u64) -> LimitDecision {
        let mut hits = self.hits.lock().expect("attempt limiter mutex poisoned");
        prune(&mut hits, now_ms);
        match hits.get(key) {
            Some(hit) if hit.count >= self.max => LimitDecision::Denied {
                retry_after_seconds: (hit.reset_at.saturating_sub(now_ms)).div_ceil(1000),
            },
            _ => LimitDecision::Allowed,
        }
    }

    /// Record a failure now, starting a fresh window if the previous one has expired.
    pub fn fail(&self, key: &str) {
        self.fail_at(key, now_millis());
    }

    /// Deterministic variant of [`fail`](Self::fail) for testing.
    pub fn fail_at(&self, key: &str, now_ms: u64) {
        let mut hits = self.hits.lock().expect("attempt limiter mutex poisoned");
        prune(&mut hits, now_ms);
        if let Some(hit) = hits.get_mut(key) {
            hit.count = hit.count.saturating_add(1);
        } else {
            hits.insert(
                key.to_string(),
                Hit {
                    count: 1,
                    reset_at: now_ms.saturating_add(self.window_ms),
                },
            );
        }
    }

    /// Forget `key`'s failures, called after a successful attempt.
    pub fn succeed(&self, key: &str) {
        let mut hits = self.hits.lock().expect("attempt limiter mutex poisoned");
        hits.remove(key);
    }

    /// Number of currently tracked keys (for diagnostics/tests).
    pub fn tracked_keys(&self) -> usize {
        self.hits
            .lock()
            .expect("attempt limiter mutex poisoned")
            .len()
    }
}

fn prune(hits: &mut HashMap<String, Hit>, now_ms: u64) {
    hits.retain(|_, hit| hit.reset_at > now_ms);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_up_to_max_then_denies_with_retry_after() {
        let limiter = AttemptLimiter::login_default();
        let t0 = 1_000_000;

        for i in 0..10 {
            assert_eq!(
                limiter.check_at("1.2.3.4", t0 + i * 100),
                LimitDecision::Allowed
            );
            limiter.fail_at("1.2.3.4", t0 + i * 100);
        }

        // At t0 + 1500ms, window ends at t0 + 900_000ms -> remaining = 898_500ms -> ceil = 899s
        assert_eq!(
            limiter.check_at("1.2.3.4", t0 + 1500),
            LimitDecision::Denied {
                retry_after_seconds: 899
            }
        );

        // Other IPs are unaffected
        assert_eq!(
            limiter.check_at("5.6.7.8", t0 + 1500),
            LimitDecision::Allowed
        );
    }

    #[test]
    fn succeed_resets_failures() {
        let limiter = AttemptLimiter::new(3, 60_000);
        let t0 = 50_000;

        for _ in 0..3 {
            limiter.fail_at("10.0.0.1", t0);
        }
        assert!(!limiter.check_at("10.0.0.1", t0 + 1).is_allowed());

        limiter.succeed("10.0.0.1");
        assert_eq!(limiter.check_at("10.0.0.1", t0 + 1), LimitDecision::Allowed);
        assert_eq!(limiter.tracked_keys(), 0);
    }

    #[test]
    fn expired_window_prunes_and_resets() {
        let limiter = AttemptLimiter::new(2, 10_000);
        let t0 = 1_000;

        limiter.fail_at("a", t0);
        limiter.fail_at("a", t0 + 100);
        limiter.fail_at("b", t0);
        assert!(!limiter.check_at("a", t0 + 9_999).is_allowed());

        // Exactly at reset_at -> pruned
        assert_eq!(limiter.check_at("a", t0 + 10_000), LimitDecision::Allowed);
        assert_eq!(limiter.tracked_keys(), 0);
    }
}
