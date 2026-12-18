use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use chrono::Local;
use tokio::sync::Mutex;

use crate::bot::media::CleanupResult;

/// Статус последней очистки. Порт `_last_media_cleanup_status` (`bot.py:522`).
#[derive(Debug, Clone)]
pub struct CleanupStatus {
    pub at: chrono::DateTime<Local>,
    pub removed: usize,
    pub failed: usize,
    pub source: String,
}

static LAST_STATUS: std::sync::OnceLock<Arc<Mutex<Option<CleanupStatus>>>> =
    std::sync::OnceLock::new();

fn status_slot() -> &'static Arc<Mutex<Option<CleanupStatus>>> {
    LAST_STATUS.get_or_init(|| Arc::new(Mutex::new(None)))
}

pub async fn record(removed: usize, failed: usize, source: String) {
    *status_slot().lock().await = Some(CleanupStatus {
        at: Local::now(),
        removed,
        failed,
        source,
    });
}

pub async fn last_status() -> String {
    let slot = status_slot().lock().await;
    let Some(status) = slot.as_ref() else {
        return "ещё не запускалась после старта процесса".to_string();
    };
    let ago = (Local::now() - status.at).num_seconds().max(0);
    format!(
        "{} · {} ({}с назад) · удалено {}, ошибок {}",
        if status.source.is_empty() {
            "неизвестно"
        } else {
            &status.source
        },
        status.at.format("%d.%m %H:%M:%S"),
        ago,
        status.removed,
        status.failed
    )
}

/// Полная очистка медиа админом. Порт `_clear_media_files_locked` (`admin_panel.py:478`).
pub fn clear_all_media(media_dir: &Path) -> CleanupResult {
    let mut removed = 0_usize;
    let mut failed = 0_usize;
    if !media_dir.exists() {
        return CleanupResult { removed, failed };
    }
    let mut directories: Vec<PathBuf> = Vec::new();

    let entries = match std::fs::read_dir(media_dir) {
        Ok(entries) => entries,
        Err(_) => {
            return CleanupResult {
                removed,
                failed: failed + 1,
            }
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            match std::fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(_) => failed += 1,
            }
        } else if path.is_dir() {
            directories.push(path);
        }
    }

    // Рекурсивно обходим вложенные директории (глубина вперёд).
    let mut index = 0;
    while index < directories.len() {
        let dir = directories[index].clone();
        index += 1;
        match std::fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() {
                        match std::fs::remove_file(&path) {
                            Ok(()) => removed += 1,
                            Err(_) => failed += 1,
                        }
                    } else if path.is_dir() {
                        directories.push(path);
                    }
                }
            }
            Err(_) => failed += 1,
        }
    }
    directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for dir in directories {
        let _ = std::fs::remove_dir(&dir);
    }

    CleanupResult { removed, failed }
}

/// Удаляет файлы старше `retention_days` по mtime. Порт `cleanup::cleanup_media`.
pub fn cleanup_by_retention(media_dir: &Path, retention_days: i64) -> CleanupResult {
    crate::bot::media::cleanup_media(media_dir, retention_days)
}

/// Проверка, что путь находится внутри media-каталога. Порт `/delmedia`.
pub fn safe_relative_path(media_dir: &Path, relative: &str) -> Option<PathBuf> {
    let root = std::fs::canonicalize(media_dir).ok()?;
    let mut normalized = PathBuf::new();
    for component in Path::new(relative).components() {
        match component {
            std::path::Component::Normal(part) => normalized.push(part),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            _ => return None,
        }
    }
    let target = root.join(normalized);
    if target.starts_with(&root) {
        Some(target)
    } else {
        None
    }
}

/// Возраст файла в днях — вспомогательная функция для тестов.
pub fn file_age_days(path: &Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let age = SystemTime::now().duration_since(modified).ok()?.as_secs();
    Some((age / 86400) as i64)
}
