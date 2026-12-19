use std::path::Path;

use serde::Serialize;
use sysinfo::{Disks, System};

use crate::config::Config;
use crate::db::Db;

/// Снимок метрик. Порт `metrics.py:8-29`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Metrics {
    pub bot_pid: u32,
    pub bot_rss_mb: f64,
    pub bot_cpu_pct: f64,
    pub ram_total_mb: u64,
    pub ram_used_mb: u64,
    pub ram_pct: f64,
    pub disk_total_gb: f64,
    pub disk_used_gb: f64,
    pub disk_free_gb: f64,
    pub users: i64,
    pub events: i64,
    pub cache: i64,
    pub media_files: i64,
    pub media_mb: f64,
}

/// Собирает метрики. Порт `metrics.py:8-29`.
pub async fn collect(config: &Config, db: Option<&Db>) -> Metrics {
    let mut system = System::new();
    system.refresh_memory();
    system.refresh_cpu_all();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let pid = find_bot_pid().unwrap_or_else(std::process::id);
    let process = sysinfo::Pid::from_u32(pid);
    let bot_rss_mb = system
        .process(process)
        .map(|process| process.memory() as f64 / 1024.0 / 1024.0)
        .unwrap_or(0.0);
    let bot_cpu_pct = system
        .process(process)
        .map(|process| process.cpu_usage() as f64)
        .unwrap_or(0.0);

    let ram_total_mb = system.total_memory() / 1024 / 1024;
    let ram_used_mb = system.used_memory() / 1024 / 1024;
    let ram_pct = if system.total_memory() > 0 {
        system.used_memory() as f64 / system.total_memory() as f64 * 100.0
    } else {
        0.0
    };

    let disk_path = if Path::new("/app/data").exists() {
        Path::new("/app/data").to_path_buf()
    } else {
        config.media_dir.clone()
    };
    let (disk_total_gb, disk_used_gb, disk_free_gb) = disk_usage(&disk_path);

    let mut users = 0;
    let mut events = 0;
    let mut cache = 0;
    if let Some(db) = db {
        let stats = db.get_stats().await;
        users = stats.total_users;
        events = stats.total_events;
        cache = db.cache_count().await;
    }

    let (media_files, media_mb) = media_usage(&config.media_dir);

    Metrics {
        bot_pid: pid,
        bot_rss_mb: round1(bot_rss_mb),
        bot_cpu_pct: round1(bot_cpu_pct),
        ram_total_mb,
        ram_used_mb,
        ram_pct: round1(ram_pct),
        disk_total_gb: round2(disk_total_gb),
        disk_used_gb: round2(disk_used_gb),
        disk_free_gb: round2(disk_free_gb),
        users,
        events,
        cache,
        media_files,
        media_mb: round1(media_mb),
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn disk_usage(path: &Path) -> (f64, f64, f64) {
    let disks = Disks::new_with_refreshed_list();
    for disk in &disks {
        if path.starts_with(disk.mount_point()) {
            let total = disk.total_space() as f64 / 1024.0 / 1024.0 / 1024.0;
            let free = disk.available_space() as f64 / 1024.0 / 1024.0 / 1024.0;
            return (total, total - free, free);
        }
    }
    (0.0, 0.0, 0.0)
}

fn media_usage(root: &Path) -> (i64, f64) {
    let mut files = 0_i64;
    let mut bytes = 0_i64;
    if !root.exists() {
        return (0, 0.0);
    }
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                files += 1;
                bytes += std::fs::metadata(&path)
                    .map(|m| m.len() as i64)
                    .unwrap_or(0);
            } else if path.is_dir() {
                dirs.push(path);
            }
        }
    }
    (files, bytes as f64 / 1024.0 / 1024.0)
}

/// Ищет PID запущенного бота по cmdline — порт поиска `run.py`/`bot.py` в `metrics.py`.
fn find_bot_pid() -> Option<u32> {
    let own = std::process::id();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let name = entry.file_name();
        let Ok(pid) = name.to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == own {
            continue;
        }
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let cmdline = String::from_utf8_lossy(&cmdline);
        if cmdline.contains("audio-decoder-bot") {
            return Some(pid);
        }
    }
    None
}

/// Форматирование `float` как в Python (`10.0`, а не `10`).
fn py_float(value: f64) -> String {
    let text = value.to_string();
    if text.contains('.') || text.contains('e') || text.contains('E') {
        text
    } else {
        format!("{text}.0")
    }
}

/// Порт CLI-режима `metrics.py` — печатает метрики построчно и выходит.
pub async fn print_cli(config: &Config, db: Option<&Db>) {
    let metrics = collect(config, db).await;
    if find_bot_pid().is_some() {
        println!("BOT_PID {}", metrics.bot_pid);
        println!("BOT_RSS_MB {}", py_float(metrics.bot_rss_mb));
        println!("BOT_CPU_PCT {}", py_float(metrics.bot_cpu_pct));
    } else {
        println!("BOT_PROC_NOT_FOUND");
    }
    println!("RAM_TOTAL_MB {}", metrics.ram_total_mb);
    println!("RAM_USED_MB {}", metrics.ram_used_mb);
    println!("RAM_PCT {}", py_float(metrics.ram_pct));
    println!("DISK_TOTAL_GB {}", py_float(metrics.disk_total_gb));
    println!("DISK_USED_GB {}", py_float(metrics.disk_used_gb));
    println!("DISK_FREE_GB {}", py_float(metrics.disk_free_gb));
    println!("USERS {}", metrics.users);
    println!("EVENTS {}", metrics.events);
    println!("CACHE {}", metrics.cache);
    println!("MEDIA_FILES {}", metrics.media_files);
    println!("MEDIA_MB {}", py_float(metrics.media_mb));
}

/// Axum-хендлер `GET /metrics` — JSON.
async fn metrics_handler(
    axum::extract::State(state): axum::extract::State<MetricsState>,
) -> axum::Json<Metrics> {
    let snapshot = collect(&state.config, state.db.as_deref()).await;
    axum::Json(snapshot)
}

#[derive(Clone)]
pub struct MetricsState {
    pub config: std::sync::Arc<Config>,
    pub db: Option<std::sync::Arc<Db>>,
}

pub fn router(state: MetricsState) -> axum::Router {
    axum::Router::new()
        .route("/metrics", axum::routing::get(metrics_handler))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_matches_python_round() {
        assert_eq!(round1(1.234), 1.2);
        assert_eq!(round2(1.235), 1.24);
    }

    #[test]
    fn missing_media_dir_yields_zero() {
        let dir = std::path::Path::new("/this/does/not/exist/opencode");
        assert_eq!(media_usage(dir), (0, 0.0));
    }
}
