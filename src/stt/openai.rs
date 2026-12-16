use std::path::Path;

use crate::error::AppError;

use super::{post_transcription, transcribe_chunked, TranscriptionRequest, OPENAI_BASE_URL};

/// Клиент OpenAI Whisper API. Порт `stt.py:19-24,189-207`.
#[derive(Debug, Clone)]
pub struct OpenAiClient {
    api_key: String,
    base_url: String,
    max_duration_sec: i64,
    initial_prompt: Option<String>,
    http: reqwest::Client,
}

impl OpenAiClient {
    pub fn new(
        api_key: &str,
        max_duration_sec: i64,
        initial_prompt: Option<String>,
        http: reqwest::Client,
    ) -> Self {
        OpenAiClient {
            api_key: api_key.to_string(),
            base_url: OPENAI_BASE_URL.to_string(),
            max_duration_sec,
            initial_prompt,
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

    /// Порт `stt.py:189` — транскрибация через OpenAI Whisper API.
    pub async fn transcribe(
        &self,
        wav_path: &Path,
        lang: Option<&str>,
    ) -> Result<String, AppError> {
        if self.api_key.is_empty() {
            return Err(AppError::Runtime(
                "OPENAI_API_KEY не задан для api режима".to_string(),
            ));
        }

        let size = std::fs::metadata(wav_path)
            .map(|meta| meta.len())
            .unwrap_or(0);
        if size > super::CHUNK_SIZE_LIMIT_BYTES {
            let endpoint = self.endpoint();
            let request = TranscriptionRequest {
                url: &endpoint,
                api_key: &self.api_key,
                model: "whisper-1",
                response_format: "text",
                language: lang,
                prompt: None,
                verbose_segments: false,
            };
            return transcribe_chunked(&self.http, &request, wav_path, lang, self.max_duration_sec)
                .await;
        }

        let endpoint = self.endpoint();
        let request = TranscriptionRequest {
            url: &endpoint,
            api_key: &self.api_key,
            model: "whisper-1",
            response_format: "text",
            language: lang,
            prompt: self.initial_prompt.as_deref(),
            verbose_segments: false,
        };
        let body = post_transcription(&self.http, &request, wav_path).await?;
        Ok(body.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn transcribe_requires_api_key() {
        let client = OpenAiClient::new("", 600, None, reqwest::Client::new());
        let error = client
            .transcribe(Path::new("/tmp/none.wav"), None)
            .await
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("OPENAI_API_KEY не задан для api режима"));
    }

    #[test]
    fn endpoint_uses_openai_compatible_path() {
        let client = OpenAiClient::new("sk", 600, None, reqwest::Client::new())
            .with_base_url("http://127.0.0.1:9999/v1/");
        assert_eq!(
            client.endpoint(),
            "http://127.0.0.1:9999/v1/audio/transcriptions"
        );
    }
}
