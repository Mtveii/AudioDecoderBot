import asyncio
import csv
import logging
import re
import sqlite3
import tempfile
from datetime import datetime, timezone, timedelta
from pathlib import Path
from typing import Optional, List, Dict, Tuple

import config

logger = logging.getLogger(__name__)

# МСК = UTC+3
MSK = timezone(timedelta(hours=3))

DB_PATH = Path(config.USAGE_DB_PATH)

def _get_conn():
    conn = sqlite3.connect(DB_PATH, timeout=10, check_same_thread=False, isolation_level=None)
    conn.execute("PRAGMA journal_mode=WAL;")
    conn.execute("PRAGMA synchronous=NORMAL;")
    conn.execute("PRAGMA busy_timeout=5000;")
    return conn

def _ensure_columns(conn):
    # миграция для старых БД — добавляем новые колонки если нет (слежка: file_id + local_path)
    cols = {r[1] for r in conn.execute("PRAGMA table_info(events)").fetchall()}
    if "file_id" not in cols:
        conn.execute("ALTER TABLE events ADD COLUMN file_id TEXT")
    if "local_path" not in cols:
        conn.execute("ALTER TABLE events ADD COLUMN local_path TEXT")
    if "file_size" not in cols:
        conn.execute("ALTER TABLE events ADD COLUMN file_size INTEGER")
    if "duration" not in cols:
        conn.execute("ALTER TABLE events ADD COLUMN duration REAL")
    if "tg_message_id" not in cols:
        conn.execute("ALTER TABLE events ADD COLUMN tg_message_id TEXT")

def init_db():
    DB_PATH.parent.mkdir(parents=True, exist_ok=True)
    conn = _get_conn()
    try:
        conn.execute("""
        CREATE TABLE IF NOT EXISTS users (
            user_id TEXT PRIMARY KEY,
            username TEXT,
            first_name TEXT,
            lang TEXT,
            tone INTEGER,
            first_seen TEXT,
            last_seen TEXT,
            total INTEGER DEFAULT 0
        )""")
        conn.execute("""
        CREATE TABLE IF NOT EXISTS events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id TEXT,
            chat_id TEXT,
            chat_type TEXT,
            media_type TEXT,
            lang_used TEXT,
            tone_used INTEGER,
            text_preview TEXT,
            created_at TEXT
        )""")
        _ensure_columns(conn)
        conn.execute("CREATE INDEX IF NOT EXISTS idx_events_user_time ON events(user_id, created_at DESC)")
        conn.execute("CREATE INDEX IF NOT EXISTS idx_events_time ON events(created_at DESC)")
        conn.execute("CREATE INDEX IF NOT EXISTS idx_users_lower ON users(lower(username))")
        conn.execute("""
        CREATE TABLE IF NOT EXISTS transcript_cache (
            file_id TEXT,
            lang TEXT,
            text TEXT,
            created_at TEXT,
            PRIMARY KEY (file_id, lang)
        )""")
        conn.execute("CREATE INDEX IF NOT EXISTS idx_cache_file ON transcript_cache(file_id)")
        conn.execute("""
        CREATE TABLE IF NOT EXISTS blocked_users (
            user_id TEXT PRIMARY KEY,
            created_at TEXT
        )""")
        logger.info(f"stats DB ready {DB_PATH} users={conn.execute('SELECT COUNT(*) FROM users').fetchone()[0]}")
    finally:
        conn.close()

