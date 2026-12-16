use crate::ai::{chat_with_fallback, prompts, ChatMessage, ChatRequest};
use crate::config::Config;

/// Порт `tone.py:39` — добавляет метки интонации через chat.
pub async fn annotate_tone(
    config: &Config,
    http: &reqwest::Client,
    text: &str,
    model: Option<&str>,
) -> String {
    if text.trim().is_empty() {
        return text.to_string();
    }
    let truncated = if text.trim().chars().count() > 3000 {
        let value: String = text.trim().chars().take(3000).collect();
        format!("{value}...")
    } else {
        text.trim().to_string()
    };

    let messages = [
        ChatMessage::system(prompts::TONE_SYSTEM_PROMPT),
        ChatMessage::user(truncated),
    ];
    let request = ChatRequest {
        messages: &messages,
        temperature: 0.25,
        max_tokens: 2048,
        model,
        reasoning_effort: None,
    };

    match chat_with_fallback(config, http, &request).await {
        Ok(result) => {
            if result.text.contains('[') && result.text.contains(']') {
                result.text
            } else {
                tracing::warn!(used = %result.used, "tone: no labels");
                text.to_string()
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "tone failed");
            text.to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn empty_text_is_returned_as_is() {
        let config = Config::from_env();
        let result = annotate_tone(&config, &reqwest::Client::new(), "  ", None).await;
        assert_eq!(result, "  ");
    }
}
