use std::path::Path;
use std::time::Instant;

use sysinfo::{Disks, System};

use crate::bot::state::BotState;
use crate::db::Db;

/// Момент запуска процесса — порт `BOT_START_TIME` (`bot.py:15`).
pub static START_TIME: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn html(value: Option<&str>) -> String {
    escape_html(value.unwrap_or_default())
}

/// Порт `_html` (`admin_panel.py:17`) — `html.escape(..., quote=False)`.
pub fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn fmt_duration(seconds: u64) -> String {
    let days = seconds / 86400;
    let hours = (seconds % 86400) / 3600;
    let minutes = (seconds % 3600) / 60;
    format!("{days}д {hours}ч {minutes}м")
}

fn cgroup_memory() -> String {
    let pairs = [
        ("/sys/fs/cgroup/memory.current", "/sys/fs/cgroup/memory.max"),
        (
            "/sys/fs/cgroup/memory/memory.usage_in_bytes",
            "/sys/fs/cgroup/memory/memory.limit_in_bytes",
        ),
    ];
    for (current_path, limit_path) in pairs {
        let Ok(current_raw) = std::fs::read_to_string(current_path) else {
            continue;
        };
        let Ok(limit_raw) = std::fs::read_to_string(limit_path) else {
            continue;
        };
        let Ok(current) = current_raw.trim().parse::<f64>() else {
            continue;
        };
        let limit = limit_raw.trim().parse::<f64>().unwrap_or(0.0);
        if limit <= 0.0 {
            continue;
        }
        let mb = 1024.0 * 1024.0;
        return format!(
            "{:.0} / {:.0} MB ({:.1}%)",
            current / mb,
            limit / mb,
            current / limit * 100.0
        );
    }
    "лимит контейнера н/д".to_string()
}

fn health_text(port: u16) -> String {
    match std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        std::time::Duration::from_millis(250),
    ) {
        Ok(_) => format!("доступен на :{port}"),
        Err(_) => format!("НЕ отвечает на :{port}"),
    }
}

fn media_stats(root: &Path, max_bytes: i64) -> (i64, i64, Option<String>) {
    let mut files = 0_i64;
    let mut bytes = 0_i64;
    if !root.exists() {
        return (0, 0, None);
    }
    let mut error = None;
    for entry in walkdir(root) {
        match entry {
            Ok(path) => {
                if path.is_file() {
                    files += 1;
                    bytes += std::fs::metadata(&path)
                        .map(|m| m.len() as i64)
                        .unwrap_or(0);
                }
            }
            Err(message) => {
                let kind = if message.to_lowercase().contains("permission") {
                    "PermissionError"
                } else {
                    "OSError"
                };
                error = Some(kind.to_string());
            }
        }
    }
    let _ = max_bytes;
    (files, bytes, error)
}

fn walkdir(root: &Path) -> Vec<Result<std::path::PathBuf, String>> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        out.push(Ok(path.clone()));
        if path.is_dir() {
            out.extend(walkdir(&path));
        }
    }
    out
}

fn disk_text(path: &Path) -> String {
    let disks = Disks::new_with_refreshed_list();
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut result = "н/д (FileNotFoundError)".to_string();
    for disk in &disks {
        if resolved.starts_with(disk.mount_point()) {
            let total = disk.total_space() as f64 / 1024.0 / 1024.0 / 1024.0;
            let free = disk.available_space() as f64 / 1024.0 / 1024.0 / 1024.0;
            let used = disk.total_space() as f64 / 1024.0 / 1024.0 / 1024.0 - free;
            let percent = if total > 0.0 {
                used / total * 100.0
            } else {
                0.0
            };
            result = format!("{percent:.1}% занято, свободно {free:.2} / {total:.2} GB");
            break;
        }
    }
    result
}

fn db_size(path: &Path) -> (i64, bool) {
    if !path.is_file() {
        return (0, false);
    }
    let mut total = 0_i64;
    for suffix in ["", "-wal", "-shm"] {
        let candidate = if suffix.is_empty() {
            path.to_path_buf()
        } else {
            Path::new(&format!("{}{}", path.display(), suffix)).to_path_buf()
        };
        if let Ok(meta) = std::fs::metadata(candidate) {
            total += meta.len() as i64;
        }
    }
    (total, true)
}

