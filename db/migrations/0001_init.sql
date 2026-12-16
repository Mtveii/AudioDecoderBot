-- Схема аналитики. Дословный порт `stats.py:45-91`.
-- Все объекты создаются через IF NOT EXISTS — миграция безопасна для
-- существующей базы, созданной Python-версией.

CREATE TABLE IF NOT EXISTS users (
    user_id TEXT PRIMARY KEY,
    username TEXT,
    first_name TEXT,
    lang TEXT,
    tone INTEGER,
    first_seen TEXT,
    last_seen TEXT,
    total INTEGER DEFAULT 0
);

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
);

CREATE INDEX IF NOT EXISTS idx_events_user_time ON events(user_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_events_time ON events(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_users_lower ON users(lower(username));

CREATE TABLE IF NOT EXISTS transcript_cache (
    file_id TEXT,
    lang TEXT,
    text TEXT,
    created_at TEXT,
    PRIMARY KEY (file_id, lang)
);

CREATE INDEX IF NOT EXISTS idx_cache_file ON transcript_cache(file_id);

CREATE TABLE IF NOT EXISTS blocked_users (
    user_id TEXT PRIMARY KEY,
    created_at TEXT
);

CREATE TABLE IF NOT EXISTS user_limits (
    user_id TEXT PRIMARY KEY,
    tier TEXT NOT NULL CHECK (tier IN ('standard', 'boosted', 'unlimited')),
    updated_at TEXT NOT NULL
);
