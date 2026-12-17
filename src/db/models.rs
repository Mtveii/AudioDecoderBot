use chrono::{DateTime, FixedOffset, Utc};
use serde::Serialize;

/// МСК = UTC+3. Порт `stats.py:16`.
pub fn msk_offset() -> FixedOffset {
    FixedOffset::east_opt(3 * 3600).expect("valid MSK offset")
}

/// Текущее время в UTC в формате ISO-8601 — совпадает с
/// `datetime.now(timezone.utc).isoformat()` из Python.
pub fn now_iso() -> String {
    iso(Utc::now())
}

/// Формат ISO-8601, совпадающий с `datetime.isoformat()` из Python:
/// микросекунды опускаются, если они равны нулю.
pub fn iso(dt: DateTime<Utc>) -> String {
    if dt.timestamp_subsec_micros() == 0 {
        dt.format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
    } else {
        dt.format("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string()
    }
}

/// Форматирование времени в МСК: `%d.%m %H:%M`. Порт `stats.py:131`.
pub fn fmt_msk(iso: &str) -> String {
    match DateTime::parse_from_rfc3339(iso) {
        Ok(dt) => dt
            .with_timezone(&msk_offset())
            .format("%d.%m %H:%M")
            .to_string(),
        Err(_) => {
            // Python трактует naive datetime как UTC и переводит в МСК.
            match chrono::NaiveDateTime::parse_from_str(iso, "%Y-%m-%dT%H:%M:%S")
                .or_else(|_| chrono::NaiveDateTime::parse_from_str(iso, "%Y-%m-%dT%H:%M:%S%.f"))
                .or_else(|_| chrono::NaiveDateTime::parse_from_str(iso, "%Y-%m-%d %H:%M:%S"))
            {
                Ok(naive) => naive
                    .and_utc()
                    .with_timezone(&msk_offset())
                    .format("%d.%m %H:%M")
                    .to_string(),
                Err(_) => iso.chars().take(16).collect(),
            }
        }
    }
}

/// Сводка для админки. Порт `stats.py:140`.
#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    pub total_users: i64,
    pub total_events: i64,
    pub today: i64,
    pub week: i64,
}

/// Строка рейтинга пользователей. Порт `stats.py:169`.
#[derive(Debug, Clone, Serialize)]
pub struct UserRow {
    pub user_id: String,
    pub username: Option<String>,
    pub first_name: Option<String>,
    pub lang: Option<String>,
    pub tone: bool,
    pub last_seen: String,
    pub total: i64,
    pub tier: String,
    pub blocked: bool,
}

/// Профиль пользователя. Порт `stats.py:197`.
#[derive(Debug, Clone, Serialize)]
pub struct UserProfile {
    pub user_id: String,
    pub username: Option<String>,
    pub first_name: Option<String>,
    pub lang: Option<String>,
    pub tone: bool,
    pub first_seen: String,
    pub last_seen: String,
    pub total: i64,
    pub tier: String,
    pub blocked: bool,
    pub events_in_retention: i64,
    pub today: i64,
    pub week: i64,
    pub media_count: i64,
}

/// Строка ленты последних событий. Порт `stats.py:242`.
#[derive(Debug, Clone, Serialize)]
pub struct FeedRow {
    pub created: String,
    pub user_id: Option<String>,
    pub username: Option<String>,
    pub first_name: Option<String>,
    pub media: Option<String>,
    pub lang: Option<String>,
    pub tone: bool,
    pub preview: Option<String>,
    pub file_id: Option<String>,
    pub local_path: Option<String>,
}

/// Строка истории конкретного пользователя. Порт `stats.py:263`.
#[derive(Debug, Clone, Serialize)]
pub struct HistoryRow {
    pub created: String,
    pub media: Option<String>,
    pub lang: Option<String>,
    pub tone: bool,
    pub preview: Option<String>,
    pub file_id: Option<String>,
    pub local_path: Option<String>,
    pub event_id: i64,
}

/// Строка списка сохранённых медиа. Порт `stats.py:291`.
#[derive(Debug, Clone, Serialize)]
pub struct MediaRow {
    pub event_id: i64,
    pub created: String,
    pub media: Option<String>,
    pub preview: Option<String>,
    pub file_id: Option<String>,
    pub local_path: Option<String>,
    pub file_size: Option<i64>,
    pub duration: Option<f64>,
}

/// Событие для скачивания. Порт `stats.py:321`.
#[derive(Debug, Clone, Serialize)]
pub struct EventRow {
    pub event_id: i64,
    pub user_id: Option<String>,
    pub chat_id: Option<String>,
    pub media: Option<String>,
    pub file_id: Option<String>,
    pub local_path: Option<String>,
    pub preview: Option<String>,
    pub created: String,
}

/// Строка топа за неделю. Порт `stats.py:403`.
#[derive(Debug, Clone, Serialize)]
pub struct TopRow {
    pub username: Option<String>,
    pub first_name: Option<String>,
    pub user_id: Option<String>,
    pub cnt: i64,
}

/// Результат очистки по retention. Порт `stats.py:357`.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct PruneResult {
    pub events: i64,
    pub cache: i64,
}

/// Тиры лимита запросов. Порт `stats.py:486`.
pub const USER_LIMIT_TIERS: [&str; 3] = ["standard", "boosted", "unlimited"];

/// Экранирование ячейки CSV от formula injection. Порт `stats.py:467`.
pub fn safe_csv_cell(value: &str) -> String {
    let text = value;
    if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_cells_are_safe_for_spreadsheet_formulas() {
        assert_eq!(safe_csv_cell("=SUM(A1:A2)"), "'=SUM(A1:A2)");
        assert_eq!(safe_csv_cell("ordinary text"), "ordinary text");
        assert_eq!(safe_csv_cell("+1"), "'+1");
        assert_eq!(safe_csv_cell("-1"), "'-1");
        assert_eq!(safe_csv_cell("@x"), "'@x");
    }

    #[test]
    fn fmt_msk_converts_utc_to_msk() {
        assert_eq!(fmt_msk("2026-09-12T10:00:00+00:00"), "12.09 13:00");
    }

    #[test]
    fn fmt_msk_falls_back_to_raw_prefix() {
        assert_eq!(fmt_msk("not-a-date"), "not-a-date");
    }

    #[test]
    fn now_iso_uses_utc_offset_format() {
        let now = now_iso();
        assert!(now.ends_with("+00:00"), "unexpected format: {now}");
    }
}