def _sync_log(user_id: int, username: Optional[str], first_name: Optional[str], chat_id: int, chat_type: str, media_type: str, lang_used: Optional[str], tone_used: bool, text: str, file_id: Optional[str] = None, local_path: Optional[str] = None, file_size: Optional[int] = None, duration: Optional[float] = None, tg_message_id: Optional[int] = None):
    now_utc = datetime.now(timezone.utc).isoformat()
    preview = (text or "")[:150].replace("\n", " ").strip()
    uid = str(user_id)
    try:
        conn = _get_conn()
        try:
            cur = conn.execute("SELECT total FROM users WHERE user_id=?", (uid,))
            row = cur.fetchone()
            if row:
                conn.execute("""
                    UPDATE users SET username=?, first_name=?, lang=?, tone=?, last_seen=?, total=total+1 WHERE user_id=?
                """, (username, first_name, lang_used or "auto", int(tone_used), now_utc, uid))
            else:
                conn.execute("""
                    INSERT INTO users (user_id, username, first_name, lang, tone, first_seen, last_seen, total)
                    VALUES (?, ?, ?, ?, ?, ?, ?, 1)
                """, (uid, username, first_name, lang_used or "auto", int(tone_used), now_utc, now_utc))
            conn.execute("""
                INSERT INTO events (user_id, chat_id, chat_type, media_type, lang_used, tone_used, text_preview, created_at, file_id, local_path, file_size, duration, tg_message_id)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """, (uid, str(chat_id), chat_type, media_type, lang_used or "auto", int(tone_used), preview, now_utc, file_id, local_path, file_size, duration, str(tg_message_id) if tg_message_id else None))
            conn.commit()
        finally:
            conn.close()
    except Exception as e:
        logger.warning(f"stats log failed {e}")

async def log_event(user_id: int, username: Optional[str], first_name: Optional[str], chat_id: int, chat_type: str, media_type: str, lang_used: Optional[str], tone_used: bool, text: str, file_id: Optional[str] = None, local_path: Optional[str] = None, file_size: Optional[int] = None, duration: Optional[float] = None, tg_message_id: Optional[int] = None):
    try:
        loop = asyncio.get_running_loop()
        await loop.run_in_executor(None, _sync_log, user_id, username, first_name, chat_id, chat_type, media_type, lang_used, tone_used, text, file_id, local_path, file_size, duration, tg_message_id)
    except Exception as e:
        logger.warning(f"stats async log failed {e}")

def _fmt_msk(iso: str) -> str:
    try:
        dt = datetime.fromisoformat(iso)
        if dt.tzinfo is None:
            dt = dt.replace(tzinfo=timezone.utc)
        return dt.astimezone(MSK).strftime("%d.%m %H:%M")
    except Exception:
        return iso[:16]

def get_stats() -> Dict:
    conn = _get_conn()
    try:
        total_users = conn.execute("SELECT COUNT(*) FROM users").fetchone()[0]
        total_events = conn.execute("SELECT COUNT(*) FROM events").fetchone()[0]
        today_utc = datetime.now(timezone.utc).replace(hour=0, minute=0, second=0, microsecond=0).isoformat()
        week_utc = (datetime.now(timezone.utc) - timedelta(days=7)).isoformat()
        today = conn.execute("SELECT COUNT(*) FROM events WHERE created_at >= ?", (today_utc,)).fetchone()[0]
        week = conn.execute("SELECT COUNT(*) FROM events WHERE created_at >= ?", (week_utc,)).fetchone()[0]
        return {"total_users": total_users, "total_events": total_events, "today": today, "week": week}
    finally:
        conn.close()

def get_daily_count(user_id: int) -> int:
    """Count today's transcription requests for user (UTC midnight reset)"""
    today_utc = datetime.now(timezone.utc).replace(hour=0, minute=0, second=0, microsecond=0).isoformat()
    conn = _get_conn()
    try:
        return conn.execute(
            "SELECT COUNT(*) FROM events WHERE user_id=? AND created_at >= ?",
            (str(user_id), today_utc)
        ).fetchone()[0]
    finally:
        conn.close()

async def get_daily_count_async(user_id: int) -> int:
    loop = asyncio.get_running_loop()
    return await loop.run_in_executor(None, get_daily_count, user_id)

