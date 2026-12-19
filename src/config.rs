use std::collections::HashSet;
use std::env;
use std::path::{Path, PathBuf};

use crate::error::ConfigError;

pub const STT_MODE_AUTO: &str = "auto";
pub const STT_MODE_API: &str = "api";
pub const STT_MODE_LOCAL: &str = "local";
pub const STT_MODE_GROQ: &str = "groq";

const VALID_STT_MODES: [&str; 4] = [STT_MODE_AUTO, STT_MODE_API, STT_MODE_LOCAL, STT_MODE_GROQ];

const DEFAULT_DONATE_STARS_PRESETS: [i64; 5] = [25, 50, 100, 250, 500];
const DEFAULT_SUPPORT_MILESTONES: [i64; 9] = [5, 7, 9, 11, 13, 15, 17, 19, 21];

/// Конфигурация бота. Полный порт `config.py` (без Python-специфичных обходов
/// Windows-путей — см. `resolve_usage_db_path`).
#[derive(Debug, Clone)]
pub struct Config {
    pub bot_token: String,
    pub openai_api_key: String,
    pub groq_api_key: String,
    pub groq_model: String,
    pub stt_mode: String,
    pub whisper_model: String,
    pub whisper_device: String,
    pub whisper_beam_size: i64,
    pub whisper_cpu_threads: i64,
    pub whisper_vad_min_silence_ms: i64,
    pub whisper_language: Option<String>,
    pub whisper_initial_prompt: Option<String>,
    pub groq_chat_model: String,
    pub mistral_api_key: String,
    pub mistral_model: String,
    pub cerebras_api_key: String,
    pub cerebras_model: String,
    pub user_prefs_path: PathBuf,
    pub media_dir: PathBuf,
    pub media_retention_days: i64,
    pub max_media_storage_mb: i64,
    pub event_retention_days: i64,
    pub cache_retention_days: i64,
    pub max_transcript_cache_entries: i64,
    pub admin_ids: HashSet<String>,
    pub usage_db_path: PathBuf,
    pub auto_proof: bool,
    pub allow_paid_chat_fallbacks: bool,
    pub allow_local_stt_fallback: bool,
    pub max_file_size_mb: i64,
    pub max_duration_sec: i64,
    pub max_input_duration_sec: i64,
    pub rate_limit_per_min: i64,
    pub update_concurrency_limit: usize,
    pub transcribe_concurrency: usize,
    pub sibling_bot_username: String,
    pub sibling_bot_label: String,
    pub donate_card: String,
    pub donate_url: String,
    pub donate_min_stars: i64,
    pub donate_max_stars: i64,
    pub donate_stars_presets: Vec<i64>,
    pub donate_excluded_users: HashSet<i64>,
    pub support_milestones: HashSet<i64>,
    pub port: u16,
}

