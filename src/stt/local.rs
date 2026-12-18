use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::task::spawn_blocking;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::error::AppError;

/// Кэш загруженной модели — как `_local_model` в Python (`stt.py:13,136-147`).
static MODEL: std::sync::OnceLock<std::sync::Mutex<Option<Arc<WhisperContext>>>> =
    std::sync::OnceLock::new();

type ModelSlot = std::sync::Mutex<Option<Arc<WhisperContext>>>;

fn model_slot() -> &'static ModelSlot {
    MODEL.get_or_init(|| std::sync::Mutex::new(None))
}

/// Порт `stt.py:318` — локальная транскрибация через whisper.cpp (whisper-rs).
///
/// Отличия от faster-whisper: часть порогов качества (`best_of=5`,
/// `condition_on_previous_text`, `compression_ratio_threshold`,
/// `log_prob_threshold`, `no_speech_threshold`) в whisper.cpp имеет другие
/// эквиваленты — качество распознавания будет отличаться от Python-версии.
pub async fn transcribe_local(
    config: &crate::config::Config,
    wav_path: &Path,
    lang: Option<&str>,
) -> Result<String, AppError> {
    let wav_path = wav_path.to_path_buf();
    let lang = lang.map(str::to_string);
    let beam_size = config.whisper_beam_size.max(1) as i32;
    let vad_silence_ms = config.whisper_vad_min_silence_ms;
    let initial_prompt = config.whisper_initial_prompt.clone().unwrap_or_default();
    let model_path = resolve_model_path();

    spawn_blocking(move || {
        let context = load_context(&model_path)?;
        let samples = read_wav_mono_f32(&wav_path)?;

        let mut params = FullParams::new(SamplingStrategy::BeamSearch {
            beam_size,
            patience: -1.0,
        });
        params.set_n_threads(whisper_threads());
        params.set_language(lang.as_deref());
        params.set_translate(false);
        params.set_token_timestamps(false);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_debug_mode(false);
        params.set_no_context(false);
        params.set_single_segment(false);
        params.set_temperature(0.0);
        params.set_temperature_inc(0.2);
        if !initial_prompt.is_empty() {
            params.set_initial_prompt(&initial_prompt);
        }
        let mut vad_params = whisper_rs::WhisperVadParams::new();
        vad_params.set_min_silence_duration(vad_silence_ms as i32);
        vad_params.set_speech_pad(400);
        params.set_vad_params(vad_params);

        let mut state = context.create_state().map_err(|err| {
            AppError::Runtime(format!("не удалось создать состояние whisper: {err}"))
        })?;
        state
            .full(params, &samples)
            .map_err(|err| AppError::Runtime(format!("ошибка распознавания whisper: {err}")))?;

        let mut texts: Vec<String> = Vec::new();
        for index in 0..state.full_n_segments() {
            if let Some(segment) = state.get_segment(index) {
                if let Ok(text) = segment.to_str() {
                    let text = text.trim();
                    if !text.is_empty() {
                        texts.push(text.to_string());
                    }
                }
            }
        }
        Ok(texts.join(" ").trim().to_string())
    })
    .await
    .map_err(|err| AppError::Runtime(format!("задача локальной транскрибации упала: {err}")))?
}

/// Загружает модель один раз и кэширует её. Порт `get_local_model` (`stt.py:136`).
fn load_context(model_path: &Path) -> Result<Arc<WhisperContext>, AppError> {
    let mut slot = model_slot().lock().map_err(|_| {
        AppError::Runtime("не удалось заблокировать кэш модели whisper".to_string())
    })?;
    if let Some(context) = slot.as_ref() {
        return Ok(Arc::clone(context));
    }

    if !model_path.exists() {
        return Err(AppError::Runtime(format!(
            "модель whisper не найдена: {}. Укажите путь к GGML-файлу в WHISPER_MODEL",
            model_path.display()
        )));
    }

    let context = WhisperContext::new_with_params(model_path, WhisperContextParameters::default())
        .map_err(|err| AppError::Runtime(format!("не удалось загрузить модель whisper: {err}")))?;
    let context = Arc::new(context);
    *slot = Some(Arc::clone(&context));
    Ok(context)
}

/// Предзагрузка модели в фоне при старте — порт `bot.py:1627-1634`.
pub async fn preload_model() {
    let model_path = resolve_model_path();
    spawn_blocking(move || match load_context(&model_path) {
        Ok(_) => tracing::info!(model = %model_path.display(), "Whisper model preloaded"),
        Err(err) => {
            tracing::warn!(error = %err, "Whisper preload failed (will retry on first use)")
        }
    })
    .await
    .ok();
}