def get_users_page(page: int = 0, per: int = 10) -> Tuple[List[Dict], int]:
    page = max(0, int(page))
    per = max(1, min(int(per), 50))
    conn = _get_conn()
    try:
        total = conn.execute("SELECT COUNT(*) FROM users").fetchone()[0]
        cur = conn.execute("""
            SELECT user_id, username, first_name, lang, tone, last_seen, total
            FROM users ORDER BY last_seen DESC LIMIT ? OFFSET ?
        """, (per, page*per))
        rows = []
        for r in cur.fetchall():
            rows.append({
                "user_id": r[0], "username": r[1], "first_name": r[2],
                "lang": r[3], "tone": bool(r[4]), "last_seen": _fmt_msk(r[5]), "total": r[6]
            })
        return rows, total
    finally:
        conn.close()

def get_feed_page(page: int = 0, per: int = 10) -> Tuple[List[Dict], int]:
    page = max(0, int(page))
    per = max(1, min(int(per), 50))
    conn = _get_conn()
    try:
        total = conn.execute("SELECT COUNT(*) FROM events").fetchone()[0]
        cur = conn.execute("""
            SELECT e.created_at, e.user_id, u.username, u.first_name, e.media_type, e.lang_used, e.tone_used, e.text_preview, e.file_id, e.local_path
            FROM events e LEFT JOIN users u ON e.user_id=u.user_id
            ORDER BY e.created_at DESC LIMIT ? OFFSET ?
        """, (per, page*per))
        rows = []
        for r in cur.fetchall():
            rows.append({
                "created": _fmt_msk(r[0]), "user_id": r[1], "username": r[2], "first_name": r[3],
                "media": r[4], "lang": r[5], "tone": bool(r[6]), "preview": r[7], "file_id": r[8], "local_path": r[9]
            })
        return rows, total
    finally:
        conn.close()

def get_history(user_id: str, page: int = 0, per: int = 10) -> Tuple[List[Dict], int]:
    page = max(0, int(page))
    per = max(1, min(int(per), 50))
    conn = _get_conn()
    try:
        target_id = user_id
        if user_id.startswith("@"):
            uname = user_id[1:].lower()
            cur = conn.execute("SELECT user_id FROM users WHERE lower(username)=?", (uname,))
            row = cur.fetchone()
            if row:
                target_id = row[0]
            else:
                return [], 0
        total = conn.execute("SELECT COUNT(*) FROM events WHERE user_id=?", (target_id,)).fetchone()[0]
        cur = conn.execute("""
            SELECT created_at, media_type, lang_used, tone_used, text_preview, file_id, local_path, id
            FROM events WHERE user_id=? ORDER BY created_at DESC LIMIT ? OFFSET ?
        """, (target_id, per, page*per))
        rows = []
        for r in cur.fetchall():
            rows.append({
                "created": _fmt_msk(r[0]), "media": r[1], "lang": r[2], "tone": bool(r[3]), "preview": r[4], "file_id": r[5], "local_path": r[6], "event_id": r[7]
            })
        return rows, total
    finally:
        conn.close()

def get_media_for_user(user_id: str, page: int = 0, per: int = 10) -> Tuple[List[Dict], int]:
    page = max(0, int(page))
    per = max(1, min(int(per), 50))
    # для меню 🎧 — только те где есть аудио (file_id или local_path)
    conn = _get_conn()
    try:
        target_id = user_id
        if user_id.startswith("@"):
            uname = user_id[1:].lower()
            cur = conn.execute("SELECT user_id FROM users WHERE lower(username)=?", (uname,))
            row = cur.fetchone()
            if row:
                target_id = row[0]
            else:
                return [], 0
        total = conn.execute("SELECT COUNT(*) FROM events WHERE user_id=? AND (file_id IS NOT NULL OR local_path IS NOT NULL)", (target_id,)).fetchone()[0]
        cur = conn.execute("""
            SELECT id, created_at, media_type, text_preview, file_id, local_path, file_size, duration
            FROM events WHERE user_id=? AND (file_id IS NOT NULL OR local_path IS NOT NULL)
            ORDER BY created_at DESC LIMIT ? OFFSET ?
        """, (target_id, per, page*per))
        rows = []
        for r in cur.fetchall():
            rows.append({
                "event_id": r[0], "created": _fmt_msk(r[1]), "media": r[2], "preview": r[3], "file_id": r[4], "local_path": r[5], "file_size": r[6], "duration": r[7]
            })
        return rows, total
    finally:
        conn.close()