impl Config {
    /// Собирает конфигурацию из окружения. Некорректные числовые значения
    /// не роняют процесс — используется дефолт и пишется предупреждение
    /// (в Python `int(os.getenv(...))` поднимал ValueError на импорте).
    pub fn from_env() -> Self {
        let whisper_language = env_opt("WHISPER_LANGUAGE");
        let whisper_initial_prompt = env_opt("WHISPER_INITIAL_PROMPT");

        let mistral_api_key = {
            let primary = env_str("MISTRAL_API_KEY");
            if primary.is_empty() {
                env_str("MISTRAL_KEY")
            } else {
                primary
            }
        };

        let cerebras_api_key = {
            let primary = env_str("CEREBRAS_API_KEY");
            if primary.is_empty() {
                env_str("CEREBRAS_KEY")
            } else {
                primary
            }
        };

        let sibling_bot_username = env_str("SIBLING_BOT_USERNAME")
            .trim_start_matches('@')
            .to_string();

        let donate_stars_presets = {
            let parsed = parse_int_list(&env_str("DONATE_STARS_PRESETS"));
            if parsed.is_empty() {
                DEFAULT_DONATE_STARS_PRESETS.to_vec()
            } else {
                parsed
            }
        };

        Config {
            bot_token: env_str("BOT_TOKEN"),
            openai_api_key: env_str("OPENAI_API_KEY"),
            groq_api_key: env_str("GROQ_API_KEY"),
            groq_model: env_str_or("GROQ_MODEL", "whisper-large-v3-turbo"),
            stt_mode: env_str_or("STT_MODE", STT_MODE_AUTO).to_lowercase(),
            whisper_model: env_str_or("WHISPER_MODEL", "small"),
            whisper_device: env_str_or("WHISPER_DEVICE", "cpu"),
            whisper_beam_size: env_int("WHISPER_BEAM_SIZE", 5),
            whisper_cpu_threads: env_int("WHISPER_CPU_THREADS", 8),
            whisper_vad_min_silence_ms: env_int("WHISPER_VAD_MIN_SILENCE_MS", 500),
            whisper_language,
            whisper_initial_prompt,
            groq_chat_model: env_str_or("GROQ_CHAT_MODEL", "openai/gpt-oss-20b"),
            mistral_api_key,
            mistral_model: env_str_or("MISTRAL_MODEL", "mistral-small-latest"),
            cerebras_api_key,
            cerebras_model: env_str_or("CEREBRAS_MODEL", "llama3.1-8b"),
            user_prefs_path: PathBuf::from(env_str_or("USER_PREFS_PATH", "user_prefs.json")),
            media_dir: PathBuf::from(env_str_or("MEDIA_DIR", "media")),
            media_retention_days: env_int("MEDIA_RETENTION_DAYS", 30),
            max_media_storage_mb: env_int("MAX_MEDIA_STORAGE_MB", 512),
            event_retention_days: env_int("EVENT_RETENTION_DAYS", 90),
            cache_retention_days: env_int("CACHE_RETENTION_DAYS", 30),
            max_transcript_cache_entries: env_int("MAX_TRANSCRIPT_CACHE_ENTRIES", 1000),
            admin_ids: parse_admin_ids(&env_str("ADMIN_IDS")),
            usage_db_path: resolve_usage_db_path(&env_str_or("USAGE_DB_PATH", "usage.db")),
            auto_proof: env_bool("AUTO_PROOF", false),
            allow_paid_chat_fallbacks: env_bool("ALLOW_PAID_CHAT_FALLBACKS", false),
            allow_local_stt_fallback: env_bool("ALLOW_LOCAL_STT_FALLBACK", false),
            max_file_size_mb: env_int("MAX_FILE_SIZE_MB", 20),
            max_duration_sec: env_int("MAX_DURATION_SEC", 600),
            max_input_duration_sec: env_int("MAX_INPUT_DURATION_SEC", 3600),
            rate_limit_per_min: env_int("RATE_LIMIT_PER_MIN", 10),
            update_concurrency_limit: env_int("UPDATE_CONCURRENCY_LIMIT", 4).max(1) as usize,
            transcribe_concurrency: env_int("TRANSCRIBE_CONCURRENCY", 2).max(1) as usize,
            sibling_bot_username,
            sibling_bot_label: env_str_or("SIBLING_BOT_LABEL", "TextFixerBot — исправление текста"),
            donate_card: env_str("DONATE_CARD"),
            donate_url: env_str("DONATE_URL"),
            donate_min_stars: env_int("DONATE_MIN_STARS", 1),
            donate_max_stars: env_int("DONATE_MAX_STARS", 100000),
            donate_stars_presets,
            donate_excluded_users: parse_int_set(&env_str("DONATE_EXCLUDED_IDS"), &[]),
            support_milestones: parse_int_set(
                &env_str("SUPPORT_MILESTONES"),
                &DEFAULT_SUPPORT_MILESTONES,
            ),
            port: env_int("PORT", 8080).clamp(1, 65535) as u16,
        }
    }

