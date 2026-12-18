use crate::ai::{chat_with_fallback, prompts, strip_header, ChatMessage, ChatRequest};
use crate::config::Config;

/// Порт `summary.py:9` — краткий пересказ.
pub async fn summarize(
    config: &Config,
    http: &reqwest::Client,
    text: &str,
    lang: Option<&str>,
    model: Option<&str>,
) -> Result<String, crate::error::AppError> {
    if text.trim().is_empty() {
        return Ok(text.to_string());
    }
    let raw = strip_header(text);
    if raw.chars().count() < 300 {
        return Ok(String::new());
    }
    let truncated = if raw.chars().count() > 3500 {
        let value: String = raw.chars().take(3500).collect();
        format!("{value}...")
    } else {
        raw.clone()
    };

    let lang_hint = match lang.filter(|value| !value.is_empty() && *value != "auto") {
        Some(lang) => format!("\nЯзык: {lang}."),
        None => String::new(),
    };
    let system = format!("{}{}", prompts::SUMMARY_SYSTEM_PROMPT, lang_hint);
    let messages = [ChatMessage::system(system), ChatMessage::user(truncated)];
    let request = ChatRequest {
        messages: &messages,
        temperature: 0.3,
        max_tokens: 700,
        model,
        reasoning_effort: None,
    };

    match chat_with_fallback(config, http, &request).await {
        Ok(result) => Ok(result.text),
        Err(err) => {
            tracing::warn!(error = %err, "summary failed");
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn short_text_returns_empty() {
        let config = Config::from_env();
        let result = summarize(&config, &reqwest::Client::new(), "коротко", None, None).await;
        assert!(result.unwrap().is_empty());
    }
}
