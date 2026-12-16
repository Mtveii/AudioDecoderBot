use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

use crate::error::AppError;

/// Порт `stt.py:150` — конвертация в wav 16kHz mono с нормализацией громкости.
///
/// Основная команда повторяет Python-версию дословно. При ненулевом коде выхода
/// выполняется фолбэк без фильтров (`dynaudnorm`/`loudnorm` есть не во всех сборках ffmpeg).
pub async fn convert_to_wav(input_path: &Path, output_path: &Path) -> Result<(), AppError> {
    let primary = [
        "ffmpeg",
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        "0",
        "-i",
        input_path.to_str().unwrap_or_default(),
        "-af",
        "highpass=f=200,dynaudnorm=f=150:g=15,loudnorm=I=-16:TP=-1.5:LRA=11",
        "-ar",
        "16000",
        "-ac",
        "1",
        "-c:a",
        "pcm_s16le",
        "-y",
        output_path.to_str().unwrap_or_default(),
    ];

    let primary_result = run_ffmpeg(&primary).await?;
    if !primary_result.success {
        let err0 = tail(&primary_result.stderr, 2000);
        let fallback = [
            "ffmpeg",
            "-hide_banner",
            "-loglevel",
            "error",
            "-threads",
            "0",
            "-i",
            input_path.to_str().unwrap_or_default(),
            "-ar",
            "16000",
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
            "-y",
            output_path.to_str().unwrap_or_default(),
        ];
        let fallback_result = run_ffmpeg(&fallback).await?;
        if !fallback_result.success {
            let err2 = tail(&fallback_result.stderr, 1000);
            return Err(AppError::Runtime(format!(
                "ffmpeg failed ({}): {} | fallback {}",
                primary_result.code, err0, err2
            )));
        }
    }

    let created = std::fs::metadata(output_path)
        .map(|meta| meta.len() > 0)
        .unwrap_or(false);
    if !created {
        return Err(AppError::Runtime(
            "ffmpeg не создал выходной файл".to_string(),
        ));
    }
    Ok(())
}

/// Порт `stt.py:382` — длительность аудио через ffprobe. При любой ошибке → `None`.
pub async fn get_audio_duration(input_path: &Path) -> Option<f64> {
    let args = [
        "ffprobe",
        "-v",
        "error",
        "-threads",
        "0",
        "-show_entries",
        "format=duration",
        "-of",
        "default=noprint_wrappers=1:nokey=1",
        input_path.to_str().unwrap_or_default(),
    ];

    let output = Command::new(args[0])
        .args(&args[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .ok()?;

    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<f64>()
        .ok()
}

/// Порт `stt.py:275` — нарезка wav на чанки по `segment_time` секунд.
///
/// Возвращает отсортированные пути к файлам `chunk_%03d.wav`.
pub async fn split_into_chunks(
    wav_path: &Path,
    target_dir: &Path,
    segment_time_sec: i64,
) -> Result<Vec<PathBuf>, AppError> {
    let pattern = target_dir.join("chunk_%03d.wav");
    let args = [
        "ffmpeg",
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        wav_path.to_str().unwrap_or_default(),
        "-f",
        "segment",
        "-segment_time",
        &segment_time_sec.to_string(),
        "-c",
        "copy",
        pattern.to_str().unwrap_or_default(),
    ];

    let result = run_ffmpeg(&args).await?;
    if !result.success {
        let err = tail(&result.stderr, 1000);
        return Err(AppError::Runtime(format!("chunk ffmpeg failed: {err}")));
    }

    let mut chunks: Vec<PathBuf> = std::fs::read_dir(target_dir)
        .map_err(AppError::Io)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("chunk_") && name.ends_with(".wav"))
        })
        .collect();
    chunks.sort();

    if chunks.is_empty() {
        return Err(AppError::Runtime(
            "Не удалось нарезать на чанки".to_string(),
        ));
    }
    Ok(chunks)
}

/// Ищет ffmpeg в PATH. Порт `shutil.which("ffmpeg")` (`bot.py:1621`).
pub fn ffmpeg_path() -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join("ffmpeg"))
        .find(|candidate| candidate.is_file())
}

struct FfmpegResult {
    success: bool,
    code: i32,
    stderr: String,
}

