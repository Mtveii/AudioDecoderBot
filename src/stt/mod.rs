pub mod ffmpeg;
pub mod groq;
pub mod openai;

#[cfg(feature = "local-stt")]
pub mod local;

use std::path::Path;

use crate::config::{Config, STT_MODE_API, STT_MODE_GROQ};
use crate::error::AppError;

/// Порог размера wav, после которого включается чанкинг. Порт `stt.py:195`.
pub const CHUNK_SIZE_LIMIT_BYTES: u64 = 24 * 1024 * 1024;

/// Базовый URL Groq OpenAI-совместимого API. Порт `stt.py:32`.
pub const GROQ_BASE_URL: &str = "https://api.groq.com/openai/v1";

/// Базовый URL OpenAI API.
pub const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";

/// Модель Groq, которая не принимает параметр `language`. Порт `stt.py:218,259`.
pub const GROQ_MODEL_WITHOUT_LANGUAGE: &str = "distil-whisper-large-v3-en";

/// Порт `stt.py:192,215,253` — язык пользователя важнее глобального.
pub fn effective_lang(config: &Config, lang_override: Option<&str>) -> Option<String> {
    match lang_override {
        Some(lang) => Some(lang.to_string()),
        None => config.whisper_language.clone(),
    }
}

/// Порт `stt.py:90` — общий помощник для отправки multipart-запроса транскрибации.
///
/// Возвращает тело ответа как строку: для `response_format=text` это сам текст,
/// для `json`/`verbose_json` — JSON.
pub(crate) struct TranscriptionRequest<'a> {
    pub url: &'a str,
    pub api_key: &'a str,
    pub model: &'a str,
    pub response_format: &'a str,
    pub language: Option<&'a str>,
    pub prompt: Option<&'a str>,
    pub verbose_segments: bool,
}

pub(crate) async fn post_transcription(
    http: &reqwest::Client,
    request: &TranscriptionRequest<'_>,
    file_path: &Path,
) -> Result<String, AppError> {
    let file_part = reqwest::multipart::Part::file(file_path)
        .await
        .map_err(AppError::Io)?
        .file_name(
            file_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "audio.wav".to_string()),
        );

    let mut form = reqwest::multipart::Form::new()
        .part("file", file_part)
        .text("model", request.model.to_string())
        .text("response_format", request.response_format.to_string());

    if let Some(language) = request.language.filter(|value| !value.is_empty()) {
        form = form.text("language", language.to_string());
    }
    if let Some(prompt) = request.prompt.filter(|value| !value.is_empty()) {
        form = form.text("prompt", prompt.to_string());
    }
    if request.verbose_segments {
        form = form.text("timestamp_granularities[]", "segment");
    }

    let response = http
        .post(request.url)
        .bearer_auth(request.api_key)
        .multipart(form)
        .send()
        .await?;

    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        return Err(AppError::SttProvider {
            status: status.as_u16(),
            body,
        });
    }
    Ok(body)
}

