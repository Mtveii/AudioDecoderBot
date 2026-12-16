use std::path::Path;

use serde::Deserialize;

use crate::error::AppError;

use super::{
    post_transcription, transcribe_chunked, TranscriptionRequest, GROQ_BASE_URL,
    GROQ_MODEL_WITHOUT_LANGUAGE,
};

/// Ответ Groq в формате `json` / `verbose_json`.
#[derive(Debug, Deserialize)]
struct GroqResponse {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    segments: Option<Vec<GroqSegment>>,
}

/// Сегмент с таймкодом из `verbose_json`.
#[derive(Debug, Deserialize)]
struct GroqSegment {
    #[serde(default)]
    start: f64,
    #[serde(default)]
    text: Option<String>,
}

/// Клиент Groq Whisper API. Порт `stt.py:26-33,210-273`.
#[derive(Debug, Clone)]
pub struct GroqClient {
    api_key: String,
    model: String,
    base_url: String,
    max_duration_sec: i64,
    http: reqwest::Client,
}

impl GroqClient {
    pub fn new(api_key: &str, model: &str, max_duration_sec: i64, http: reqwest::Client) -> Self {
        GroqClient {
            api_key: api_key.to_string(),
            model: model.to_string(),
            base_url: GROQ_BASE_URL.to_string(),
            max_duration_sec,
            http,
        }
    }

    /// Переопределяет базовый URL — используется в тестах.
    pub fn with_base_url(mut self, base_url: &str) -> Self {
        self.base_url = base_url.trim_end_matches('/').to_string();
        self
    }

    fn endpoint(&self) -> String {
        format!("{}/audio/transcriptions", self.base_url)
    }

    /// `distil-whisper-large-v3-en` не принимает `language` — порт `stt.py:218,259`.
    fn supports_language(&self) -> bool {
        self.model != GROQ_MODEL_WITHOUT_LANGUAGE
    }

    /// Порт `stt.py:246` — обычная транскрибация Groq.
    pub async fn transcribe(
        &self,
        wav_path: &Path,
        lang: Option<&str>,
    ) -> Result<String, AppError> {
        if self.api_key.is_empty() {
            return Err(AppError::Runtime("GROQ_API_KEY не задан".to_string()));
        }

        let size = std::fs::metadata(wav_path)
            .map(|meta| meta.len())
            .unwrap_or(0);
        if size > super::CHUNK_SIZE_LIMIT_BYTES {
            let endpoint = self.endpoint();
            let request = TranscriptionRequest {
                url: &endpoint,
                api_key: &self.api_key,
                model: &self.model,
                response_format: "json",
                language: lang,
                prompt: None,
                verbose_segments: false,
            };
            return transcribe_chunked(&self.http, &request, wav_path, lang, self.max_duration_sec)
                .await;
        }

        let language = if self.supports_language() { lang } else { None };
        let body = self
            .post_with_language_fallback(wav_path, language, "json", false)
            .await?;
        parse_text(&body)
    }

    /// Порт `stt.py:210` — verbose-транскрибация с таймкодами.
    pub async fn transcribe_verbose(
        &self,
        wav_path: &Path,
        lang: Option<&str>,
    ) -> Result<String, AppError> {
        if self.api_key.is_empty() {
            return Err(AppError::Runtime("GROQ_API_KEY не задан".to_string()));
        }
        let language = if self.supports_language() { lang } else { None };
        let body = self
            .post_with_language_fallback(wav_path, language, "verbose_json", true)
            .await?;
        parse_verbose(&body)
    }

    /// Отправка запроса с повтором без `language`, если провайдер на него ругается.
    /// Порт `stt.py:263-269`.
    async fn post_with_language_fallback(
        &self,
        wav_path: &Path,
        language: Option<&str>,
        response_format: &str,
        verbose: bool,
    ) -> Result<String, AppError> {
        let endpoint = self.endpoint();
        let request = TranscriptionRequest {
            url: &endpoint,
            api_key: &self.api_key,
            model: &self.model,
            response_format,
            language,
            prompt: None,
            verbose_segments: verbose,
        };
        match post_transcription(&self.http, &request, wav_path).await {
            Ok(body) => Ok(body),
            Err(err) => {
                let mentions_language = err.to_string().to_lowercase().contains("language");
                if mentions_language && language.is_some() {
                    let retry = TranscriptionRequest {
                        language: None,
                        ..request
                    };
                    post_transcription(&self.http, &retry, wav_path).await
                } else {
                    Err(err)
                }
            }
        }
    }
}

/// Разбор ответа `response_format=json`.
fn parse_text(body: &str) -> Result<String, AppError> {
    let value: serde_json::Value = serde_json::from_str(body)?;
    Ok(value
        .get("text")
        .and_then(|text| text.as_str())
        .unwrap_or_default()
        .trim()
        .to_string())
}

/// Разбор ответа `response_format=verbose_json` → строки вида `MM:SS — текст`.
/// Порт `stt.py:240-244`.
fn parse_verbose(body: &str) -> Result<String, AppError> {
    let response: GroqResponse = serde_json::from_str(body)?;
    let fallback_text = response.text.unwrap_or_default();

    let segments = match response.segments {
        Some(segments) if !segments.is_empty() => segments,
        _ => return Ok(fallback_text.trim().to_string()),
    };

    let mut lines: Vec<String> = Vec::new();
    for segment in segments {
        let text = segment.text.unwrap_or_default();
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let start = segment.start as i64;
        lines.push(format!("{:02}:{:02} — {text}", start / 60, start % 60));
    }

    if lines.is_empty() {
        Ok(fallback_text.trim().to_string())
    } else {
        Ok(lines.join("\n").trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_text_extracts_text_field() {
        let text = parse_text(r#"{"text":"  привет  "}"#).unwrap();
        assert_eq!(text, "привет");
    }

    #[test]
    fn parse_text_returns_empty_when_field_missing() {
        let text = parse_text(r#"{"other":"x"}"#).unwrap();
        assert_eq!(text, "");
    }

    #[test]
    fn parse_verbose_formats_timestamps() {
        let body = r#"{"text":"итог","segments":[
            {"start":0.0,"end":1.0,"text":"раз"},
            {"start":65.4,"end":66.0,"text":"два"}
        ]}"#;
        let text = parse_verbose(body).unwrap();
        assert_eq!(text, "00:00 — раз\n01:05 — два");
    }

    #[test]
    fn parse_verbose_skips_empty_segments_and_uses_text() {
        let body = r#"{"text":" запасной ","segments":[
            {"start":0.0,"text":"   "},
            {"start":3.0,"text":"  ок  "}
        ]}"#;
        let text = parse_verbose(body).unwrap();
        assert_eq!(text, "00:03 — ок");
    }

    #[test]
    fn parse_verbose_falls_back_to_plain_text() {
        let body = r#"{"text":"без сегментов"}"#;
        assert_eq!(parse_verbose(body).unwrap(), "без сегментов");
    }

    #[tokio::test]
    async fn transcribe_requires_api_key() {
        let client = GroqClient::new("", "whisper-large-v3-turbo", 600, reqwest::Client::new());
        let error = client
            .transcribe(Path::new("/tmp/none.wav"), None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("GROQ_API_KEY не задан"));
    }

    #[test]
    fn distil_model_disables_language() {
        let client = GroqClient::new(
            "gsk",
            GROQ_MODEL_WITHOUT_LANGUAGE,
            600,
            reqwest::Client::new(),
        );
        assert!(!client.supports_language());
        let client = GroqClient::new("gsk", "whisper-large-v3-turbo", 600, reqwest::Client::new());
        assert!(client.supports_language());
    }
}