async fn run_ffmpeg(args: &[&str]) -> Result<FfmpegResult, AppError> {
    let output = Command::new(args[0])
        .args(&args[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await?;

    Ok(FfmpegResult {
        success: output.status.success(),
        code: output.status.code().unwrap_or(-1),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

/// Обрезает строку до последних `limit` символов — как `stderr[-N:]` в Python.
fn tail(text: &str, limit: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= limit {
        return text.to_string();
    }
    chars[chars.len() - limit..].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn ffmpeg_available() -> bool {
        ffmpeg_path().is_some()
    }

    #[tokio::test]
    async fn tail_keeps_last_characters() {
        assert_eq!(tail("abcdef", 3), "def");
        assert_eq!(tail("abc", 10), "abc");
    }

    #[tokio::test]
    async fn convert_to_wav_produces_non_empty_wav() {
        if !ffmpeg_available() {
            return;
        }
        let dir = TempDir::new().unwrap();
        let input = dir.path().join("input.wav");
        let output = dir.path().join("output.wav");

        // Генерируем тестовый сигнал штатным ffmpeg.
        let generated = Command::new("ffmpeg")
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
        assert!(
            generated.status.success(),
            "не удалось создать тестовый wav"
        );

        convert_to_wav(&input, &output).await.unwrap();

        let meta = std::fs::metadata(&output).unwrap();
        assert!(meta.len() > 0, "wav должен быть непустым");
    }

    #[tokio::test]
    async fn convert_to_wav_fails_on_broken_input() {
        if !ffmpeg_available() {
            return;
        }
        let dir = TempDir::new().unwrap();
        let input = dir.path().join("broken.wav");
        std::fs::write(&input, b"not audio at all").unwrap();
        let output = dir.path().join("output.wav");

        let error = convert_to_wav(&input, &output).await.unwrap_err();
        let message = error.to_string();
        assert!(message.contains("ffmpeg failed"), "unexpected: {message}");
    }

    #[tokio::test]
    async fn get_audio_duration_reads_seconds() {
        if !ffmpeg_available() {
            return;
        }
        let dir = TempDir::new().unwrap();
        let input = dir.path().join("input.wav");
        let generated = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-y",
            ])
            .arg(&input)
            .output()
            .await
            .unwrap();
        assert!(generated.status.success());

        let duration = get_audio_duration(&input).await.unwrap();
        assert!(
            (1.5..2.5).contains(&duration),
            "unexpected duration {duration}"
        );
    }

    #[tokio::test]
    async fn get_audio_duration_returns_none_for_missing_file() {
        assert!(get_audio_duration(Path::new("/nonexistent/file.wav"))
            .await
            .is_none());
    }

    #[tokio::test]
    async fn split_into_chunks_creates_ordered_chunks() {
        if !ffmpeg_available() {
            return;
        }
        let dir = TempDir::new().unwrap();
        let input = dir.path().join("input.wav");
        let chunks_dir = dir.path().join("chunks");
        std::fs::create_dir_all(&chunks_dir).unwrap();

        let generated = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=3",
                "-ar",
                "16000",
                "-ac",
                "1",
                "-y",
            ])
            .arg(&input)
            .output()
            .await
            .unwrap();
        assert!(generated.status.success());

        let chunks = split_into_chunks(&input, &chunks_dir, 1).await.unwrap();
        assert!(
            chunks.len() >= 2,
            "expected multiple chunks, got {}",
            chunks.len()
        );
        let names: Vec<String> = chunks
            .iter()
            .filter_map(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
            })
            .collect();
        assert_eq!(names.first().map(String::as_str), Some("chunk_000.wav"));
        assert!(
            names.windows(2).all(|pair| pair[0] < pair[1]),
            "chunks must be sorted"
        );
    }

    #[tokio::test]
    async fn split_into_chunks_fails_without_chunks() {
        if !ffmpeg_available() {
            return;
        }
        let dir = TempDir::new().unwrap();
        let input = dir.path().join("broken.wav");
        std::fs::write(&input, b"not audio").unwrap();

        let error = split_into_chunks(&input, dir.path(), 600)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("chunk ffmpeg failed"));
    }
}