    /// Проверки из `config.py:97` — тексты ошибок совпадают дословно.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.bot_token.is_empty() || !self.bot_token.contains(':') {
            return Err(ConfigError::MissingBotToken);
        }
        if !VALID_STT_MODES.contains(&self.stt_mode.as_str()) {
            return Err(ConfigError::InvalidSttMode);
        }
        if self.stt_mode == STT_MODE_API && self.openai_api_key.is_empty() {
            return Err(ConfigError::MissingOpenAiKey);
        }
        if self.stt_mode == STT_MODE_GROQ && self.groq_api_key.is_empty() {
            return Err(ConfigError::MissingGroqKey);
        }
        if self.media_retention_days < 1 || self.max_media_storage_mb < 1 {
            return Err(ConfigError::InvalidMediaLimits);
        }
        if self.event_retention_days < 1 {
            return Err(ConfigError::InvalidEventRetention);
        }
        if self.cache_retention_days < 1 {
            return Err(ConfigError::InvalidCacheRetention);
        }
        if self.max_transcript_cache_entries < 1 {
            return Err(ConfigError::InvalidCacheEntries);
        }
        if self.max_file_size_mb < 1 || self.max_duration_sec < 1 || self.max_input_duration_sec < 1
        {
            return Err(ConfigError::InvalidSizeLimits);
        }
        if self.rate_limit_per_min < 1 || self.update_concurrency_limit < 1 {
            return Err(ConfigError::InvalidRequestLimits);
        }
        if self.donate_min_stars < 1 || self.donate_max_stars < self.donate_min_stars {
            return Err(ConfigError::InvalidDonateStars);
        }
        Ok(())
    }

    /// Реальный режим STT с учётом наличия ключей. Приоритет groq > api > local.
    /// Порт `config.py:124`.
    pub fn effective_mode(&self) -> &str {
        if self.stt_mode == STT_MODE_AUTO {
            if !self.groq_api_key.is_empty() {
                return STT_MODE_GROQ;
            }
            if !self.openai_api_key.is_empty() {
                return STT_MODE_API;
            }
            return STT_MODE_LOCAL;
        }
        &self.stt_mode
    }

    /// Порт `config.py:110`. ADMIN_IDS хранятся строками — сравнение идёт
    /// по строковому представлению user_id.
    pub fn is_admin(&self, user_id: i64) -> bool {
        self.admin_ids.contains(&user_id.to_string())
    }

    pub fn max_file_size_bytes(&self) -> i64 {
        self.max_file_size_mb * 1024 * 1024
    }

    pub fn max_media_storage_bytes(&self) -> i64 {
        self.max_media_storage_mb * 1024 * 1024
    }
}

/// Порт `config.py:38-45`: Fly/Docker прокидывают абсолютный путь; если путь
/// относительный и существует `/app/data` — используется volume.
fn resolve_usage_db_path(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if raw.contains("Program Files") || raw.contains("Git") || raw.contains("C:") {
        if Path::new("/app/data").exists() {
            return PathBuf::from("/app/data/usage.db");
        }
        return PathBuf::from(raw);
    }
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        return path;
    }
    if Path::new("/app/data").exists() {
        return PathBuf::from("/app/data/usage.db");
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(&path))
        .unwrap_or(path)
}

/// `ADMIN_IDS` — только цифровые значения, как в `config.py:42`.
fn parse_admin_ids(raw: &str) -> HashSet<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_string)
        .collect()
}

/// Порт `config.py:98` — множество int из строки с запятыми.
fn parse_int_set(raw: &str, default: &[i64]) -> HashSet<i64> {
    if raw.trim().is_empty() {
        return default.iter().copied().collect();
    }
    let parsed: HashSet<i64> = raw
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
        .filter_map(|part| part.parse::<i64>().ok())
        .collect();
    if parsed.is_empty() {
        default.iter().copied().collect()
    } else {
        parsed
    }
}

/// Список int из строки с запятыми (для `DONATE_STARS_PRESETS`).
fn parse_int_list(raw: &str) -> Vec<i64> {
    raw.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
        .filter_map(|part| part.parse::<i64>().ok())
        .collect()
}

fn env_str(key: &str) -> String {
    env::var(key).unwrap_or_default().trim().to_string()
}

fn env_str_or(key: &str, default: &str) -> String {
    let value = env_str(key);
    if value.is_empty() {
        default.to_string()
    } else {
        value
    }
}

