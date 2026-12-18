use thiserror::Error;

/// Ошибки конфигурации. Тексты сообщений совпадают с Python-версией (`config.py:97`)
/// дословно — они показываются пользователю в консоль при старте.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ConfigError {
    #[error("BOT_TOKEN не задан или неверный. Создай бота в @BotFather и добавь токен в .env: BOT_TOKEN=123456:ABC...")]
    MissingBotToken,
    #[error("STT_MODE должен быть auto/api/local/groq")]
    InvalidSttMode,
    #[error("STT_MODE=api но OPENAI_API_KEY не задан")]
    MissingOpenAiKey,
    #[error("STT_MODE=groq но GROQ_API_KEY не задан")]
    MissingGroqKey,
    #[error("Лимиты хранения медиа должны быть больше нуля")]
    InvalidMediaLimits,
    #[error("EVENT_RETENTION_DAYS должен быть не меньше 1")]
    InvalidEventRetention,
    #[error("CACHE_RETENTION_DAYS должен быть не меньше 1")]
    InvalidCacheRetention,
    #[error("MAX_TRANSCRIPT_CACHE_ENTRIES должен быть не меньше 1")]
    InvalidCacheEntries,
    #[error("Лимиты размера и длительности должны быть больше нуля")]
    InvalidSizeLimits,
    #[error("Лимиты запросов должны быть больше нуля")]
    InvalidRequestLimits,
    #[error("DONATE_MIN_STARS/DONATE_MAX_STARS заданы неверно")]
    InvalidDonateStars,
}

/// Корневая ошибка приложения.
#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("ошибка базы данных: {0}")]
    Db(#[from] sqlx::Error),
    #[error("ошибка миграций: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("ошибка Telegram API: {0}")]
    Telegram(#[from] teloxide::RequestError),
    #[error("сетевая ошибка: {0}")]
    Http(#[from] reqwest::Error),
    #[error("io-ошибка: {0}")]
    Io(#[from] std::io::Error),
    #[error("ошибка сериализации: {0}")]
    Json(#[from] serde_json::Error),
    #[error("ошибка CSV: {0}")]
    Csv(#[from] csv::Error),
    #[error("ошибка STT-провайдера (HTTP {status}): {body}")]
    SttProvider { status: u16, body: String },
    #[error("{0}")]
    Runtime(String),
    #[error("{0}")]
    Other(String),
}

pub type AppResult<T> = Result<T, AppError>;

/// Обратная конвертация для хендлеров teloxide: ошибка приложения
/// превращается в сетевую ошибку Telegram-клиента.
impl From<AppError> for teloxide::RequestError {
    fn from(error: AppError) -> Self {
        teloxide::RequestError::Io(std::sync::Arc::new(std::io::Error::other(
            error.to_string(),
        )))
    }
}
