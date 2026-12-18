pub mod models;

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{AssertSqlSafe, Row, SqlitePool};

use crate::error::AppError;
pub use models::UserProfile;
use models::{
    fmt_msk, iso, now_iso, safe_csv_cell, EventRow, FeedRow, HistoryRow, MediaRow, PruneResult,
    Stats, TopRow, UserRow, USER_LIMIT_TIERS,
};

/// База аналитики. Порт `stats.py`.
#[derive(Debug, Clone)]
pub struct Db {
    pool: SqlitePool,
    path: PathBuf,
}

impl Db {
    /// Открывает базу, создаёт схему и накатывает недостающие колонки.
    /// Порт `stats.py:40` (`init_db`) + `stats.py:26` (`_ensure_columns`).
    pub async fn connect(path: &Path) -> Result<Self, AppError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }

        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(Duration::from_secs(5))
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(options)
            .await?;

        sqlx::migrate!("./db/migrations").run(&pool).await?;
        ensure_columns(&pool).await?;

        let total_users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&pool)
            .await
            .unwrap_or(0);
        tracing::info!(path = %path.display(), users = total_users, "stats DB ready");

        Ok(Db {
            pool,
            path: path.to_path_buf(),
        })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Порт `stats.py:124` — запись события и обновление счётчика пользователя.
    #[allow(clippy::too_many_arguments)]
    pub async fn log_event(
        &self,
        user_id: i64,
        username: Option<&str>,
        first_name: Option<&str>,
        chat_id: i64,
        chat_type: &str,
        media_type: &str,
        lang_used: Option<&str>,
        tone_used: bool,
        text: &str,
        file_id: Option<&str>,
        local_path: Option<&str>,
        file_size: Option<i64>,
        duration: Option<f64>,
        tg_message_id: Option<i64>,
    ) {
        let now = now_iso();
        let preview: String = text.chars().take(150).collect();
        let preview = preview.replace('\n', " ").trim().to_string();
        let uid = user_id.to_string();
        let lang = lang_used.unwrap_or("auto").to_string();
        let tone = i64::from(tone_used);

        let result = async {
            let row: Option<(i64,)> = sqlx::query_as("SELECT total FROM users WHERE user_id = ?")
                .bind(&uid)
                .fetch_optional(&self.pool)
                .await?;

            match row {
                Some(_) => {
                    sqlx::query(
                        "UPDATE users SET username = ?, first_name = ?, lang = ?, tone = ?, \
                         last_seen = ?, total = total + 1 WHERE user_id = ?",
                    )
                    .bind(username)
                    .bind(first_name)
                    .bind(&lang)
                    .bind(tone)
                    .bind(&now)
                    .bind(&uid)
                    .execute(&self.pool)
                    .await?;
                }
                None => {
                    sqlx::query(
                        "INSERT INTO users (user_id, username, first_name, lang, tone, first_seen, last_seen, total) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, 1)",
                    )
                    .bind(&uid)
                    .bind(username)
                    .bind(first_name)
                    .bind(&lang)
                    .bind(tone)
                    .bind(&now)
                    .bind(&now)
                    .execute(&self.pool)
                    .await?;
                }
            }

            sqlx::query(
                "INSERT INTO events (user_id, chat_id, chat_type, media_type, lang_used, tone_used, \
                 text_preview, created_at, file_id, local_path, file_size, duration, tg_message_id) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&uid)
            .bind(chat_id.to_string())
            .bind(chat_type)
            .bind(media_type)
            .bind(&lang)
            .bind(tone)
            .bind(&preview)
            .bind(&now)
            .bind(file_id)
            .bind(local_path)
            .bind(file_size)
            .bind(duration)
            .bind(tg_message_id.map(|id| id.to_string()))
            .execute(&self.pool)
            .await?;
            Ok::<(), sqlx::Error>(())
        }
        .await;

        if let Err(err) = result {
            tracing::warn!(error = %err, "stats log failed");
        }
    }

    /// Порт `stats.py:140`.
    pub async fn get_stats(&self) -> Stats {
        let today_utc = iso(Utc::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .unwrap_or_default()
            .and_utc());
        let week_utc = iso(Utc::now() - ChronoDuration::days(7));

        let total_users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);
        let total_events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);
        let today: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE created_at >= ?")
            .bind(today_utc.clone())
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);
        let week: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE created_at >= ?")
            .bind(week_utc)
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);

        Stats {
            total_users,
            total_events,
            today,
            week,
        }
    }

    /// Порт `stats.py:153` — количество событий пользователя за сегодня (UTC).
    /// Количество записей в transcript_cache. Порт `metrics.py:26`.
    pub async fn cache_count(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM transcript_cache")
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0)
    }

    pub async fn get_daily_count(&self, user_id: i64) -> i64 {
        let today_utc = iso(Utc::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .unwrap_or_default()
            .and_utc());
        sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE user_id = ? AND created_at >= ?")
            .bind(user_id.to_string())
            .bind(&today_utc)
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0)
    }

    /// Порт `stats.py:169` — страница рейтинга пользователей.
    pub async fn get_users_page(&self, page: i64, per: i64, order: &str) -> (Vec<UserRow>, i64) {
        let page = page.max(0);
        let per = per.clamp(1, 50);
        let order_sql = if order == "least" { "ASC" } else { "DESC" };
        let sql = format!(
            "SELECT u.user_id, u.username, u.first_name, u.lang, u.tone, u.last_seen, u.total, \
             COALESCE(l.tier, 'standard'), b.user_id IS NOT NULL \
             FROM users u \
             LEFT JOIN user_limits l ON l.user_id = u.user_id \
             LEFT JOIN blocked_users b ON b.user_id = u.user_id \
             ORDER BY u.total {order_sql}, u.last_seen DESC \
             LIMIT ? OFFSET ?"
        );

        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);

        // `order_sql` собран из фиксированного набора ASC/DESC — инъекция невозможна.
        let rows = sqlx::query(AssertSqlSafe(sql))
            .bind(per)
            .bind(page * per)
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default();

        let rows = rows
            .into_iter()
            .map(|row| UserRow {
                user_id: row.get::<Option<String>, _>(0).unwrap_or_default(),
                username: row.get(1),
                first_name: row.get(2),
                lang: row.get(3),
                tone: row.get::<Option<i64>, _>(4).unwrap_or(0) != 0,
                last_seen: fmt_msk(&row.get::<Option<String>, _>(5).unwrap_or_default()),
                total: row.get::<Option<i64>, _>(6).unwrap_or(0),
                tier: row
                    .get::<Option<String>, _>(7)
                    .unwrap_or_else(|| "standard".into()),
                blocked: row.get::<Option<i64>, _>(8).unwrap_or(0) != 0,
            })
            .collect();

        (rows, total)
    }

    /// Порт `stats.py:197`.
    pub async fn get_user_profile(&self, user_id: &str) -> Option<UserProfile> {
        let row = sqlx::query(
            "SELECT u.user_id, u.username, u.first_name, u.lang, u.tone, u.first_seen, \
             u.last_seen, u.total, COALESCE(l.tier, 'standard'), b.user_id IS NOT NULL \
             FROM users u \
             LEFT JOIN user_limits l ON l.user_id = u.user_id \
             LEFT JOIN blocked_users b ON b.user_id = u.user_id \
             WHERE u.user_id = ?",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()?;

        let now = Utc::now();
        let today = iso(now
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .unwrap_or_default()
            .and_utc());
        let week = iso(now - ChronoDuration::days(7));

        let counts = sqlx::query(
            "SELECT COUNT(*), \
             SUM(CASE WHEN created_at >= ? THEN 1 ELSE 0 END), \
             SUM(CASE WHEN created_at >= ? THEN 1 ELSE 0 END), \
             SUM(CASE WHEN file_id IS NOT NULL OR local_path IS NOT NULL THEN 1 ELSE 0 END) \
             FROM events WHERE user_id = ?",
        )
        .bind(&today)
        .bind(&week)
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
        .ok()?;

        Some(UserProfile {
            user_id: row.get::<Option<String>, _>(0).unwrap_or_default(),
            username: row.get(1),
            first_name: row.get(2),
            lang: row.get(3),
            tone: row.get::<Option<i64>, _>(4).unwrap_or(0) != 0,
            first_seen: row
                .get::<Option<String>, _>(5)
                .map(|value| fmt_msk(&value))
                .unwrap_or_else(|| "н/д".into()),
            last_seen: row
                .get::<Option<String>, _>(6)
                .map(|value| fmt_msk(&value))
                .unwrap_or_else(|| "н/д".into()),
            total: row.get::<Option<i64>, _>(7).unwrap_or(0),
            tier: row
                .get::<Option<String>, _>(8)
                .unwrap_or_else(|| "standard".into()),
            blocked: row.get::<Option<i64>, _>(9).unwrap_or(0) != 0,
            events_in_retention: counts.get::<Option<i64>, _>(0).unwrap_or(0),
            today: counts.get::<Option<i64>, _>(1).unwrap_or(0),
            week: counts.get::<Option<i64>, _>(2).unwrap_or(0),
            media_count: counts.get::<Option<i64>, _>(3).unwrap_or(0),
        })
    }

    /// Порт `stats.py:242`.
    pub async fn get_feed_page(&self, page: i64, per: i64) -> (Vec<FeedRow>, i64) {
        let page = page.max(0);
        let per = per.clamp(1, 50);

        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);

        let rows = sqlx::query(
            "SELECT e.created_at, e.user_id, u.username, u.first_name, e.media_type, e.lang_used, \
             e.tone_used, e.text_preview, e.file_id, e.local_path \
             FROM events e LEFT JOIN users u ON e.user_id = u.user_id \
             ORDER BY e.created_at DESC LIMIT ? OFFSET ?",
        )
        .bind(per)
        .bind(page * per)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        let rows = rows
            .into_iter()
            .map(|row| FeedRow {
                created: fmt_msk(&row.get::<Option<String>, _>(0).unwrap_or_default()),
                user_id: row.get(1),
                username: row.get(2),
                first_name: row.get(3),
                media: row.get(4),
                lang: row.get(5),
                tone: row.get::<Option<i64>, _>(6).unwrap_or(0) != 0,
                preview: row.get(7),
                file_id: row.get(8),
                local_path: row.get(9),
            })
            .collect();

        (rows, total)
    }

    /// Порт `stats.py:263`. Идентификатор может быть `@username`.
    pub async fn get_history(&self, user_id: &str, page: i64, per: i64) -> (Vec<HistoryRow>, i64) {
        let page = page.max(0);
        let per = per.clamp(1, 50);

        let target_id = match self.resolve_user_id(user_id).await {
            Some(id) => id,
            None => return (Vec::new(), 0),
        };

        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE user_id = ?")
            .bind(&target_id)
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);

        let rows = sqlx::query(
            "SELECT created_at, media_type, lang_used, tone_used, text_preview, file_id, local_path, id \
             FROM events WHERE user_id = ? ORDER BY created_at DESC LIMIT ? OFFSET ?",
        )
        .bind(&target_id)
        .bind(per)
        .bind(page * per)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        let rows = rows
            .into_iter()
            .map(|row| HistoryRow {
                created: fmt_msk(&row.get::<Option<String>, _>(0).unwrap_or_default()),
                media: row.get(1),
                lang: row.get(2),
                tone: row.get::<Option<i64>, _>(3).unwrap_or(0) != 0,
                preview: row.get(4),
                file_id: row.get(5),
                local_path: row.get(6),
                event_id: row.get::<Option<i64>, _>(7).unwrap_or(0),
            })
            .collect();

        (rows, total)
    }

    /// Порт `stats.py:291` — только записи, где есть file_id или local_path.
    pub async fn get_media_for_user(
        &self,
        user_id: &str,
        page: i64,
        per: i64,
    ) -> (Vec<MediaRow>, i64) {
        let page = page.max(0);
        let per = per.clamp(1, 50);

        let target_id = match self.resolve_user_id(user_id).await {
            Some(id) => id,
            None => return (Vec::new(), 0),
        };

        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE user_id = ? AND (file_id IS NOT NULL OR local_path IS NOT NULL)",
        )
        .bind(&target_id)
        .fetch_one(&self.pool)
        .await
        .unwrap_or(0);

        let rows = sqlx::query(
            "SELECT id, created_at, media_type, text_preview, file_id, local_path, file_size, duration \
             FROM events WHERE user_id = ? AND (file_id IS NOT NULL OR local_path IS NOT NULL) \
             ORDER BY created_at DESC LIMIT ? OFFSET ?",
        )
        .bind(&target_id)
        .bind(per)
        .bind(page * per)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        let rows = rows
            .into_iter()
            .map(|row| MediaRow {
                event_id: row.get::<Option<i64>, _>(0).unwrap_or(0),
                created: fmt_msk(&row.get::<Option<String>, _>(1).unwrap_or_default()),
                media: row.get(2),
                preview: row.get(3),
                file_id: row.get(4),
                local_path: row.get(5),
                file_size: row.get(6),
                duration: row.get(7),
            })
            .collect();

        (rows, total)
    }

    /// Порт `stats.py:321`.
    pub async fn get_event(&self, event_id: i64) -> Option<EventRow> {
        let row = sqlx::query(
            "SELECT id, user_id, chat_id, media_type, file_id, local_path, text_preview, created_at \
             FROM events WHERE id = ?",
        )
        .bind(event_id)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()?;

        Some(EventRow {
            event_id: row.get::<Option<i64>, _>(0).unwrap_or(0),
            user_id: row.get(1),
            chat_id: row.get(2),
            media: row.get(3),
            file_id: row.get(4),
            local_path: row.get(5),
            preview: row.get(6),
            created: fmt_msk(&row.get::<Option<String>, _>(7).unwrap_or_default()),
        })
    }

    /// Порт `stats.py:332`.
    pub async fn get_cached(&self, file_id: &str, lang: Option<&str>) -> Option<String> {
        sqlx::query_scalar("SELECT text FROM transcript_cache WHERE file_id = ? AND lang = ?")
            .bind(file_id)
            .bind(lang.unwrap_or("auto"))
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
    }

    /// Порт `stats.py:344`.
    pub async fn put_cached(&self, file_id: &str, lang: Option<&str>, text: &str) {
        let result = sqlx::query(
            "INSERT OR REPLACE INTO transcript_cache (file_id, lang, text, created_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(file_id)
        .bind(lang.unwrap_or("auto"))
        .bind(text)
        .bind(now_iso())
        .execute(&self.pool)
        .await;

        if let Err(err) = result {
            tracing::warn!(error = %err, "cache put failed");
        }
    }

    /// Порт `stats.py:357` — очистка событий и кэша по retention.
    pub async fn prune_expired_data(
        &self,
        event_retention_days: i64,
        cache_retention_days: i64,
        max_cache_entries: i64,
    ) -> Result<PruneResult, AppError> {
        if event_retention_days < 1 || cache_retention_days < 1 || max_cache_entries < 1 {
            return Err(AppError::Other(
                "Retention days and cache entry limit must be positive".to_string(),
            ));
        }

        let now = Utc::now();
        let event_cutoff = iso(now - ChronoDuration::days(event_retention_days));
        let cache_cutoff = iso(now - ChronoDuration::days(cache_retention_days));

        let events = sqlx::query("DELETE FROM events WHERE created_at < ?")
            .bind(&event_cutoff)
            .execute(&self.pool)
            .await?
            .rows_affected() as i64;

        let cache_age = sqlx::query("DELETE FROM transcript_cache WHERE created_at < ?")
            .bind(&cache_cutoff)
            .execute(&self.pool)
            .await?
            .rows_affected() as i64;

        let cache_limit = sqlx::query(
            "DELETE FROM transcript_cache WHERE rowid IN ( \
             SELECT rowid FROM transcript_cache ORDER BY created_at DESC LIMIT -1 OFFSET ?)",
        )
        .bind(max_cache_entries)
        .execute(&self.pool)
        .await?
        .rows_affected() as i64;

        let result = PruneResult {
            events: events.max(0),
            cache: cache_age.max(0) + cache_limit.max(0),
        };

        if result.events > 0 || result.cache > 0 {
            tracing::info!(
                events = result.events,
                cache = result.cache,
                "database retention cleanup removed"
            );
        }
        Ok(result)
    }

    /// Порт `stats.py:403`.
    pub async fn get_top_week(&self, limit: i64) -> Vec<TopRow> {
        let limit = limit.clamp(1, 50);
        let week_utc = iso(Utc::now() - ChronoDuration::days(7));

        let rows = sqlx::query(
            "SELECT u.username, u.first_name, u.user_id, COUNT(e.id) AS cnt \
             FROM events e JOIN users u ON e.user_id = u.user_id \
             WHERE e.created_at >= ? GROUP BY e.user_id ORDER BY cnt DESC LIMIT ?",
        )
        .bind(week_utc)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        rows.into_iter()
            .map(|row| TopRow {
                username: row.get(0),
                first_name: row.get(1),
                user_id: row.get(2),
                cnt: row.get::<Option<i64>, _>(3).unwrap_or(0),
            })
            .collect()
    }

    /// Порт `stats.py:421` — выгрузка в CSV с защитой от formula injection.
    pub async fn export_csv(&self, user_id: Option<&str>, limit: i64) -> Result<PathBuf, AppError> {
        let limit = limit.clamp(1, 1000);

        let mut safe_uid: Option<String> = None;
        if let Some(uid) = user_id.filter(|value| !value.is_empty() && *value != "all") {
            if let Some(uname) = uid.strip_prefix('@') {
                let uname = uname.to_lowercase();
                if is_valid_username(&uname) {
                    let resolved = self.resolve_user_id(uid).await;
                    safe_uid = resolved.filter(|value| {
                        !value.is_empty() && value.chars().all(|c| c.is_ascii_digit())
                    });
                }
            } else if uid.chars().all(|c| c.is_ascii_digit()) {
                safe_uid = Some(uid.to_string());
            }
        }

        let (rows, fname_uid): (Vec<sqlx::sqlite::SqliteRow>, String) = match &safe_uid {
            Some(target) => {
                let rows = sqlx::query(
                    "SELECT created_at, user_id, chat_id, media_type, lang_used, tone_used, text_preview, file_id \
                     FROM events WHERE user_id = ? ORDER BY created_at DESC LIMIT ?",
                )
                .bind(target)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?;
                (rows, target.clone())
            }
            None => {
                let rows = sqlx::query(
                    "SELECT created_at, user_id, chat_id, media_type, lang_used, tone_used, text_preview, file_id \
                     FROM events ORDER BY created_at DESC LIMIT ?",
                )
                .bind(limit)
                .fetch_all(&self.pool)
                .await?;
                (rows, "all".to_string())
            }
        };

        let filename = format!(
            "history_{fname_uid}_{}.csv",
            chrono::Local::now().format("%Y%m%d_%H%M")
        );
        let path = std::env::temp_dir().join(filename);

        let mut file = std::fs::File::create(&path)?;
        // BOM для Excel — порт `encoding="utf-8-sig"`.
        use std::io::Write;
        file.write_all(&[0xEF, 0xBB, 0xBF])?;
        let mut writer = csv::Writer::from_writer(file);

        writer.write_record([
            "created_msk",
            "user_id",
            "chat_id",
            "media_type",
            "lang",
            "tone",
            "preview_150",
            "has_file",
        ])?;

        for row in rows {
            let created = fmt_msk(&row.get::<Option<String>, _>(0).unwrap_or_default());
            let user_id = row.get::<Option<String>, _>(1).unwrap_or_default();
            let chat_id = row.get::<Option<String>, _>(2).unwrap_or_default();
            let media_type = row.get::<Option<String>, _>(3).unwrap_or_default();
            let lang = row.get::<Option<String>, _>(4).unwrap_or_default();
            let tone = row.get::<Option<i64>, _>(5).unwrap_or(0) != 0;
            let preview = row.get::<Option<String>, _>(6).unwrap_or_default();
            let has_file = row.get::<Option<String>, _>(7).is_some();

            writer.write_record([
                safe_csv_cell(&created),
                safe_csv_cell(&user_id),
                safe_csv_cell(&chat_id),
                safe_csv_cell(&media_type),
                safe_csv_cell(&lang),
                safe_csv_cell(if tone { "True" } else { "False" }),
                safe_csv_cell(&preview),
                safe_csv_cell(if has_file { "True" } else { "False" }),
            ])?;
        }
        writer.flush()?;
        Ok(path)
    }

    /// Порт `stats.py:474` — при ошибке БД считаем, что пользователь не заблокирован.
    pub async fn is_blocked(&self, user_id: i64) -> bool {
        sqlx::query_scalar::<_, i64>("SELECT 1 FROM blocked_users WHERE user_id = ?")
            .bind(user_id.to_string())
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
            .is_some()
    }

    /// Порт `stats.py:489` — при ошибке БД используется `standard`.
    pub async fn get_user_limit_tier(&self, user_id: i64) -> String {
        match sqlx::query_scalar("SELECT tier FROM user_limits WHERE user_id = ?")
            .bind(user_id.to_string())
            .fetch_optional(&self.pool)
            .await
        {
            Ok(Some(tier)) => tier,
            Ok(None) => "standard".to_string(),
            Err(err) => {
                tracing::error!(error = %err, "could not load user rate-limit tier; using standard tier");
                "standard".to_string()
            }
        }
    }

    /// Порт `stats.py:504`.
    pub async fn set_user_limit_tier(&self, user_id: i64, tier: &str) -> bool {
        if !USER_LIMIT_TIERS.contains(&tier) {
            tracing::error!(tier, "unsupported user limit tier");
            return false;
        }
        let uid = user_id.to_string();
        let result = if tier == "standard" {
            sqlx::query("DELETE FROM user_limits WHERE user_id = ?")
                .bind(&uid)
                .execute(&self.pool)
                .await
        } else {
            sqlx::query(
                "INSERT INTO user_limits (user_id, tier, updated_at) VALUES (?, ?, ?) \
                 ON CONFLICT(user_id) DO UPDATE SET tier = excluded.tier, updated_at = excluded.updated_at",
            )
            .bind(&uid)
            .bind(tier)
            .bind(now_iso())
            .execute(&self.pool)
            .await
        };

        match result {
            Ok(_) => true,
            Err(err) => {
                tracing::error!(error = %err, "could not update user rate-limit tier");
                false
            }
        }
    }

    /// Порт `stats.py:531`.
    pub async fn block_user(&self, user_id: i64) -> bool {
        let result =
            sqlx::query("INSERT OR IGNORE INTO blocked_users (user_id, created_at) VALUES (?, ?)")
                .bind(user_id.to_string())
                .bind(now_iso())
                .execute(&self.pool)
                .await;
        result.is_ok()
    }

    /// Порт `stats.py:545`.
    pub async fn unblock_user(&self, user_id: i64) -> bool {
        let result = sqlx::query("DELETE FROM blocked_users WHERE user_id = ?")
            .bind(user_id.to_string())
            .execute(&self.pool)
            .await;
        result.is_ok()
    }

    /// Порт `stats.py:558`.
    pub async fn list_blocked(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT user_id FROM blocked_users ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default()
    }

    /// Порт `stats.py:569` — принимает `@username` или числовой id.
    pub async fn resolve_user_id(&self, identifier: &str) -> Option<String> {
        let ident = identifier.trim();
        if ident.is_empty() {
            return None;
        }
        if let Some(uname) = ident.strip_prefix('@') {
            let uname = uname.to_lowercase();
            return sqlx::query_scalar("SELECT user_id FROM users WHERE lower(username) = ?")
                .bind(uname)
                .fetch_optional(&self.pool)
                .await
                .ok()
                .flatten();
        }
        if !ident.is_empty() && ident.chars().all(|c| c.is_ascii_digit()) {
            return Some(ident.to_string());
        }
        None
    }

    /// Порт `bot.py:724` — список id для рассылки (только числовые).
    pub async fn all_user_ids(&self) -> Vec<i64> {
        let rows: Vec<String> = sqlx::query_scalar("SELECT user_id FROM users")
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default();
        rows.iter()
            .filter_map(|uid| uid.parse::<i64>().ok())
            .collect()
    }
}