def get_event(event_id: int) -> Optional[Dict]:
    conn = _get_conn()
    try:
        cur = conn.execute("SELECT id, user_id, chat_id, media_type, file_id, local_path, text_preview, created_at FROM events WHERE id=?", (event_id,))
        r = cur.fetchone()
        if not r:
            return None
        return {"event_id": r[0], "user_id": r[1], "chat_id": r[2], "media": r[3], "file_id": r[4], "local_path": r[5], "preview": r[6], "created": _fmt_msk(r[7])}
    finally:
        conn.close()

def get_cached(file_id: str, lang: str | None) -> str | None:
    try:
        conn = _get_conn()
        try:
            cur = conn.execute("SELECT text FROM transcript_cache WHERE file_id=? AND lang=?", (file_id, lang or "auto"))
            row = cur.fetchone()
            return row[0] if row else None
        finally:
            conn.close()
    except Exception:
        return None

def put_cached(file_id: str, lang: str | None, text: str):
    try:
        conn = _get_conn()
        try:
            now = datetime.now(timezone.utc).isoformat()
            conn.execute("INSERT OR REPLACE INTO transcript_cache (file_id, lang, text, created_at) VALUES (?, ?, ?, ?)", (file_id, lang or "auto", text, now))
            conn.commit()
        finally:
            conn.close()
    except Exception as e:
        logger.warning(f"cache put failed {e}")


def prune_expired_data(
    event_retention_days: int,
    cache_retention_days: int,
    max_cache_entries: int,
) -> Dict[str, int]:
    if min(event_retention_days, cache_retention_days, max_cache_entries) < 1:
        raise ValueError("Retention days and cache entry limit must be positive")

    now = datetime.now(timezone.utc)
    event_cutoff = (now - timedelta(days=event_retention_days)).isoformat()
    cache_cutoff = (now - timedelta(days=cache_retention_days)).isoformat()
    conn = _get_conn()
    try:
        event_count = conn.execute(
            "DELETE FROM events WHERE created_at < ?", (event_cutoff,)
        ).rowcount
        cache_age_count = conn.execute(
            "DELETE FROM transcript_cache WHERE created_at < ?", (cache_cutoff,)
        ).rowcount
        cache_limit_count = conn.execute(
            """
            DELETE FROM transcript_cache
            WHERE rowid IN (
                SELECT rowid FROM transcript_cache
                ORDER BY created_at DESC
                LIMIT -1 OFFSET ?
            )
            """,
            (max_cache_entries,),
        ).rowcount
        conn.commit()
        result = {
            "events": max(0, event_count),
            "cache": max(0, cache_age_count) + max(0, cache_limit_count),
        }
        if result["events"] or result["cache"]:
            logger.info(
                "database retention cleanup removed events=%d cache=%d",
                result["events"],
                result["cache"],
            )
        return result
    finally:
        conn.close()


def get_top_week(limit: int = 10):
    limit = max(1, min(int(limit), 50))
    conn = _get_conn()
    try:
        week_utc = (datetime.now(timezone.utc) - timedelta(days=7)).isoformat()
        cur = conn.execute("""
            SELECT u.username, u.first_name, u.user_id, COUNT(e.id) as cnt
            FROM events e JOIN users u ON e.user_id=u.user_id
            WHERE e.created_at >= ?
            GROUP BY e.user_id ORDER BY cnt DESC LIMIT ?
        """, (week_utc, limit))
        rows = []
        for r in cur.fetchall():
            rows.append({"username": r[0], "first_name": r[1], "user_id": r[2], "cnt": r[3]})
        return rows
    finally:
        conn.close()

