import asyncio
import os
import sqlite3
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path

import pytest

os.environ.setdefault("BOT_TOKEN", "1:abc")
os.environ.setdefault("STT_MODE", "groq")

import admin_panel
import bot
import config
import stats
import stt


class FakeMessage:
    def __init__(self, from_user=None, text=None):
        self.from_user = from_user
        self.text = text
        self.responses = []

    async def answer(self, text):
        self.responses.append(text)


def test_cleanup_removes_only_expired_media(tmp_path, monkeypatch):
    root = tmp_path / "media"
    old_file = root / "old" / "audio.ogg"
    fresh_file = root / "fresh.ogg"
    old_file.parent.mkdir(parents=True)
    old_file.write_bytes(b"old")
    fresh_file.write_bytes(b"new")
    old_time = time.time() - 31 * 86400
    os.utime(old_file, (old_time, old_time))
    monkeypatch.setattr(config, "MEDIA_DIR", str(root))

    removed, failed = bot._cleanup_media_sync(30)

    assert (removed, failed) == (1, 0)
    assert not old_file.exists()
    assert fresh_file.exists()


def test_media_copy_evicts_old_files_before_exceeding_quota(tmp_path, monkeypatch):
    root = tmp_path / "media"
    root.mkdir()
    old_file = root / "old.ogg"
    old_file.write_bytes(b"x" * (700 * 1024))
    old_time = time.time() - 2 * 86400
    os.utime(old_file, (old_time, old_time))
    source = tmp_path / "incoming.ogg"
    source.write_bytes(b"y" * (700 * 1024))
    monkeypatch.setattr(config, "MEDIA_DIR", str(root))
    monkeypatch.setattr(config, "MAX_MEDIA_STORAGE_MB", 1)

    saved_path = bot._save_media_copy(str(source), 123, 456, "голосовое")

    assert saved_path is not None
    assert not old_file.exists()
    assert os.path.getsize(saved_path) <= 1024 * 1024
    assert sum(path.stat().st_size for path in root.rglob("*") if path.is_file()) <= 1024 * 1024


def test_language_action_rejects_audio_over_duration_limit(monkeypatch):
    class CallbackMessage:
        message_id = 900
        chat = type("Chat", (), {"id": 123, "type": "private"})()

        def __init__(self):
            self.edits = []

        async def edit_text(self, text, **_kwargs):
            self.edits.append(text)

    class Callback:
        data = "act:lang:456:en"
        from_user = type("User", (), {"id": 123})()

        def __init__(self):
            self.message = CallbackMessage()

        async def answer(self, *_args, **_kwargs):
            return None

    callback = Callback()
    monkeypatch.setitem(bot.last_text_by_msg_id, 456, "Transcript")
    monkeypatch.setitem(bot.last_file_by_msg_id, 456, "file-id")
    monkeypatch.setattr(bot, "_check_rate_limit", lambda _cb: asyncio.sleep(0, result=False))
    monkeypatch.setattr(bot, "_check_act_owner", lambda _cb, _msg_id: True)
    monkeypatch.setattr(config, "MAX_INPUT_DURATION_SEC", 3600)

    async def get_file(_file_id):
        return type("TelegramFile", (), {"file_path": "remote/audio.ogg"})()

    async def download_file(_file_path, destination):
        Path(destination).write_bytes(b"audio")

    async def too_long(_path):
        return 3601

    async def unexpected_transcription(*_args, **_kwargs):
        raise AssertionError("over-limit audio must not be transcribed")

    monkeypatch.setattr(bot.bot, "get_file", get_file)
    monkeypatch.setattr(bot.bot, "download_file", download_file)
    monkeypatch.setattr(stt, "get_audio_duration", too_long)
    monkeypatch.setattr(stt, "transcribe_file", unexpected_transcription)

    asyncio.run(bot.act_callback(callback))

    assert any("Слишком длинное аудио" in edit for edit in callback.message.edits)


def test_admin_clear_callback_uses_callback_admin_identity(tmp_path, monkeypatch):
    root = tmp_path / "media"
    root.mkdir()
    (root / "audio.ogg").write_bytes(b"audio")
    monkeypatch.setattr(config, "MEDIA_DIR", str(root))
    monkeypatch.setattr(config, "ADMIN_IDS", ["123"])
    message = FakeMessage()

    asyncio.run(admin_panel._cmd_clearmedia(message, admin_id=123))

    assert list(root.iterdir()) == []
    assert "Удалено файлов: 1" in message.responses[0]