/// Порт `stats.py:26` — миграция старых баз: добавить недостающие колонки.
/// Идемпотентна, поэтому безопасна для БД, уже обновлённой Python-версией.
async fn ensure_columns(pool: &SqlitePool) -> Result<(), AppError> {
    let columns: Vec<String> = sqlx::query("PRAGMA table_info(events)")
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|row| row.get::<String, _>(1))
        .collect();

    let additions: [(&str, &str); 5] = [
        ("file_id", "TEXT"),
        ("local_path", "TEXT"),
        ("file_size", "INTEGER"),
        ("duration", "REAL"),
        ("tg_message_id", "TEXT"),
    ];

    for (name, sql_type) in additions {
        if !columns.iter().any(|column| column == name) {
            // Имя колонки и тип берутся из фиксированного массива выше.
            let statement = format!("ALTER TABLE events ADD COLUMN {name} {sql_type}");
            sqlx::query(AssertSqlSafe(statement)).execute(pool).await?;
            tracing::info!(column = name, "added missing events column");
        }
    }
    Ok(())
}

/// Валидация Telegram-username. Порт `stats.py:429`.
fn is_valid_username(username: &str) -> bool {
    !username.is_empty()
        && username.len() <= 32
        && username
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    async fn db() -> (TempDir, Db) {
        let dir = TempDir::new().unwrap();
        let db = Db::connect(&dir.path().join("usage.db")).await.unwrap();
        (dir, db)
    }

    #[tokio::test]
    async fn init_creates_schema_with_all_columns() {
        let (_dir, db) = db().await;
        let columns: Vec<String> = sqlx::query("PRAGMA table_info(events)")
            .fetch_all(db.pool())
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get::<String, _>(1))
            .collect();

        for expected in [
            "file_id",
            "local_path",
            "file_size",
            "duration",
            "tg_message_id",
        ] {
            assert!(
                columns.contains(&expected.to_string()),
                "missing {expected}"
            );
        }
    }

    #[tokio::test]
    async fn log_event_creates_and_updates_user() {
        let (_dir, db) = db().await;
        db.log_event(
            123,
            Some("heavy_user"),
            Some("Heavy"),
            123,
            "private",
            "голосовое",
            Some("ru"),
            false,
            "text",
            Some("file-0"),
            None,
            Some(100),
            Some(1.5),
            Some(42),
        )
        .await;
        db.log_event(
            123,
            Some("heavy_user"),
            Some("Heavy"),
            123,
            "private",
            "голосовое",
            Some("ru"),
            false,
            "text",
            Some("file-1"),
            None,
            None,
            None,
            None,
        )
        .await;

        let profile = db.get_user_profile("123").await.unwrap();
        assert_eq!(profile.total, 2);
        assert_eq!(profile.username.as_deref(), Some("heavy_user"));
        assert_eq!(profile.lang.as_deref(), Some("ru"));
        assert_eq!(profile.media_count, 2);
    }

    #[tokio::test]
    async fn preview_is_truncated_to_150_chars() {
        let (_dir, db) = db().await;
        let long = "x".repeat(300);
        db.log_event(
            1, None, None, 1, "private", "файл", None, false, &long, None, None, None, None, None,
        )
        .await;

        let (rows, _) = db.get_feed_page(0, 10).await;
        assert_eq!(rows[0].preview.as_ref().unwrap().len(), 150);
        assert_eq!(rows[0].lang.as_deref(), Some("auto"));
    }

    #[tokio::test]
    async fn cache_roundtrip_uses_auto_for_missing_lang() {
        let (_dir, db) = db().await;
        db.put_cached("file-1", None, "текст").await;
        assert_eq!(
            db.get_cached("file-1", None).await.as_deref(),
            Some("текст")
        );
        assert_eq!(
            db.get_cached("file-1", Some("auto")).await.as_deref(),
            Some("текст")
        );
        db.put_cached("file-1", Some("ru"), "текст ru").await;
        assert_eq!(
            db.get_cached("file-1", Some("ru")).await.as_deref(),
            Some("текст ru")
        );
    }

    #[tokio::test]
    async fn retention_prunes_events_and_bounds_cache() {
        let (_dir, db) = db().await;
        let old = iso(Utc::now() - ChronoDuration::days(100));
        let current = now_iso();

        sqlx::query("INSERT INTO events (user_id, created_at) VALUES (?, ?)")
            .bind("1")
            .bind(&old)
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("INSERT INTO events (user_id, created_at) VALUES (?, ?)")
            .bind("1")
            .bind(&current)
            .execute(db.pool())
            .await
            .unwrap();

        sqlx::query(
            "INSERT INTO transcript_cache (file_id, lang, text, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind("old")
        .bind("auto")
        .bind("old")
        .bind(&old)
        .execute(db.pool())
        .await
        .unwrap();
        // Разные метки времени — иначе порядок при равных created_at не определён.
        for (file_id, created_at) in [
            ("recent-a", iso(Utc::now() - ChronoDuration::seconds(10))),
            ("recent-b", iso(Utc::now() - ChronoDuration::seconds(5))),
        ] {
            sqlx::query(
                "INSERT INTO transcript_cache (file_id, lang, text, created_at) VALUES (?, ?, ?, ?)",
            )
            .bind(file_id)
            .bind("auto")
            .bind(file_id)
            .bind(created_at)
            .execute(db.pool())
            .await
            .unwrap();
        }

        let removed = db.prune_expired_data(90, 30, 1).await.unwrap();
        assert_eq!(removed.events, 1);
        assert_eq!(removed.cache, 2);

        let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(remaining, 1);

        let file_id: String = sqlx::query_scalar("SELECT file_id FROM transcript_cache")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(file_id, "recent-b");
    }

    #[tokio::test]
    async fn user_ranking_bans_and_tiers() {
        let (_dir, db) = db().await;
        for index in 0..3 {
            db.log_event(
                123,
                Some("heavy_user"),
                Some("Heavy"),
                123,
                "private",
                "голосовое",
                Some("ru"),
                false,
                "text",
                Some(&format!("heavy-file-{index}")),
                None,
                None,
                None,
                None,
            )
            .await;
        }
        db.log_event(
            456,
            Some("light_user"),
            Some("Light"),
            456,
            "private",
            "аудио",
            Some("en"),
            false,
            "text",
            Some("light-file"),
            None,
            None,
            None,
            None,
        )
        .await;

        assert!(db.block_user(456).await);
        assert!(db.is_blocked(456).await);
        assert!(db.set_user_limit_tier(123, "boosted").await);
        assert!(db.set_user_limit_tier(456, "unlimited").await);
        assert!(!db.set_user_limit_tier(456, "nonsense").await);

        let (most, _) = db.get_users_page(0, 10, "most").await;
        let (least, _) = db.get_users_page(0, 10, "least").await;
        assert_eq!(most[0].username.as_deref(), Some("heavy_user"));
        assert_eq!(least[0].username.as_deref(), Some("light_user"));
        assert_eq!(most[0].total, 3);
        assert!(most.iter().any(|row| row.blocked));

        let profile = db.get_user_profile("123").await.unwrap();
        assert_eq!(profile.tier, "boosted");
        assert_eq!(profile.total, 3);
    }

    #[tokio::test]
    async fn resolve_user_id_accepts_username_and_digits() {
        let (_dir, db) = db().await;
        db.log_event(
            777,
            Some("SomeUser"),
            None,
            777,
            "private",
            "файл",
            None,
            false,
            "text",
            None,
            None,
            None,
            None,
            None,
        )
        .await;

        assert_eq!(
            db.resolve_user_id("@someuser").await.as_deref(),
            Some("777")
        );
        assert_eq!(db.resolve_user_id("777").await.as_deref(), Some("777"));
        assert!(db.resolve_user_id("@missing").await.is_none());
        assert!(db.resolve_user_id("not-a-user").await.is_none());
    }

    #[tokio::test]
    async fn export_csv_has_bom_and_escapes_formulas() {
        let (_dir, db) = db().await;
        db.log_event(
            1,
            None,
            None,
            1,
            "private",
            "файл",
            None,
            false,
            "=SUM(A1:A2)",
            None,
            None,
            None,
            None,
            None,
        )
        .await;

        let path = db.export_csv(None, 500).await.unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("'=SUM(A1:A2)"), "csv: {text}");
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn legacy_database_gets_missing_columns_added() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("usage.db");

        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let legacy = SqlitePool::connect_with(options).await.unwrap();
        sqlx::query(
            "CREATE TABLE events ( \
             id INTEGER PRIMARY KEY AUTOINCREMENT, \
             user_id TEXT, chat_id TEXT, chat_type TEXT, media_type TEXT, \
             lang_used TEXT, tone_used INTEGER, text_preview TEXT, created_at TEXT)",
        )
        .execute(&legacy)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE users ( \
             user_id TEXT PRIMARY KEY, username TEXT, first_name TEXT, lang TEXT, \
             tone INTEGER, first_seen TEXT, last_seen TEXT, total INTEGER DEFAULT 0)",
        )
        .execute(&legacy)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO events (user_id, chat_id, chat_type, media_type, lang_used, tone_used, \
             text_preview, created_at) VALUES ('1', '1', 'private', 'голосовое', 'ru', 0, 'привет', '2026-01-01T00:00:00+00:00')",
        )
        .execute(&legacy)
        .await
        .unwrap();
        legacy.close().await;

        let db = Db::connect(&path).await.unwrap();

        let columns: Vec<String> = sqlx::query("PRAGMA table_info(events)")
            .fetch_all(db.pool())
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get::<String, _>(1))
            .collect();
        for expected in [
            "file_id",
            "local_path",
            "file_size",
            "duration",
            "tg_message_id",
        ] {
            assert!(
                columns.contains(&expected.to_string()),
                "missing {expected}"
            );
        }

        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(total, 1, "existing data must be preserved");
    }

    /// Проверка совместимости с реальной базой Python-версии.
    /// Тест пропускается, если файла `usage.db` нет в корне проекта.
    #[tokio::test]
    async fn real_usage_db_is_compatible() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("usage.db");
        if !source.exists() {
            return;
        }
        let dir = TempDir::new().unwrap();
        let copy = dir.path().join("usage.db");
        std::fs::copy(&source, &copy).unwrap();

        let db = Db::connect(&copy).await.unwrap();
        let stats = db.get_stats().await;
        assert!(stats.total_users > 0, "expected existing users in usage.db");
        assert!(
            stats.total_events > 0,
            "expected existing events in usage.db"
        );

        let (users, _) = db.get_users_page(0, 10, "most").await;
        assert!(!users.is_empty());
        assert!(db.get_top_week(10).await.len() <= 10);
        assert!(!db.all_user_ids().await.is_empty());
    }

    #[tokio::test]
    async fn all_user_ids_keeps_only_numeric() {
        let (_dir, db) = db().await;
        sqlx::query("CREATE TABLE IF NOT EXISTS users (user_id TEXT)")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("INSERT INTO users (user_id) VALUES (?)")
            .bind("123")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("INSERT INTO users (user_id) VALUES (?)")
            .bind("invalid")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("INSERT INTO users (user_id) VALUES (?)")
            .bind("456")
            .execute(db.pool())
            .await
            .unwrap();

        assert_eq!(db.all_user_ids().await, vec![123, 456]);
    }
}
