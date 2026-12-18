use std::path::Path;

use crate::cache::MediaType;
use crate::error::AppError;

/// Порог включения verbose-режима с таймкодами — 150 секунд. Порт `bot.py:1448`.
pub const VERBOSE_THRESHOLD_SEC: f64 = 150.0;

/// Лимит длины одного сообщения Telegram. Порт `bot.py:1514`.
pub const TELEGRAM_MESSAGE_LIMIT: usize = 4096;

/// Пауза между частями длинного сообщения. Порт `bot.py:1520`.
pub const SPLIT_SLEEP_SEC: f64 = 0.3;

/// Ошибка, прерывающая обработку медиа с готовым текстом для пользователя.
#[derive(Debug, Clone)]
pub struct PipelineError {
    pub message: String,
}

impl PipelineError {
    pub fn new(message: impl Into<String>) -> Self {
        PipelineError {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for PipelineError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl From<PipelineError> for AppError {
    fn from(error: PipelineError) -> Self {
        AppError::Runtime(error.message)
    }
}

/// Порт `bot.py:1369` — проверка размера **до** скачивания.
///
/// Возвращает текст ошибки для пользователя, если файл слишком большой.
pub fn check_size_before_download(
    media_size: Option<i64>,
    max_file_size_mb: i64,
) -> Result<(), PipelineError> {
    let Some(size) = media_size else {
        return Ok(());
    };
    let limit = max_file_size_mb * 1024 * 1024;
    if size > limit {
        return Err(PipelineError::new(format!(
            "❌ Файл слишком большой ({:.1}MB). Лимит {max_file_size_mb}MB",
            size as f64 / 1024.0 / 1024.0
        )));
    }
    Ok(())
}

/// Порт `bot.py:1409` — проверка размера **после** скачивания.
pub fn check_size_after_download(
    file_size_bytes: i64,
    max_file_size_mb: i64,
) -> Result<(), PipelineError> {
    let limit = max_file_size_mb * 1024 * 1024;
    if file_size_bytes > limit {
        return Err(PipelineError::new(format!(
            "❌ Файл слишком большой ({:.1}MB). Лимит {max_file_size_mb}MB",
            file_size_bytes as f64 / 1024.0 / 1024.0
        )));
    }
    Ok(())
}

/// Порт `bot.py:1419` — проверка длительности аудио.
pub fn check_duration(
    duration: Option<f64>,
    max_input_duration_sec: i64,
) -> Result<(), PipelineError> {
    let Some(duration) = duration else {
        return Ok(());
    };
    if duration > max_input_duration_sec as f64 {
        let limit_mins = max_input_duration_sec / 60;
        return Err(PipelineError::new(format!(
            "❌ Слишком длинное аудио (>{limit_mins} мин). Пришлите короче"
        )));
    }
    Ok(())
}

/// Порт `bot.py:1448` — нужен ли verbose-режим с таймкодами.
pub fn use_verbose(duration: Option<f64>) -> bool {
    duration.is_some_and(|value| value > VERBOSE_THRESHOLD_SEC)
}

/// Порт `bot.py:1513-1520` — разбиение ответа на части по 4096 символов.
///
/// Первая часть редактирует статус-сообщение, остальные отправляются отдельными
/// сообщениями с паузой `SPLIT_SLEEP_SEC`. Разбиение — **ровно по лимиту**,
/// как в Python (`full[:4096]`, затем `full[i:i+4096]`).
pub fn split_message(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= TELEGRAM_MESSAGE_LIMIT {
        return vec![text.to_string()];
    }
    chars
        .chunks(TELEGRAM_MESSAGE_LIMIT)
        .map(|chunk| chunk.iter().collect())
        .collect()
}

/// Порт `bot.py:1514` — заголовок результата в зависимости от режима тона.
pub fn result_header(tone_enabled: bool) -> &'static str {
    if tone_enabled {
        "🎭 Текст с интонацией:\n"
    } else {
        "📝 Текст:\n"
    }
}

/// Имя файла для скачивания по типу медиа. Порт `bot.py:1339-1367`.
pub fn file_name_hint(media_type: MediaType, original_name: Option<&str>) -> String {
    match media_type {
        MediaType::Voice => "voice.ogg".to_string(),
        MediaType::VideoNote => "video_note.mp4".to_string(),
        MediaType::Video => "video.mp4".to_string(),
        MediaType::Audio => original_name
            .filter(|name| !name.is_empty())
            .unwrap_or("audio.mp3")
            .to_string(),
        MediaType::Document => original_name
            .filter(|name| !name.is_empty())
            .unwrap_or("document.mp3")
            .to_string(),
    }
}

/// Порт `bot.py:1039` — очистка текста от парных кавычек в черновиках.
pub fn strip_matching_quotes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() >= 2 && chars[0] == chars[chars.len() - 1] {
        chars[1..chars.len() - 1].iter().collect()
    } else {
        text.to_string()
    }
}

/// Проверяет, что файл существует и не пуст — используется перед STT.
pub fn ensure_non_empty(path: &Path) -> Result<(), PipelineError> {
    let metadata = std::fs::metadata(path)
        .map_err(|err| PipelineError::new(format!("❌ Не удалось скачать файл: {err}")))?;
    if metadata.len() == 0 {
        return Err(PipelineError::new(
            "❌ Не удалось скачать файл: файл пустой",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn size_check_before_download_rejects_large_files() {
        let error = check_size_before_download(Some(30 * 1024 * 1024), 20).unwrap_err();
        assert!(error.message.contains("Файл слишком большой"));
        assert!(error.message.contains("29.3MB") || error.message.contains("30.0MB"));
        assert!(check_size_before_download(None, 20).is_ok());
        assert!(check_size_before_download(Some(1024), 20).is_ok());
    }

    #[test]
    fn size_check_after_download_uses_actual_size() {
        let error = check_size_after_download(25 * 1024 * 1024, 20).unwrap_err();
        assert!(error.message.contains("Лимит 20MB"));
        assert!(check_size_after_download(1024, 20).is_ok());
    }

    #[test]
    fn duration_check_uses_minutes_in_message() {
        let error = check_duration(Some(3601.0), 3600).unwrap_err();
        assert!(error.message.contains("Слишком длинное аудио"));
        assert!(error.message.contains("60 мин"));
        assert!(check_duration(None, 3600).is_ok());
        assert!(check_duration(Some(10.0), 3600).is_ok());
    }

    #[test]
    fn verbose_is_used_for_long_audio_only() {
        assert!(use_verbose(Some(151.0)));
        assert!(!use_verbose(Some(150.0)));
        assert!(!use_verbose(None));
    }

    #[test]
    fn short_message_is_not_split() {
        let text = "короткий текст";
        assert_eq!(split_message(text), vec![text.to_string()]);
    }

    #[test]
    fn long_message_is_split_by_limit() {
        let text = "a".repeat(TELEGRAM_MESSAGE_LIMIT + 100);
        let parts = split_message(&text);
        assert!(parts.len() >= 2);
        assert_eq!(
            parts.iter().map(|part| part.chars().count()).sum::<usize>(),
            text.len()
        );
        for part in &parts {
            assert!(part.chars().count() <= TELEGRAM_MESSAGE_LIMIT);
        }
    }

    #[test]
    fn header_depends_on_tone_flag() {
        assert_eq!(result_header(false), "📝 Текст:\n");
        assert_eq!(result_header(true), "🎭 Текст с интонацией:\n");
    }

    #[test]
    fn file_names_match_python_defaults() {
        assert_eq!(file_name_hint(MediaType::Voice, None), "voice.ogg");
        assert_eq!(file_name_hint(MediaType::VideoNote, None), "video_note.mp4");
        assert_eq!(file_name_hint(MediaType::Video, None), "video.mp4");
        assert_eq!(file_name_hint(MediaType::Audio, None), "audio.mp3");
        assert_eq!(
            file_name_hint(MediaType::Audio, Some("track.mp3")),
            "track.mp3"
        );
        assert_eq!(file_name_hint(MediaType::Document, None), "document.mp3");
    }

    #[test]
    fn empty_download_is_rejected() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("empty.ogg");
        std::fs::write(&path, b"").unwrap();
        assert!(ensure_non_empty(&path).is_err());

        std::fs::write(&path, b"data").unwrap();
        assert!(ensure_non_empty(&path).is_ok());
    }
}
