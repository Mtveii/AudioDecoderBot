use std::sync::Arc;

use std::collections::HashMap;

use tokio::sync::{Mutex, Semaphore};

use crate::ai::ChatMessage;
use crate::cache::CacheStore;
use crate::config::Config;
use crate::db::Db;
use crate::error::AppError;
use crate::pacing::Pacer;
use crate::prefs::Prefs;
use crate::rate_limit::RateLimiter;

/// Общее состояние бота, доступное всем хендлерам.
#[derive(Clone)]
pub struct BotState {
    pub config: Arc<Config>,
    pub prefs: Arc<Prefs>,
    pub db: Option<Arc<Db>>,
    pub cache: Arc<CacheStore>,
    pub rate_limiter: Arc<RateLimiter>,
    pub pacer: Arc<Pacer>,
    /// Ограничитель параллельных транскрибаций. Порт `transcribe_semaphore` (`bot.py:88`).
    pub transcribe_semaphore: Arc<Semaphore>,
    /// HTTP-клиент для STT/LLM-провайдеров.
    pub http: reqwest::Client,
    /// Ожидание ввода суммы доната: chat_id → user_id.
    pub donate_state: Arc<Mutex<HashMap<i64, i64>>>,
    /// Счётчик активных запросов — для админ-панели.
    pub active_requests: Arc<Mutex<i64>>,
    /// Последние 50 времён ответа (секунды). Порт `_response_times` (`bot.py:1167`).
    pub response_times: Arc<Mutex<std::collections::VecDeque<f64>>>,
    /// Количество ошибок за сессию. Порт `_request_errors` (`bot.py:1168`).
    pub request_errors: Arc<Mutex<i64>>,
    /// Время последнего запроса. Порт `_last_request_at` (`bot.py:1169`).
    pub last_request_at: Arc<Mutex<Option<chrono::DateTime<chrono::Utc>>>>,
}

impl BotState {
    pub async fn mark_request_failed(&self) {
        *self.request_errors.lock().await += 1;
    }

    pub fn new(
        config: Arc<Config>,
        prefs: Arc<Prefs>,
        db: Option<Arc<Db>>,
    ) -> Result<Self, AppError> {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(600))
            .connect_timeout(std::time::Duration::from_secs(5))
            .build()?;
        let transcribe_concurrency = config.transcribe_concurrency;
        Ok(BotState {
            config,
            prefs,
            db,
            cache: Arc::new(CacheStore::new()),
            rate_limiter: Arc::new(RateLimiter::new()),
            pacer: Arc::new(Pacer::new()),
            transcribe_semaphore: Arc::new(Semaphore::new(transcribe_concurrency)),
            http,
            donate_state: Arc::new(Mutex::new(HashMap::new())),
            active_requests: Arc::new(Mutex::new(0)),
            response_times: Arc::new(Mutex::new(std::collections::VecDeque::with_capacity(50))),
            request_errors: Arc::new(Mutex::new(0)),
            last_request_at: Arc::new(Mutex::new(None)),
        })
    }

    /// Тир-лимит пользователя. Порт `_user_rate_limit` (`bot.py:325`).
    pub async fn user_rate_limit(&self, user_id: i64) -> Option<i64> {
        let tier = match &self.db {
            Some(db) => db.get_user_limit_tier(user_id).await,
            None => "standard".to_string(),
        };
        crate::rate_limit::user_rate_limit(&tier, self.config.rate_limit_per_min)
    }

    /// Проверка блокировки пользователя. Порт `stats.is_blocked` (`bot.py:474`).
    pub async fn is_blocked(&self, user_id: i64) -> bool {
        match &self.db {
            Some(db) => db.is_blocked(user_id).await,
            None => false,
        }
    }

    /// Формирует сообщения для чата. Порт `chat_with_fallback` (`stt.py:90`).
    pub async fn chat(
        &self,
        messages: &[ChatMessage],
        temperature: f64,
        max_tokens: i64,
        model: Option<&str>,
    ) -> Result<crate::ai::ChatResult, AppError> {
        let request = crate::ai::ChatRequest {
            messages,
            temperature,
            max_tokens,
            model,
            reasoning_effort: None,
        };
        crate::ai::chat_with_fallback(&self.config, &self.http, &request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[tokio::test]
    async fn rate_limit_falls_back_to_standard_without_db() {
        let config = Arc::new(Config::from_env());
        let prefs = Arc::new(Prefs::new(config.user_prefs_path.clone()));
        let state = BotState::new(config, prefs, None).unwrap();
        assert_eq!(
            state.user_rate_limit(1).await,
            Some(state.config.rate_limit_per_min)
        );
    }

    #[tokio::test]
    async fn blocked_check_is_false_without_db() {
        let config = Arc::new(Config::from_env());
        let prefs = Arc::new(Prefs::new(config.user_prefs_path.clone()));
        let state = BotState::new(config, prefs, None).unwrap();
        assert!(!state.is_blocked(1).await);
    }
}