/// Порт `get_bot_status` (`admin_panel.py:34-195`).
pub async fn get_bot_status(state: &BotState, db: Option<&Db>) -> Result<String, std::io::Error> {
    let mut lines = Vec::new();

    let host = hostname();
    let started = START_TIME.get().copied().unwrap_or_else(Instant::now);
    let uptime = fmt_duration(started.elapsed().as_secs());

    let mut system = System::new();
    system.refresh_memory();
    system.refresh_cpu_all();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let pid = std::process::id();
    let pid = std::process::id();
    let process = sysinfo::Pid::from_u32(pid);
    let proc_cpu = system.process(process).map(|proc| proc.cpu_usage() as f64);
    let proc_memory = system.process(process).map(|proc| proc.memory());
    let thread_count = process_thread_count().unwrap_or_else(num_cpus::get);
    let proc_state = system
        .process(process)
        .map(|proc| process_state(proc.status()).to_string())
        .unwrap_or_else(|| "н/д".to_string());

    let mode = state.config.effective_mode().to_string();
    let ffmpeg = crate::stt::ffmpeg::ffmpeg_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "НЕ НАЙДЕН".to_string());

    let stats = match db {
        Some(db) => Some(db.get_stats().await),
        None => None,
    };
    let blocked_count = match db {
        Some(db) => Some(db.list_blocked().await.len()),
        None => None,
    };

    let active = *state.active_requests.lock().await;

    let media_dir = &state.config.media_dir;
    let (media_files, media_bytes, media_error) =
        media_stats(media_dir, state.config.max_media_storage_bytes());
    let max_media_bytes = state.config.max_media_storage_bytes().max(1);
    let media_percent = media_bytes as f64 / max_media_bytes as f64 * 100.0;

    let db_path = &state.config.usage_db_path;
    let (db_bytes, db_exists) = db_size(db_path);
    let db_state = if !db_exists {
        "файл отсутствует".to_string()
    } else {
        "файл доступен".to_string()
    };

    let disk_path = if Path::new("/app/data").exists() {
        Path::new("/app/data").to_path_buf()
    } else {
        media_dir.clone()
    };
    let disk = disk_text(&disk_path);

    let cleanup = crate::bot::cleanup::last_status().await;
    let cleanup_html = escape_html(&cleanup);

    let mut media_line = format!(
        "Медиа: {media_files} файлов, {:.1} / {} MB ({media_percent:.1}% квоты)",
        media_bytes as f64 / 1024.0 / 1024.0,
        state.config.max_media_storage_mb
    );
    if let Some(error) = media_error {
        media_line.push_str(&format!(" · ошибка обхода: {}", escape_html(&error)));
    }

    lines.push("🤖 <b>Подробный статус бота / хостинга</b>".to_string());
    lines.push(format!(
        "Хост: <code>{}</code> · PID: {pid} · процесс: {}",
        html(Some(&host)),
        html(Some(&proc_state))
    ));
    lines.push(format!(
        "Rust {} · ОС: {}",
        html(Some(env!("CARGO_PKG_VERSION"))),
        html(Some(match std::env::consts::OS {
            "linux" => "Linux",
            "macos" => "Darwin",
            "windows" => "Windows",
            other => other,
        }))
    ));
    lines.push(format!("Время работы: {uptime}"));
    lines.push(format!(
        "Health endpoint: {}",
        health_text(state.config.port)
    ));
    lines.push(format!(
        "Режим STT: {} · ffmpeg: {}",
        html(Some(&mode)),
        html(Some(&ffmpeg))
    ));
    lines.push(format!(
        "ADMIN_IDS задан: {}",
        if state.config.admin_ids.is_empty() {
            "НЕТ"
        } else {
            "да"
        }
    ));
    lines.push(String::new());

    lines.push("⚡ <b>Работа бота</b>".to_string());
    let response_times = state.response_times.lock().await.clone();
    let (last_rt, avg_rt, min_rt, max_rt, count) = if response_times.is_empty() {
        (0.0, 0.0, 0.0, 0.0, 0usize)
    } else {
        (
            *response_times.back().expect("non-empty"),
            response_times.iter().sum::<f64>() / response_times.len() as f64,
            response_times.iter().copied().fold(f64::INFINITY, f64::min),
            response_times
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max),
            response_times.len(),
        )
    };
    let request_errors = *state.request_errors.lock().await;
    let last_request = *state.last_request_at.lock().await;
    let last_activity = match last_request {
        Some(at) => {
            let ago = chrono::Utc::now()
                .signed_duration_since(at)
                .num_seconds()
                .max(0);
            if ago < 3600 {
                format!("{ago}с назад")
            } else {
                at.with_timezone(&chrono::Local)
                    .format("%d.%m %H:%M")
                    .to_string()
            }
        }
        None => "нет запросов".to_string(),
    };

    lines.push(format!("Активных запросов: {active}"));
    lines.push(format!(
        "Последний: {last_rt:.1}с | среднее (посл. {count}): {avg_rt:.1}с"
    ));
    lines.push(format!("Мин/макс: {min_rt:.1}с / {max_rt:.1}с"));
    lines.push(format!("Ошибок за сессию: {request_errors}"));
    lines.push(format!("Последняя активность: {last_activity}"));
    lines.push(format!(
        "CPU процесса: {} · RSS: {} · Потоков: {}",
        proc_cpu
            .map(|value| format!("{value:.1}%"))
            .unwrap_or_else(|| "н/д".to_string()),
        proc_memory
            .map(|value| format!("{:.1} MB", value as f64 / 1024.0 / 1024.0))
            .unwrap_or_else(|| "н/д".to_string()),
        thread_count
    ));
    lines.push(format!("Память контейнера: {}", cgroup_memory()));
    lines.push(String::new());

    lines.push("📊 <b>Пользователи/события</b>".to_string());
    lines.push(format!("База: {}", html(Some(&db_state))));
    lines.push(format!(
        "Юзеров: {}",
        stats
            .as_ref()
            .map(|s| s.total_users.to_string())
            .unwrap_or_else(|| "н/д".to_string())
    ));
    lines.push(format!(
        "Событий сегодня/за {}д: {} / {}",
        state.config.event_retention_days,
        stats
            .as_ref()
            .map(|s| s.today.to_string())
            .unwrap_or_else(|| "н/д".to_string()),
        stats
            .as_ref()
            .map(|s| s.total_events.to_string())
            .unwrap_or_else(|| "н/д".to_string())
    ));
    lines.push(format!(
        "За 7 дней: {}",
        stats
            .as_ref()
            .map(|s| s.week.to_string())
            .unwrap_or_else(|| "н/д".to_string())
    ));
    lines.push(format!(
        "Заблокировано: {}",
        blocked_count
            .map(|value| value.to_string())
            .unwrap_or_else(|| "н/д".to_string())
    ));
    lines.push(String::new());

    lines.push("🖥 <b>Хранилище хостинга</b>".to_string());
    lines.push(format!(
        "Путь media: <code>{}</code>",
        html(Some(&media_dir.display().to_string()))
    ));
    lines.push(media_line);
    lines.push(format!(
        "SQLite: <code>{}</code> · {:.2} MB",
        html(Some(&db_path.display().to_string())),
        db_bytes as f64 / 1024.0 / 1024.0
    ));
    lines.push(format!(
        "Файловая система <code>{}</code>: {disk}",
        html(Some(&disk_path.display().to_string()))
    ));
    lines.push(format!(
        "Срок хранения медиа: {} дней · автоочистка: запуск при старте и далее раз в 24 часа",
        state.config.media_retention_days
    ));
    lines.push(format!("Последняя очистка: {cleanup_html}"));
    lines.push(String::new());
    lines.push(
        "ℹ️ CPU/RAM процесса контейнера; disk — файловая система volume/runtime.".to_string(),
    );

    Ok(lines.join("\n"))
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .map(|value| value.trim().to_string())
        .unwrap_or_else(|_| std::env::var("HOSTNAME").unwrap_or_else(|_| "н/д".to_string()))
        .trim()
        .to_string()
}
/// Порт `psutil.Process.status()` — имена состояний процесса.
fn process_state(status: sysinfo::ProcessStatus) -> &'static str {
    match status {
        sysinfo::ProcessStatus::Idle => "idle",
        sysinfo::ProcessStatus::Run => "running",
        sysinfo::ProcessStatus::Sleep => "sleeping",
        sysinfo::ProcessStatus::Stop => "stopped",
        sysinfo::ProcessStatus::Zombie => "zombie",
        sysinfo::ProcessStatus::Tracing => "tracing-stop",
        sysinfo::ProcessStatus::Dead => "dead",
        sysinfo::ProcessStatus::Wakekill => "wake-kill",
        sysinfo::ProcessStatus::Waking => "waking",
        sysinfo::ProcessStatus::Parked => "parked",
        sysinfo::ProcessStatus::UninterruptibleDiskSleep => "disk-sleep",
        _ => "н/д",
    }
}

/// Число потоков процесса из `/proc/self/status`. Порт `proc.num_threads()`.
fn process_thread_count() -> Option<usize> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(value) = line.strip_prefix("Threads:") {
            return value.trim().parse().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_escape_matches_python_quote_false() {
        assert_eq!(escape_html("a<b>&c"), "a&lt;b&gt;&amp;c");
        assert_eq!(escape_html("\"quoted\""), "\"quoted\"");
    }

    #[test]
    fn duration_format_drops_seconds() {
        assert_eq!(fmt_duration(0), "0д 0ч 0м");
        assert_eq!(fmt_duration(90061), "1д 1ч 1м");
    }

    #[test]
    fn cgroup_memory_handles_missing_files() {
        // На хост-машине файлы cgroup могут отсутствовать — функция не должна падать.
        let _ = cgroup_memory();
    }
}
