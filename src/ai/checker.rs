use crate::ai::{chat_with_fallback, prompts, strip_header, ChatMessage, ChatRequest};
use crate::config::Config;

/// Порт `checker.py:40` — вычитка транскрибации с сохранением мата/сленга.
pub async fn proofread(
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
    if raw.chars().count() < 3 {
        return Ok(text.to_string());
    }

    let lang_hint = match lang.filter(|value| !value.is_empty() && *value != "auto") {
        Some(lang) => format!("\nЯзык текста: {lang}. Исправляй с учётом этого языка."),
        None => String::new(),
    };
    let truncated = if raw.chars().count() > 3500 {
        let value: String = raw.chars().take(3500).collect();
        format!("{value}...")
    } else {
        raw.clone()
    };

    let system = format!("{}{}", prompts::CHECKER_SYSTEM_PROMPT, lang_hint);
    let messages = [ChatMessage::system(system), ChatMessage::user(truncated)];
    let request = ChatRequest {
        messages: &messages,
        temperature: 0.15,
        max_tokens: 2048,
        model,
        reasoning_effort: None,
    };

    match chat_with_fallback(config, http, &request).await {
        Ok(result) => {
            let mut fixed = result.text;
            if fixed.is_empty() {
                return Ok(text.to_string());
            }
            if fixed.chars().count() > raw.chars().count() * 16 / 10 {
                tracing::warn!(used = %result.used, "checker too long — keeping original");
                return Ok(text.to_string());
            }
            let chars: Vec<char> = fixed.chars().collect();
            if chars.len() >= 2
                && chars[0] == chars[chars.len() - 1]
                && matches!(chars[0], '"' | '\'' | '“' | '«')
            {
                fixed = strip_surrounding_quotes(&fixed);
            }
            Ok(fixed)
        }
        Err(err) => {
            tracing::warn!(error = %err, "checker failed");
            Err(err)
        }
    }
}

/// Порт `checker.py:65` — снятие обрамляющих кавычек.
///
/// ВНИМАНИЕ: Python проверяет `fixed[0] == fixed[-1]`, поэтому `«текст»`
/// НЕ обрезается (первый и последний символы различны) — поведение сохранено.
fn strip_surrounding_quotes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() >= 2
        && chars[0] == chars[chars.len() - 1]
        && matches!(chars[0], '"' | '\'' | '“' | '«')
    {
        chars[1..chars.len() - 1]
            .iter()
            .collect::<String>()
            .trim()
            .to_string()
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surrounding_quotes_are_removed() {
        assert_eq!(strip_surrounding_quotes("\"текст\""), "текст");
        assert_eq!(strip_surrounding_quotes("'текст'"), "текст");
        assert_eq!(strip_surrounding_quotes("“текст“"), "текст");
        assert_eq!(strip_surrounding_quotes("«текст»"), "«текст»");
        assert_eq!(strip_surrounding_quotes("текст"), "текст");
    }

    #[tokio::test]
    async fn short_text_is_returned_as_is() {
        let config = Config::from_env();
        let result = proofread(&config, &reqwest::Client::new(), "да", None, None).await;
        assert_eq!(result.unwrap(), "да");
    }
}