def test_admin_cleanup_callback_uses_callback_admin_identity(tmp_path, monkeypatch):
    root = tmp_path / "media"
    root.mkdir()
    old_file = root / "old.ogg"
    old_file.write_bytes(b"old")
    old_time = time.time() - 31 * 86400
    os.utime(old_file, (old_time, old_time))
    monkeypatch.setattr(config, "MEDIA_DIR", str(root))
    monkeypatch.setattr(config, "MEDIA_RETENTION_DAYS", 30)
    monkeypatch.setattr(config, "ADMIN_IDS", ["123"])
    message = FakeMessage()

    asyncio.run(bot.cmd_cleanup(message, admin_id=123))

    assert not old_file.exists()
    assert "Удалено файлов старше 30 дней: 1" in message.responses[0]


def test_broadcast_user_query_returns_ids_synchronously(tmp_path, monkeypatch):
    database = tmp_path / "usage.db"
    monkeypatch.setattr(config, "USAGE_DB_PATH", str(database))
    conn = sqlite3.connect(database)
    try:
        conn.execute("CREATE TABLE users (user_id TEXT)")
        conn.executemany("INSERT INTO users (user_id) VALUES (?)", [("123",), ("invalid",), ("456",)])
        conn.commit()
    finally:
        conn.close()

    assert bot._get_all_user_ids() == [123, 456]


def test_database_retention_prunes_events_and_bounds_transcript_cache(tmp_path, monkeypatch):
    monkeypatch.setattr(stats, "DB_PATH", tmp_path / "usage.db")
    stats.init_db()
    now = datetime.now(timezone.utc)
    old = (now - timedelta(days=100)).isoformat()
    recent = (now - timedelta(minutes=1)).isoformat()
    current = now.isoformat()
    conn = stats._get_conn()
    try:
        conn.executemany(
            "INSERT INTO events (user_id, created_at) VALUES (?, ?)",
            [("1", old), ("1", current)],
        )
        conn.executemany(
            "INSERT INTO transcript_cache (file_id, lang, text, created_at) VALUES (?, ?, ?, ?)",
            [
                ("old", "auto", "old", old),
                ("recent-a", "auto", "a", recent),
                ("recent-b", "auto", "b", current),
            ],
        )
    finally:
        conn.close()

    removed = stats.prune_expired_data(90, 30, 1)

    assert removed == {"events": 1, "cache": 2}
    conn = stats._get_conn()
    try:
        assert conn.execute("SELECT COUNT(*) FROM events").fetchone()[0] == 1
        assert conn.execute("SELECT file_id FROM transcript_cache").fetchone()[0] == "recent-b"
    finally:
        conn.close()


def test_paid_chat_fallbacks_are_not_consulted_by_default(monkeypatch):
    monkeypatch.setattr(config, "ALLOW_PAID_CHAT_FALLBACKS", False)
    monkeypatch.setattr(stt, "get_groq_client", lambda: None)

    def unexpected_provider():
        raise AssertionError("a non-Groq provider was called")

    monkeypatch.setattr(stt, "get_cerebras_client", unexpected_provider)
    monkeypatch.setattr(stt, "get_mistral_client", unexpected_provider)
    monkeypatch.setattr(stt, "get_openai_client", unexpected_provider)

    with pytest.raises(Exception, match="no chat client"):
        asyncio.run(stt.chat_with_fallback([], temperature=0, max_tokens=1))


def test_chat_does_not_fallback_after_non_retryable_error():
    error = ValueError("invalid request")
    error.status_code = 400
    assert not stt._is_retryable_chat_error(error)


def test_groq_failure_does_not_load_local_whisper_by_default(monkeypatch, tmp_path):
    monkeypatch.setattr(config, "get_effective_mode", lambda: "groq")
    monkeypatch.setattr(config, "ALLOW_LOCAL_STT_FALLBACK", False)

    async def no_conversion(_input, output):
        open(output, "wb").close()

    async def groq_failure(*_args):
        raise RuntimeError("provider unavailable")

    def unexpected_local(*_args):
        raise AssertionError("local model must not be loaded")

    monkeypatch.setattr(stt, "convert_to_wav", no_conversion)
    monkeypatch.setattr(stt, "transcribe_groq", groq_failure)
    monkeypatch.setattr(stt, "transcribe_local", unexpected_local)

    with pytest.raises(RuntimeError, match="local fallback is disabled"):
        asyncio.run(stt.transcribe_file(str(tmp_path / "input.ogg")))


def test_csv_cells_are_safe_for_spreadsheet_formulas():
    assert stats._safe_csv_cell("=SUM(A1:A2)") == "'=SUM(A1:A2)"
    assert stats._safe_csv_cell("ordinary text") == "ordinary text"


def test_about_command_is_registered():
    assert any(handler.callback is bot.cmd_about for handler in bot.dp.message.handlers)
