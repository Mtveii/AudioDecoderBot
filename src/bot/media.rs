use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::Local;

use crate::cache::MediaType;
use crate::error::AppError;

/// Общий лок для операций с медиа-хранилищем — порт `MEDIA_STORAGE_LOCK` (`bot.py:86`).
static MEDIA_STORAGE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn storage_lock() -> std::sync::MutexGuard<'static, ()> {
    MEDIA_STORAGE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Расширения, принимаемые для document. Порт `AUDIO_DOC_EXTS` (`bot.py:186`).
pub const AUDIO_DOC_EXTS: [&str; 13] = [
    ".mp3", ".m4a", ".wav", ".ogg", ".oga", ".flac", ".aac", ".wma", ".opus", ".mp4", ".mov",
    ".avi", ".mkv",
];

/// Порт `is_audio_document` (`bot.py:188`).
pub fn is_audio_document(file_name: Option<&str>, mime_type: Option<&str>) -> bool {
    let extension = Path::new(file_name.unwrap_or_default())
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_lowercase())
        .map(|value| format!(".{value}"))
        .unwrap_or_default();

    if AUDIO_DOC_EXTS.contains(&extension.as_str()) {
        return true;
    }
    let mime = mime_type.unwrap_or_default().to_lowercase();
    mime.starts_with("audio/") || mime.starts_with("video/")
}

/// Порт `_save_media_copy` (`bot.py:248`) — сохраняет копию медиа с учётом квоты диска.
///
/// Возвращает путь к сохранённому файлу либо `None`, если файл не сохранён.
pub fn save_media_copy(
    input_path: &Path,
    user_id: i64,
    message_id: i64,
    media_type: MediaType,
    media_dir: &Path,
    max_bytes: i64,
) -> Result<Option<PathBuf>, AppError> {
    let _guard = storage_lock();

    let source_size = std::fs::metadata(input_path)?.len() as i64;
    if source_size > max_bytes {
        tracing::warn!("media copy skipped: file exceeds media storage quota");
        return Ok(None);
    }

    let date_str = Local::now().format("%Y-%m-%d").to_string();
    let day_dir = media_dir.join(&date_str);
    std::fs::create_dir_all(&day_dir)?;

    let file_name = format!(
        "{user_id}_{message_id}_{}.{}",
        media_type.as_str(),
        media_type.extension()
    )
    .replace(' ', "_");
    let dest = day_dir.join(file_name);

    let mut existing: Vec<(SystemTime, PathBuf, i64)> = Vec::new();
    let mut used_bytes = 0i64;
    collect_media_files(media_dir, &dest, &mut existing, &mut used_bytes)?;

    let mut evicted = 0usize;
    if used_bytes + source_size > max_bytes {
        existing.sort_by_key(|(mtime, _, _)| *mtime);
        for (_, path, size) in existing {
            if used_bytes + source_size <= max_bytes {
                break;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    used_bytes -= size;
                    evicted += 1;
                }
                Err(err) => {
                    tracing::warn!(error = %err, path = %path.display(), "media eviction failed");
                }
            }
        }
    }
    if used_bytes + source_size > max_bytes {
        tracing::error!("media copy skipped: unable to free space within media quota");
        return Ok(None);
    }

    std::fs::copy(input_path, &dest)?;
    if evicted > 0 {
        tracing::info!(evicted, "media quota evicted older files");
    }
    Ok(Some(dest))
}

/// Устанавливает время модификации файла (для детерминированных тестов).
#[cfg(test)]
fn set_mtime(path: &Path, time: SystemTime) {
    let times = std::fs::FileTimes::new().set_modified(time);
    std::fs::set_times(path, times).expect("set mtime");
}

/// Рекурсивно собирает файлы медиа с их размером и mtime.
fn collect_media_files(
    root: &Path,
    skip: &Path,
    files: &mut Vec<(SystemTime, PathBuf, i64)>,
    used_bytes: &mut i64,
) -> Result<(), AppError> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == skip {
            continue;
        }
        if path.is_dir() {
            collect_media_files(&path, skip, files, used_bytes)?;
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let size = metadata.len() as i64;
        *used_bytes += size;
        files.push((
            metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            path,
            size,
        ));
    }
    Ok(())
}

/// Результат очистки медиа. Порт `_cleanup_media_locked` (`bot.py:478`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupResult {
    pub removed: usize,
    pub failed: usize,
}