/// Порт `stt.py:275` — общий чанкинг для Groq/OpenAI.
///
/// ВНИМАНИЕ: в Python-версии здесь используется именно `lang_override`
/// (без подстановки `config.WHISPER_LANGUAGE`) — поведение сохранено.
pub(crate) async fn transcribe_chunked(
    http: &reqwest::Client,
    template: &TranscriptionRequest<'_>,
    wav_path: &Path,
    lang_override: Option<&str>,
    segment_time_sec: i64,
) -> Result<String, AppError> {
    let tmpdir = tempfile::TempDir::new()?;
    let chunks = ffmpeg::split_into_chunks(wav_path, tmpdir.path(), segment_time_sec).await?;

    let mut texts: Vec<String> = Vec::new();
    for chunk in chunks {
        let request = TranscriptionRequest {
            url: template.url,
            api_key: template.api_key,
            model: template.model,
            response_format: template.response_format,
            language: lang_override.filter(|value| !value.is_empty()),
            prompt: None,
            verbose_segments: false,
        };
        let body = match post_transcription(http, &request, &chunk).await {
            Ok(body) => body,
            Err(err) => {
                let mentions_language = err.to_string().to_lowercase().contains("language");
                if mentions_language && lang_override.is_some() {
                    let request = TranscriptionRequest {
                        language: None,
                        ..request
                    };
                    post_transcription(http, &request, &chunk).await?
                } else {
                    return Err(err);
                }
            }
        };

        let text = if request.response_format == "text" {
            body.trim().to_string()
        } else {
            serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|value| {
                    value
                        .get("text")
                        .and_then(|text| text.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_default()
        };
        if !text.is_empty() {
            texts.push(text);
        }
    }
    Ok(texts.join(" ").trim().to_string())
}

/// Порт `stt.py:348` — главный оркестратор транскрибации.
///
/// Приоритет движков: `groq > api > local` (режим определяется `Config::effective_mode`).
/// При `ALLOW_LOCAL_STT_FALLBACK=false` ошибка Groq **не** приводит к загрузке
/// локальной модели — вместо этого возвращается ошибка (порт `stt.py:364-367`).
pub async fn transcribe_file(
    config: &Config,
    http: &reqwest::Client,
    input_path: &Path,
    lang_override: Option<&str>,
) -> Result<String, AppError> {
    let mode = config.effective_mode().to_string();
    let tmpdir = tempfile::TempDir::new()?;
    let wav_path = tmpdir.path().join("audio.wav");

    ffmpeg::convert_to_wav(input_path, &wav_path).await?;

    let lang = effective_lang(config, lang_override);
    let text = match mode.as_str() {
        STT_MODE_GROQ => {
            let base_url = std::env::var("GROQ_BASE_URL")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| GROQ_BASE_URL.to_string());
            let client = groq::GroqClient::new(
                &config.groq_api_key,
                &config.groq_model,
                config.max_duration_sec,
                http.clone(),
            )
            .with_base_url(&base_url);
            match client.transcribe(&wav_path, lang.as_deref()).await {
                Ok(text) => text,
                Err(err) => {
                    if !config.allow_local_stt_fallback {
                        return Err(AppError::Runtime(
                            "Groq transcription failed and local fallback is disabled".to_string(),
                        ));
                    }
                    tracing::warn!(
                        error = %err,
                        "Groq failed; using explicitly enabled local fallback"
                    );
                    transcribe_local(config, &wav_path, lang.as_deref()).await?
                }
            }
        }
        STT_MODE_API => {
            let client = openai::OpenAiClient::new(
                &config.openai_api_key,
                config.max_duration_sec,
                config.whisper_initial_prompt.clone(),
                http.clone(),
            );
            client.transcribe(&wav_path, lang.as_deref()).await?
        }
        _ => transcribe_local(config, &wav_path, lang.as_deref()).await?,
    };

    Ok(text.trim().to_string())
}

/// Порт `stt.py:318` — локальная транскрибация.
#[cfg(feature = "local-stt")]
async fn transcribe_local(
    config: &Config,
    wav_path: &Path,
    lang: Option<&str>,
) -> Result<String, AppError> {
    local::transcribe_local(config, wav_path, lang).await
}

/// Без feature `local-stt` локальная модель недоступна — ошибка с объяснением.
#[cfg(not(feature = "local-stt"))]
async fn transcribe_local(
    _config: &Config,
    _wav_path: &Path,
    _lang: Option<&str>,
) -> Result<String, AppError> {
    Err(AppError::Runtime(
        "локальная транскрибация недоступна: сборка без feature local-stt".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::post, Router};
    use std::net::SocketAddr;
    use tempfile::TempDir;

    #[test]
    fn effective_lang_prefers_user_override() {
        let mut config = Config::from_env();
        config.whisper_language = Some("ru".to_string());
        assert_eq!(effective_lang(&config, Some("en")).as_deref(), Some("en"));
        assert_eq!(effective_lang(&config, None).as_deref(), Some("ru"));
    }

    #[test]
    fn chunk_limit_matches_python_threshold() {
        assert_eq!(CHUNK_SIZE_LIMIT_BYTES, 24 * 1024 * 1024);
    }

    /// Порт `tests/test_production_safety.py::test_groq_failure_does_not_load_local_whisper_by_default`.
    /// При `ALLOW_LOCAL_STT_FALLBACK=false` ошибка Groq не должна приводить к
    /// загрузке локальной модели — возвращается ошибка с точным текстом.
    #[tokio::test]
    async fn groq_failure_does_not_load_local_whisper_by_default() {
        if super::ffmpeg::ffmpeg_path().is_none() {
            return;
        }

        let app = Router::new().route(
            "/audio/transcriptions",
            post(|| async {
                (
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    "language error",
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.ok();
        });

        std::env::set_var("GROQ_BASE_URL", format!("http://{address}/v1"));
        let guard = EnvGuard;

        let dir = TempDir::new().unwrap();
        let input = dir.path().join("input.wav");
        let generated = tokio::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-y",
            ])
            .arg(&input)
            .output()
            .await
            .unwrap();
        assert!(generated.status.success());

        let mut config = Config::from_env();
        config.bot_token = "123:abc".to_string();
        config.stt_mode = crate::config::STT_MODE_GROQ.to_string();
        config.groq_api_key = "gsk".to_string();
        config.allow_local_stt_fallback = false;

        let error = transcribe_file(&config, &reqwest::Client::new(), &input, None)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Groq transcription failed and local fallback is disabled"),
            "unexpected error: {error}"
        );

        drop(guard);
    }

    struct EnvGuard;

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            std::env::remove_var("GROQ_BASE_URL");
        }
    }
}