fn env_opt(key: &str) -> Option<String> {
    let value = env_str(key);
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn env_int(key: &str, default: i64) -> i64 {
    match env::var(key) {
        Ok(raw) => {
            let trimmed = raw.trim();
            match trimmed.parse::<i64>() {
                Ok(value) => value,
                Err(_) => {
                    tracing::warn!(
                        key,
                        value = trimmed,
                        default,
                        "нечисловое значение переменной окружения — используется значение по умолчанию"
                    );
                    default
                }
            }
        }
        Err(_) => default,
    }
}

fn env_bool(key: &str, default: bool) -> bool {
    match env::var(key) {
        Ok(raw) => matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_mode_prefers_groq_over_openai() {
        let mut config = Config::from_env();
        config.stt_mode = STT_MODE_AUTO.to_string();
        config.groq_api_key = "gsk".to_string();
        config.openai_api_key = "sk".to_string();
        assert_eq!(config.effective_mode(), STT_MODE_GROQ);
    }

    #[test]
    fn effective_mode_falls_back_to_openai_then_local() {
        let mut config = Config::from_env();
        config.stt_mode = STT_MODE_AUTO.to_string();
        config.groq_api_key = String::new();
        config.openai_api_key = "sk".to_string();
        assert_eq!(config.effective_mode(), STT_MODE_API);

        config.openai_api_key = String::new();
        assert_eq!(config.effective_mode(), STT_MODE_LOCAL);
    }

    #[test]
    fn explicit_mode_is_kept_as_is() {
        let mut config = Config::from_env();
        config.stt_mode = STT_MODE_LOCAL.to_string();
        assert_eq!(config.effective_mode(), STT_MODE_LOCAL);
    }

    #[test]
    fn admin_ids_keep_only_digits() {
        let ids = parse_admin_ids(" 123 , abc , 456,, 789x ");
        assert!(ids.contains("123"));
        assert!(ids.contains("456"));
        assert!(!ids.contains("abc"));
        assert_eq!(ids.len(), 2);
    }

    #[test]
    fn int_set_uses_default_when_raw_is_blank() {
        let set = parse_int_set("  ", &[5, 7]);
        assert_eq!(set.len(), 2);
        assert!(set.contains(&5));
    }

    #[test]
    fn int_set_parses_digits_only() {
        let set = parse_int_set("1, 2, x, 3", &[9]);
        assert_eq!(set.len(), 3);
        assert!(!set.contains(&9));
    }

    #[test]
    fn validate_rejects_missing_bot_token() {
        let mut config = Config::from_env();
        config.bot_token = String::new();
        assert_eq!(config.validate(), Err(ConfigError::MissingBotToken));
    }

    #[test]
    fn validate_rejects_invalid_stt_mode() {
        let mut config = Config::from_env();
        config.bot_token = "123:abc".to_string();
        config.stt_mode = "wat".to_string();
        assert_eq!(config.validate(), Err(ConfigError::InvalidSttMode));
    }

    #[test]
    fn validate_requires_key_for_explicit_modes() {
        let mut config = Config::from_env();
        config.bot_token = "123:abc".to_string();
        config.stt_mode = STT_MODE_GROQ.to_string();
        config.groq_api_key = String::new();
        assert_eq!(config.validate(), Err(ConfigError::MissingGroqKey));

        config.stt_mode = STT_MODE_API.to_string();
        config.openai_api_key = String::new();
        assert_eq!(config.validate(), Err(ConfigError::MissingOpenAiKey));
    }

    #[test]
    fn validate_rejects_bad_limits() {
        let mut config = Config::from_env();
        config.bot_token = "123:abc".to_string();
        config.stt_mode = STT_MODE_AUTO.to_string();
        config.media_retention_days = 0;
        assert_eq!(config.validate(), Err(ConfigError::InvalidMediaLimits));

        config.media_retention_days = 30;
        config.max_file_size_mb = 0;
        assert_eq!(config.validate(), Err(ConfigError::InvalidSizeLimits));

        config.max_file_size_mb = 20;
        config.rate_limit_per_min = 0;
        assert_eq!(config.validate(), Err(ConfigError::InvalidRequestLimits));
    }

    #[test]
    fn validate_accepts_sane_config() {
        let mut config = Config::from_env();
        config.bot_token = "123:abc".to_string();
        config.stt_mode = STT_MODE_AUTO.to_string();
        config.groq_api_key = "gsk".to_string();
        config.openai_api_key = String::new();
        assert_eq!(config.validate(), Ok(()));
    }
}
