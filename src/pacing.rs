use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Минимальный интервал между обработкой апдейтов одного пользователя.
/// Порт `_USER_UPDATE_MIN_INTERVAL_SEC` (`bot.py:96`).
pub const USER_UPDATE_MIN_INTERVAL_SEC: f64 = 0.2;

/// Периодическая чистка карты — каждые 100 проверок. Порт `bot.py:117-119`.
const CLEANUP_EVERY: u64 = 100;

/// Burst pacing — растягивает пачку апдейтов одного пользователя во времени.
/// Порт `_pace_user_updates` (`bot.py:99`).
#[derive(Debug)]
pub struct Pacer {
    next_update_at: Mutex<HashMap<i64, Instant>>,
    checks: Mutex<u64>,
}

impl Default for Pacer {
    fn default() -> Self {
        Self::new()
    }
}

impl Pacer {
    pub fn new() -> Self {
        Pacer {
            next_update_at: Mutex::new(HashMap::new()),
            checks: Mutex::new(0),
        }
    }

    /// Резервирует слот для пользователя и возвращает задержку до его обработки.
    ///
    /// Сообщения **не отбрасываются** — они растягиваются во времени,
    /// как в Python-версии.
    pub fn reserve(&self, user_id: i64) -> Duration {
        let now = Instant::now();
        self.maybe_cleanup(now);

        let Ok(mut next_update_at) = self.next_update_at.lock() else {
            return Duration::ZERO;
        };
        let scheduled_at = next_update_at
            .get(&user_id)
            .copied()
            .unwrap_or(now)
            .max(now);
        *next_update_at.entry(user_id).or_insert(scheduled_at) =
            scheduled_at + Duration::from_secs_f64(USER_UPDATE_MIN_INTERVAL_SEC);

        scheduled_at.saturating_duration_since(now)
    }

    /// Чистит записи пользователей, у которых накопился отложенный апдейт.
    fn maybe_cleanup(&self, now: Instant) {
        let Ok(mut checks) = self.checks.lock() else {
            return;
        };
        *checks += 1;
        if *checks % CLEANUP_EVERY != 0 {
            return;
        }

        let Ok(mut next_update_at) = self.next_update_at.lock() else {
            return;
        };
        next_update_at.retain(|_, at| *at > now);
    }

    /// Количество отслеживаемых пользователей — для диагностики.
    pub fn tracked_users(&self) -> usize {
        self.next_update_at
            .lock()
            .map(|entries| entries.len())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_update_is_not_delayed() {
        let pacer = Pacer::new();
        assert_eq!(pacer.reserve(1), Duration::ZERO);
    }

    #[test]
    fn burst_updates_are_spread_by_200ms() {
        let pacer = Pacer::new();
        pacer.reserve(1);
        let delay = pacer.reserve(1);
        assert!(
            delay >= Duration::from_millis(150) && delay <= Duration::from_millis(250),
            "unexpected delay {delay:?}"
        );
    }

    #[test]
    fn users_are_paced_independently() {
        let pacer = Pacer::new();
        pacer.reserve(1);
        assert_eq!(pacer.reserve(2), Duration::ZERO);
    }

    #[test]
    fn tracked_users_grows_with_activity() {
        let pacer = Pacer::new();
        pacer.reserve(1);
        pacer.reserve(2);
        assert_eq!(pacer.tracked_users(), 2);
    }
}