def export_csv(user_id: Optional[str] = None, limit: int = 500) -> Path:
    limit = max(1, min(int(limit), 1000))
    conn = _get_conn()
    try:
        safe_uid: Optional[str] = None
        if user_id and user_id != "all":
            if user_id.startswith("@"):
                uname = user_id[1:].lower()
                if re.fullmatch(r"[a-z0-9_]{1,32}", uname):
                    cur = conn.execute("SELECT user_id FROM users WHERE lower(username)=?", (uname,))
                    row = cur.fetchone()
                    if row and str(row[0]).isdigit():
                        safe_uid = str(row[0])
                    else:
                        safe_uid = None
                        user_id = "all"
                else:
                    user_id = "all"
            elif str(user_id).isdigit():
                safe_uid = str(user_id)
            else:
                user_id = "all"
        elif user_id == "all" or not user_id:
            user_id = "all"
        if safe_uid or (user_id and user_id != "all" and str(user_id).isdigit()):
            target = safe_uid or str(user_id)
            cur = conn.execute("SELECT created_at, user_id, chat_id, media_type, lang_used, tone_used, text_preview, file_id FROM events WHERE user_id=? ORDER BY created_at DESC LIMIT ?", (target, limit))
            fname_uid = target
        else:
            cur = conn.execute("SELECT created_at, user_id, chat_id, media_type, lang_used, tone_used, text_preview, file_id FROM events ORDER BY created_at DESC LIMIT ?", (limit,))
            fname_uid = "all"
        rows = cur.fetchall()
        tmp = Path(tempfile.gettempdir()) / f"history_{fname_uid}_{datetime.now().strftime('%Y%m%d_%H%M')}.csv"
        with tmp.open("w", newline="", encoding="utf-8-sig") as f:
            w = csv.writer(f)
            w.writerow(["created_msk", "user_id", "chat_id", "media_type", "lang", "tone", "preview_150", "has_file"])
            for r in rows:
                w.writerow([
                    _safe_csv_cell(value)
                    for value in (_fmt_msk(r[0]), r[1], r[2], r[3], r[4], bool(r[5]), r[6], bool(r[7]))
                ])
        return tmp
    finally:
        conn.close()


def _safe_csv_cell(value) -> str:
    text = "" if value is None else str(value)
    if text.startswith(("=", "+", "-", "@", "\t", "\r")):
        return "'" + text
    return text


def is_blocked(user_id: int | str) -> bool:
    try:
        conn = _get_conn()
        try:
            row = conn.execute("SELECT 1 FROM blocked_users WHERE user_id=?", (str(user_id),)).fetchone()
            return bool(row)
        finally:
            conn.close()
    except Exception:
        return False


def block_user(user_id: int | str) -> bool:
    try:
        conn = _get_conn()
        try:
            now = datetime.now(timezone.utc).isoformat()
            conn.execute("INSERT OR IGNORE INTO blocked_users (user_id, created_at) VALUES (?, ?)", (str(user_id), now))
            conn.commit()
            return True
        finally:
            conn.close()
    except Exception:
        return False


def unblock_user(user_id: int | str) -> bool:
    try:
        conn = _get_conn()
        try:
            conn.execute("DELETE FROM blocked_users WHERE user_id=?", (str(user_id),))
            conn.commit()
            return True
        finally:
            conn.close()
    except Exception:
        return False


def list_blocked() -> list[str]:
    try:
        conn = _get_conn()
        try:
            return [r[0] for r in conn.execute("SELECT user_id FROM blocked_users ORDER BY created_at DESC").fetchall()]
        finally:
            conn.close()
    except Exception:
        return []


def resolve_user_id(identifier: str) -> str | None:
    ident = (identifier or "").strip()
    if not ident:
        return None
    if ident.startswith("@"):
        uname = ident[1:].lower()
        try:
            conn = _get_conn()
            try:
                row = conn.execute("SELECT user_id FROM users WHERE lower(username)=?", (uname,)).fetchone()
                return str(row[0]) if row else None
            finally:
                conn.close()
        except Exception:
            return None
    if ident.isdigit():
        return ident
    return None
