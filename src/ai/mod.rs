pub mod checker;
pub mod prompts;
pub mod reply_draft;
pub mod summary;
pub mod tone;

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::error::AppError;

/// Заголовки результата, которые снимает `strip_header`. Порт `stt.py:57-62`.
pub const HEADER_PREFIXES: [&str; 4] = [
    "📝 Текст:\n",
    "🎭 Текст с интонацией:\n",
    "✅ Проверено:\n",
    "📌 Кратко:\n",
];

/// Порт `stt.py:65` — снимает один ведущий заголовок результата.
pub fn strip_header(text: &str) -> String {
    let trimmed = text.trim();
    for prefix in HEADER_PREFIXES {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim_start().to_string();
        }
    }
    trimmed.to_string()
}

/// Сообщение в формате OpenAI chat completions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        ChatMessage {
            role: "system".to_string(),
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        ChatMessage {
            role: "user".to_string(),
            content: content.into(),
        }
    }
}

/// Результат `chat_with_fallback`: текст ответа и идентификатор `provider:model`.
#[derive(Debug, Clone)]
pub struct ChatResult {
    pub text: String,
    pub used: String,
}

/// Порт `stt.py:73` — классификация retryable-ошибок чата.
///
/// Статусы `408, 425, 429, 500, 502, 503, 504` и ошибки с `timeout`,
/// `connection`, `network`, `ratelimit` в названии — retryable.
pub fn is_retryable_chat_error(err: &AppError) -> bool {
    if let AppError::Http(http) = err {
        if http.is_timeout() || http.is_connect() {
            return true;
        }
        if let Some(status) = http.status() {
            if matches!(status.as_u16(), 408 | 425 | 429 | 500 | 502 | 503 | 504) {
                return true;
            }
        }
    }
    if let AppError::SttProvider { status, .. } = err {
        if matches!(*status, 408 | 425 | 429 | 500 | 502 | 503 | 504) {
            return true;
        }
    }

    let name = match err {
        AppError::Http(http) => {
            let source = std::error::Error::source(http);
            source.map(type_name).unwrap_or_default()
        }
        AppError::Runtime(message) => message.clone(),
        AppError::Other(message) => message.clone(),
        _ => String::new(),
    };
    let name = name.to_lowercase();
    ["timeout", "timedout", "connection", "network", "ratelimit"]
        .iter()
        .any(|marker| name.contains(marker))
}

fn type_name(error: &(dyn std::error::Error + 'static)) -> String {
    format!("{error:?}")
}

/// ПARAMETRY запроса к чат-провайдеру. Порт `chat_with_fallback` (`stt.py:90`).
#[derive(Debug, Clone)]
pub struct ChatRequest<'a> {
    pub messages: &'a [ChatMessage],
    pub temperature: f64,
    pub max_tokens: i64,
    pub model: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
}

/// Порт `stt.py:90` — цепочка провайдеров Groq → Cerebras → Mistral → OpenAI.
/// Платные провайдеры подключаются только при `ALLOW_PAID_CHAT_FALLBACKS=true`.
pub async fn chat_with_fallback(
    config: &Config,
    http: &reqwest::Client,
    request: &ChatRequest<'_>,
) -> Result<ChatResult, AppError> {
    let mut providers: Vec<(&str, String, String)> = Vec::new();

    if !config.groq_api_key.is_empty() {
        providers.push((
            "groq",
            request
                .model
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| config.groq_chat_model.clone()),
            GROQ_BASE_URL.to_string(),
        ));
    }
    if config.allow_paid_chat_fallbacks {
        if !config.cerebras_api_key.is_empty() {
            providers.push((
                "cerebras",
                config.cerebras_model.clone(),
                CEREBRAS_BASE_URL.to_string(),
            ));
        }
        if !config.mistral_api_key.is_empty() {
            providers.push((
                "mistral",
                config.mistral_model.clone(),
                MISTRAL_BASE_URL.to_string(),
            ));
        }
        if !config.openai_api_key.is_empty() {
            providers.push(("openai", "gpt-4o-mini".to_string(), openai_base_url()));
        }
    }

    let mut errors: Vec<String> = Vec::new();

    for (provider, provider_model, base_url) in providers {
        let result = chat_request(
            http,
            provider,
            &base_url,
            api_key_for(config, provider),
            &provider_model,
            request,
        )
        .await;

        match result {
            Ok(text) => {
                return Ok(ChatResult {
                    text,
                    used: format!("{provider}:{provider_model}"),
                });
            }
            Err(err) => {
                errors.push(format!("{provider}:{err}"));
                if !is_retryable_chat_error(&err) {
                    return Err(AppError::Runtime(format!(
                        "{provider} chat request failed; fallback was not attempted"
                    )));
                }
                tracing::warn!(
                    provider,
                    error = %err,
                    "chat failed; trying the next explicitly enabled provider"
                );
            }
        }
    }

    if !errors.is_empty() {
        Err(AppError::Runtime(format!(
            "all enabled chat providers failed: {}",
            errors.join("; ")
        )))
    } else {
        Err(AppError::Runtime(
            "no chat client / all failed: no keys".to_string(),
        ))
    }
}