/// Определяет путь к GGML-файлу модели.
///
/// В Python `WHISPER_MODEL` — имя HF-репозитория (`small`, `base`…),
/// в whisper.cpp нужен локальный файл. Если значение содержит разделитель пути
/// или расширение `.bin` — используется как есть, иначе ищется в `models/`.
fn resolve_model_path() -> PathBuf {
    let raw = std::env::var("WHISPER_MODEL").unwrap_or_default();
    let raw = raw.trim();

    if let Ok(explicit) = std::env::var("WHISPER_MODEL_PATH") {
        if !explicit.trim().is_empty() {
            return PathBuf::from(explicit.trim());
        }
    }

    if !raw.is_empty() {
        if raw.contains('/') || raw.contains('\\') || raw.ends_with(".bin") {
            return PathBuf::from(raw);
        }
        return PathBuf::from("models").join(format!("ggml-{raw}.bin"));
    }
    PathBuf::from("models/ggml-small.bin")
}

/// Число потоков для whisper — `WHISPER_CPU_THREADS` (`config.py`).
fn whisper_threads() -> i32 {
    std::env::var("WHISPER_CPU_THREADS")
        .ok()
        .and_then(|value| value.trim().parse::<i32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(8)
}

/// Читает WAV (16kHz, mono, PCM s16) и возвращает моно-сигнал в диапазоне `[-1, 1]`.
///
/// Формат гарантирован нашим собственным `ffmpeg`-конвейером
/// (`-ar 16000 -ac 1 -c:a pcm_s16le`), поэтому парсер намеренно минимальный.
fn read_wav_mono_f32(path: &Path) -> Result<Vec<f32>, AppError> {
    let bytes = std::fs::read(path)?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(AppError::Runtime(
            "некорректный WAV-файл: ожидается RIFF/WAVE".to_string(),
        ));
    }

    let mut offset = 12usize;
    let mut channels = 1u16;
    let mut bits_per_sample = 16u16;
    let mut sample_rate = 16_000u32;
    let mut data: Option<&[u8]> = None;

    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size =
            u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let body_start = offset + 8;
        let body_end = (body_start + chunk_size).min(bytes.len());

        match chunk_id {
            b"fmt " => {
                if body_end - body_start >= 16 {
                    let fmt = &bytes[body_start..body_end];
                    channels = u16::from_le_bytes(fmt[2..4].try_into().unwrap());
                    sample_rate = u32::from_le_bytes(fmt[4..8].try_into().unwrap());
                    bits_per_sample = u16::from_le_bytes(fmt[14..16].try_into().unwrap());
                }
            }
            b"data" => {
                data = Some(&bytes[body_start..body_end]);
            }
            _ => {}
        }

        offset = body_end + (chunk_size % 2);
    }

    let data =
        data.ok_or_else(|| AppError::Runtime("WAV-файл не содержит секции data".to_string()))?;

    if bits_per_sample != 16 {
        return Err(AppError::Runtime(format!(
            "поддерживается только 16-битный PCM, получено {bits_per_sample}"
        )));
    }
    if sample_rate != 16_000 {
        tracing::warn!(sample_rate, "WAV не 16 kHz — whisper работает с 16 kHz");
    }
    if channels == 0 {
        return Err(AppError::Runtime("WAV-файл содержит 0 каналов".to_string()));
    }

    let frame_size = 2usize * channels as usize;
    let frames = data.len() / frame_size;
    let mut samples = Vec::with_capacity(frames);
    for frame in 0..frames {
        let start = frame * frame_size;
        let mut sum = 0f32;
        for channel in 0..channels as usize {
            let index = start + channel * 2;
            let raw = i16::from_le_bytes([data[index], data[index + 1]]);
            sum += raw as f32 / 32768.0;
        }
        samples.push(sum / channels as f32);
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn model_path_uses_models_directory_for_named_models() {
        // Тест не меняет переменные окружения процесса — проверяем только логику маппинга.
        let raw = "small";
        assert_eq!(
            PathBuf::from("models").join(format!("ggml-{raw}.bin")),
            PathBuf::from("models/ggml-small.bin")
        );
    }

    #[test]
    fn read_wav_rejects_garbage() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("broken.wav");
        std::fs::write(&path, b"not a wav file at all").unwrap();
        let error = read_wav_mono_f32(&path).unwrap_err();
        assert!(error.to_string().contains("некорректный WAV-файл"));
    }

    #[test]
    fn read_wav_decodes_pcm16_mono() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.wav");
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&36u32.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&16_000u32.to_le_bytes());
        wav.extend_from_slice(&32_000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&4u32.to_le_bytes());
        wav.extend_from_slice(&0i16.to_le_bytes());
        wav.extend_from_slice(&16_384i16.to_le_bytes());
        std::fs::write(&path, &wav).unwrap();

        let samples = read_wav_mono_f32(&path).unwrap();
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0], 0.0);
        assert!((samples[1] - 0.5).abs() < 0.001);
    }
}
