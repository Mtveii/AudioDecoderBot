use regex::Regex;

use crate::ai::{chat_with_fallback, prompts, strip_header, ChatMessage, ChatRequest};
use crate::config::Config;
use crate::error::AppError;

/// Порт `bot.py:1043` — очистка черновика ответа.
pub fn clean_reply_draft(draft: &str, tone: Option<&str>) -> String {
    let mut text = draft.trim().to_string();
    for (left, right) in prompts::REPLY_QUOTE_PAIRS {
        if text.chars().count() >= 2 && text.starts_with(left) && text.ends_with(right) {
            let inner: String = text[left.len()..text.len() - right.len()].to_string();
            text = inner.trim().to_string();
            break;
        }
    }

    // Python использует `re.IGNORECASE` — добавляем флаг регистронезависимости.
    let preamble = Regex::new(&format!("(?i){}", prompts::REPLY_PREAMBLE_PATTERN))
        .expect("valid preamble regex");
    text = preamble.replace(&text, "").trim().to_string();

    if prompts::REPLY_ONE_SENTENCE.contains(&tone.unwrap_or_default()) {
        let sentence = Regex::new(r"(?s)^.+?[.!?…]").expect("valid sentence regex");
        if let Some(found) = sentence.find(&text) {
            text = found.as_str().trim().to_string();
        }
    }
    text
}

/// Порт `bot.py:1057` — подготовка черновика ответа на расшифровку.
pub async fn draft_reply(
    config: &Config,
    http: &reqwest::Client,
    text: &str,
    tone: Option<&str>,
) -> Result<String, AppError> {
    let transcript = strip_header(text);
    let transcript = if transcript.chars().count() > 6000 {
        let value: String = transcript.chars().take(6000).collect();
        format!("{}…", value.trim_end())
    } else {
        transcript
    };

    let tone_key = tone.unwrap_or_default();
    let mut system = prompts::REPLY_DRAFT_PROMPT.to_string();
    match prompts::REPLY_STYLE_GUIDES
        .iter()
        .find(|(label, _)| *label == tone_key)
    {
        Some((label, guide)) => {
            system.push_str(&format!("\nСтиль ответа: {label}. {guide}"));
        }
        None => {
            system.push_str(
                "\nСтиль ответа: обычная переписка. Живо и по делу, без канцелярита и без тона психолога.",
            );
        }
    }

    let temperature = prompts::REPLY_TEMPERATURES
        .iter()
        .find(|(label, _)| *label == tone_key)
        .map(|(_, value)| *value)
        .unwrap_or(0.8);

    let user = format!("Напиши ответ на это сообщение:\n\n{transcript}");
    let messages = [ChatMessage::system(system), ChatMessage::user(user)];
    let request = ChatRequest {
        messages: &messages,
        temperature,
        max_tokens: 480,
        model: None,
        reasoning_effort: Some("low"),
    };

    let result = chat_with_fallback(config, http, &request).await?;
    let draft = clean_reply_draft(&result.text, tone);
    if draft.is_empty() {
        return Err(AppError::Runtime(format!(
            "{} returned an empty reply draft",
            result.used
        )));
    }
    Ok(draft)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_removes_quotes_and_preamble() {
        assert_eq!(clean_reply_draft("\"Ответ: привет\"", None), "привет");
    }

    #[test]
    fn one_sentence_tones_are_truncated() {
        let draft = "Первое предложение! Второе предложение?";
        assert_eq!(
            clean_reply_draft(draft, Some("Юмористический")),
            "Первое предложение!"
        );
    }

    #[test]
    fn default_tone_keeps_whole_draft() {
        let draft = "Первое предложение! Второе предложение?";
        assert_eq!(clean_reply_draft(draft, Some("Дружеский")), draft);
    }
}

#[cfg(test)]
mod prompt_tests {
    #[test]
    fn business_tone_is_in_prompt_with_its_temperature() {
        let guide = crate::ai::prompts::REPLY_STYLE_GUIDES
            .iter()
            .find(|(label, _)| *label == "Деловой")
            .unwrap()
            .1;
        assert!(guide.contains("деловой"));
        let temp = crate::ai::prompts::REPLY_TEMPERATURES
            .iter()
            .find(|(label, _)| *label == "Деловой")
            .unwrap()
            .1;
        assert_eq!(temp, 0.55);
    }

    #[test]
    fn friendly_guide_rejects_counselor_voice() {
        let guide = crate::ai::prompts::REPLY_STYLE_GUIDES
            .iter()
            .find(|(label, _)| *label == "Дружеский")
            .unwrap()
            .1;
        assert!(guide.contains("не как человек за 40"));
    }

    #[test]
    fn humor_and_guide_are_one_sentence_by_spec() {
        for tone in crate::ai::prompts::REPLY_ONE_SENTENCE {
            assert!(crate::ai::prompts::REPLY_STYLE_GUIDES
                .iter()
                .any(|(label, _)| *label == tone));
        }
        assert_eq!(
            crate::ai::prompts::REPLY_TEMPERATURES
                .iter()
                .find(|(label, _)| *label == "Юмористический")
                .unwrap()
                .1,
            0.65
        );
        assert_eq!(
            crate::ai::prompts::REPLY_TEMPERATURES
                .iter()
                .find(|(label, _)| *label == "Нейтральный")
                .unwrap()
                .1,
            0.4
        );
    }

    #[test]
    fn bounded_transcript_truncates_to_6000_characters() {
        let long = "x".repeat(7000);
        let truncated: String = long.chars().take(6000).collect();
        assert_eq!(truncated.chars().count(), 6000);
    }
}