const GROQ_BASE_URL: &str = "https://api.groq.com/openai/v1";
const CEREBRAS_BASE_URL: &str = "https://api.cerebras.ai/v1";
const MISTRAL_BASE_URL: &str = "https://api.mistral.ai/v1";
fn openai_base_url() -> String {
    std::env::var("OPENAI_BASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "https://api.openai.com/v1".to_string())
}

fn api_key_for<'a>(config: &'a Config, provider: &str) -> &'a str {
    match provider {
        "groq" => &config.groq_api_key,
        "cerebras" => &config.cerebras_api_key,
        "mistral" => &config.mistral_api_key,
        _ => &config.openai_api_key,
    }
}

/// Выполняет один chat completions-запрос через сырой `reqwest`.
///
/// Сырой JSON используется вместо `async-openai`, потому что Groq принимает
/// `reasoning_effort` для `gpt-oss`, а эта библиотека не поддерживает поле.
async fn chat_request(
    http: &reqwest::Client,
    provider: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    request: &ChatRequest<'_>,
) -> Result<String, AppError> {
    let mut body = serde_json::json!({
        "model": model,
        "messages": request.messages,
        "temperature": request.temperature,
        "max_tokens": request.max_tokens,
    });
    if let Some(effort) = request
        .reasoning_effort
        .filter(|_| provider == "groq" && model.contains("gpt-oss"))
    {
        body["reasoning_effort"] = serde_json::json!(effort);
    }

    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    for attempt in 0..=2_u32 {
        let response = match http
            .post(&url)
            .bearer_auth(api_key)
            .json(&body)
            .send()
            .await
        {
            Ok(response) => response,
            Err(err) => {
                let app_err = AppError::Http(err);
                if attempt < 2 && is_retryable_chat_error(&app_err) {
                    retry_sleep(attempt).await;
                    continue;
                }
                return Err(app_err);
            }
        };

        let status = response.status();
        if !status.is_success() {
            let retry_after = retry_after_secs(&response);
            let raw = response.text().await?;
            let app_err = AppError::SttProvider {
                status: status.as_u16(),
                body: raw,
            };
            if attempt < 2
                && is_retryable_chat_error(&app_err)
                && retry_after.map_or(true, |secs| secs <= 120.0)
            {
                if let Some(secs) = retry_after {
                    tokio::time::sleep(std::time::Duration::from_secs_f64(secs)).await;
                } else {
                    retry_sleep(attempt).await;
                }
                continue;
            }
            return Err(app_err);
        }

        let raw = response.text().await?;
        let value: serde_json::Value = serde_json::from_str(&raw)?;
        let text = value
            .get("choices")
            .and_then(|choices| choices.get(0))
            .and_then(|choice| choice.get("message"))
            .and_then(|message| message.get("content"))
            .and_then(|content| content.as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        return Ok(text);
    }
    unreachable!()
}

/// Задержка ретрая OpenAI SDK: `base * (1 - 0.25 * random())`.
async fn retry_sleep(attempt: u32) {
    let base = if attempt == 0 { 0.5 } else { 1.0 };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let jitter = (nanos % 1000) as f64 / 1000.0;
    tokio::time::sleep(std::time::Duration::from_secs_f64(
        base * (1.0 - 0.25 * jitter),
    ))
    .await;
}

fn retry_after_secs(response: &reqwest::Response) -> Option<f64> {
    if let Some(value) = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
    {
        return value.trim().parse::<f64>().ok();
    }
    response
        .headers()
        .get("retry-after-ms")
        .and_then(|value| value.to_str().ok())?
        .trim()
        .parse::<f64>()
        .ok()
        .map(|ms| ms / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_header_removes_one_known_prefix() {
        assert_eq!(strip_header("📝 Текст:\n  привет  "), "привет");
        assert_eq!(strip_header("✅ Проверено:\nтекст"), "текст");
        assert_eq!(strip_header("без заголовка"), "без заголовка");
    }

    #[test]
    fn retryable_statuses_are_recognised() {
        for status in [408, 425, 429, 500, 502, 503, 504] {
            let err = AppError::SttProvider {
                status,
                body: "error".to_string(),
            };
            assert!(
                is_retryable_chat_error(&err),
                "status {status} must be retryable"
            );
        }
        let err = AppError::SttProvider {
            status: 401,
            body: "unauthorized".to_string(),
        };
        assert!(!is_retryable_chat_error(&err));
    }

    #[test]
    fn no_keys_error_has_python_text() {
        let config = Config {
            groq_api_key: String::new(),
            allow_paid_chat_fallbacks: false,
            ..Config::from_env()
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let messages = [ChatMessage::user("тест")];
        let request = ChatRequest {
            messages: &messages,
            temperature: 0.5,
            max_tokens: 100,
            model: None,
            reasoning_effort: None,
        };
        let error = runtime
            .block_on(chat_with_fallback(
                &config,
                &reqwest::Client::new(),
                &request,
            ))
            .unwrap_err();
        assert_eq!(error.to_string(), "no chat client / all failed: no keys");
    }
}