/// Порт `_cleanup_media_locked` (`bot.py:478`) — удаляет файлы старше `retention_days`.
///
/// Отсчёт идёт по mtime файла, а не по имени каталога. Пустые каталоги
/// удаляются после прохода по файлам.
pub fn cleanup_media(media_dir: &Path, retention_days: i64) -> CleanupResult {
    let _guard = storage_lock();
    let days = retention_days.max(1);
    let cutoff = SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(days as u64 * 86_400))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    let mut result = CleanupResult {
        removed: 0,
        failed: 0,
    };
    if !media_dir.exists() {
        return result;
    }

    let mut directories: Vec<PathBuf> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    collect_paths(media_dir, &mut files, &mut directories);

    for path in files {
        let expired = std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .map(|mtime| mtime < cutoff)
            .unwrap_or(false);
        if !expired {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => result.removed += 1,
            Err(err) => {
                result.failed += 1;
                tracing::warn!(error = %err, path = %path.display(), "media cleanup failed");
            }
        }
    }

    directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for path in directories {
        let _ = std::fs::remove_dir(&path);
    }

    if result.removed > 0 || result.failed > 0 {
        tracing::info!(
            removed = result.removed,
            failed = result.failed,
            retention_days = days,
            "media cleanup finished"
        );
    }
    result
}

fn collect_paths(root: &Path, files: &mut Vec<PathBuf>, directories: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            directories.push(path.clone());
            collect_paths(&path, files, directories);
        } else if path.is_file() {
            files.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn audio_documents_are_detected_by_extension() {
        assert!(is_audio_document(Some("song.mp3"), None));
        assert!(is_audio_document(Some("clip.MP4"), None));
        assert!(is_audio_document(Some("voice.ogg"), None));
        assert!(!is_audio_document(Some("doc.pdf"), None));
        assert!(!is_audio_document(None, None));
    }

    #[test]
    fn audio_documents_are_detected_by_mime_type() {
        assert!(is_audio_document(Some("blob"), Some("audio/mpeg")));
        assert!(is_audio_document(Some("blob"), Some("VIDEO/MP4")));
        assert!(!is_audio_document(Some("blob"), Some("text/plain")));
    }

    #[test]
    fn media_is_saved_with_type_specific_extension() {
        let dir = TempDir::new().unwrap();
        let source = dir.path().join("input.ogg");
        std::fs::write(&source, b"audio").unwrap();

        let media_dir = dir.path().join("media");
        let saved = save_media_copy(&source, 42, 7, MediaType::Voice, &media_dir, 1024 * 1024)
            .unwrap()
            .unwrap();
        assert_eq!(saved.extension().unwrap(), "ogg");
        assert!(saved
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("42_7_голосовое"));
    }

    #[test]
    fn quota_evicts_oldest_files_first() {
        let dir = TempDir::new().unwrap();
        let media_dir = dir.path().join("media");
        let day_dir = media_dir.join("2020-01-01");
        std::fs::create_dir_all(&day_dir).unwrap();

        let old = day_dir.join("old.bin");
        std::fs::write(&old, vec![0u8; 1000]).unwrap();
        let newer = day_dir.join("new.bin");
        std::fs::write(&newer, vec![0u8; 1000]).unwrap();

        // Меняем mtime, чтобы порядок eviction был детерминированным.
        let past = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        set_mtime(&old, past);
        set_mtime(&newer, past + std::time::Duration::from_secs(1000));

        let source = dir.path().join("input.ogg");
        std::fs::write(&source, vec![0u8; 1500]).unwrap();

        let saved = save_media_copy(&source, 1, 1, MediaType::Voice, &media_dir, 2500)
            .unwrap()
            .unwrap();
        assert!(saved.exists());
        assert!(!old.exists(), "oldest file must be evicted first");
        assert!(newer.exists(), "newer file must be kept");
    }

    #[test]
    fn oversized_media_is_skipped() {
        let dir = TempDir::new().unwrap();
        let source = dir.path().join("input.ogg");
        std::fs::write(&source, vec![0u8; 100]).unwrap();

        let result = save_media_copy(
            &source,
            1,
            1,
            MediaType::Voice,
            &dir.path().join("media"),
            10,
        )
        .unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn cleanup_removes_files_older_than_retention() {
        let dir = TempDir::new().unwrap();
        let media_dir = dir.path().join("media");
        let day_dir = media_dir.join("2020-01-01");
        std::fs::create_dir_all(&day_dir).unwrap();

        let old = day_dir.join("old.ogg");
        std::fs::write(&old, b"old").unwrap();
        let recent = day_dir.join("recent.ogg");
        std::fs::write(&recent, b"recent").unwrap();

        let old_time = SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
        set_mtime(&old, old_time);

        let result = cleanup_media(&media_dir, 30);
        assert_eq!(result.removed, 1);
        assert_eq!(result.failed, 0);
        assert!(!old.exists());
        assert!(recent.exists());
    }

    #[test]
    fn cleanup_of_missing_directory_is_noop() {
        let dir = TempDir::new().unwrap();
        let result = cleanup_media(&dir.path().join("missing"), 30);
        assert_eq!(result.removed, 0);
        assert_eq!(result.failed, 0);
    }
}
