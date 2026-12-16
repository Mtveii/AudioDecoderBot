use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Скользящее окно rate limit — 60 секунд. Порт `bot.py:305`.
const WINDOW: Duration = Duration::from_secs(60);

/// Периодическая чистка карты — каждые 100 проверок. Порт `bot.py:307-313`.
const CLEANUP_EVERY: u64 = 100;

/// Sliding-window rate limit. Порт `_is_rate_limited` (`bot.py:301`).
///
/// Хранит для каждого пользователя отметки времени запросов за последние 60 секунд.
#[derive(Debug)]
pub struct RateLimiter {
    entries: Mutex<HashMap<i64, Vec<f64>>>,
    checks: Mutex<u64>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimiter {
    pub fn new() -> Self {
        RateLimiter {
            entries: Mutex::new(HashMap::new()),
            checks: Mutex::new(0),
        }
    }

    /// Проверяет и регистрирует запрос пользователя.
    ///
    /// Возвращает `true`, если лимит превышен — тогда запрос **не** учитывается.
    /// `limit` — максимум запросов в окне; `None` означает «без ограничения».
    pub fn is_rate_limited(&self, user_id: i64, limit: Option<i64>) -> bool {
        let Some(limit) = limit.map(|value| value.max(1)) else {
            return false;
        };

        let now = Instant::now().elapsed().as_secs_f64();
        self.maybe_cleanup(now);

        let Ok(mut entries) = self.entries.lock() else {
            return false;
        };
        let timestamps = entries.entry(user_id).or_default();
        timestamps.retain(|timestamp| now - *timestamp < WINDOW.as_secs_f64());

        if timestamps.len() as i64 >= limit {
            return true;
        }
        timestamps.push(now);
        false
    }

    /// Чистит устаревшие записи раз в 100 проверок. Порт `bot.py:307-313`.
    fn maybe_cleanup(&self, now: f64) {
        let Ok(mut checks) = self.checks.lock() else {
            return;
        };
        *checks += 1;
        if *checks % CLEANUP_EVERY != 0 {
            return;
        }

        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        entries.retain(|_, timestamps| {
            timestamps.retain(|timestamp| now - *timestamp < WINDOW.as_secs_f64());
            !timestamps.is_empty()
        });
    }

    /// Количество активных пользователей в окне — для диагностики.
    pub fn tracked_users(&self) -> usize {
        self.entries
            .lock()
            .map(|entries| entries.len())
            .unwrap_or(0)
    }
}

/// Порт `_user_rate_limit` (`bot.py:325`).
///
/// `unlimited` → `None` (без ограничения), `boosted` → 20, `standard` → `RATE_LIMIT_PER_MIN`.
pub fn user_rate_limit(tier: &str, rate_limit_per_min: i64) -> Option<i64> {
    match tier {
        "unlimited" => None,
        "boosted" => Some(20),
        _ => Some(rate_limit_per_min),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_is_enforced_within_window() {
        let limiter = RateLimiter::new();
        assert!(!limiter.is_rate_limited(1, Some(3)));
        assert!(!limiter.is_rate_limited(1, Some(3)));
        assert!(!limiter.is_rate_limited(1, Some(3)));
        assert!(limiter.is_rate_limited(1, Some(3)));
    }

    #[test]
    fn users_are_limited_independently() {
        let limiter = RateLimiter::new();
        assert!(!limiter.is_rate_limited(1, Some(1)));
        assert!(limiter.is_rate_limited(1, Some(1)));
        assert!(!limiter.is_rate_limited(2, Some(1)));
    }

    #[test]
    fn unlimited_tier_never_limited() {
        let limiter = RateLimiter::new();
        for _ in 0..100 {
            assert!(!limiter.is_rate_limited(1, None));
        }
    }

    #[test]
    fn tiers_map_to_expected_limits() {
        assert_eq!(user_rate_limit("unlimited", 10), None);
        assert_eq!(user_rate_limit("boosted", 10), Some(20));
        assert_eq!(user_rate_limit("standard", 10), Some(10));
    }
}
