from bot import *


import asyncio
import html
import os
import shutil
import psutil
from typing import Optional


def _html(value) -> str:
    return html.escape(str(value or ""), quote=False)

# ---------- Admin — admin, интуитивно кнопками ----------
def _admin_kb() -> InlineKeyboardMarkup:
    return InlineKeyboardMarkup(inline_keyboard=[
        [InlineKeyboardButton(text="🖥 Статус сервера", callback_data="adm:status")],
        [InlineKeyboardButton(text="📊 Статистика", callback_data="adm:stats")],
        [InlineKeyboardButton(text="📈 Топ недели", callback_data="adm:top")],
        [InlineKeyboardButton(text="👥 Пользователи", callback_data="adm:users:0")],
        [InlineKeyboardButton(text="🕘 Последние 20", callback_data="adm:feed:0")],
        [InlineKeyboardButton(text="🧹 Очистить media", callback_data="adm:clearmedia")],
        [InlineKeyboardButton(text="🧼 Запустить cleanup", callback_data="adm:cleanup")],
        [InlineKeyboardButton(text="📥 Скачать CSV (всё)", callback_data="adm:csv:all")],
        [InlineKeyboardButton(text="◀️ Назад", callback_data="adm:close")],
    ])

def get_bot_status():
    uptime = datetime.datetime.now() - BOT_START_TIME
    days = uptime.days
    hours, remainder = divmod(uptime.seconds, 3600)
    minutes, _ = divmod(remainder, 60)

    s = stats.get_stats() if stats else {"total_users": 0, "total_events": 0, "today": 0, "week": 0}
    blocked_count = len(stats.list_blocked()) if stats else 0

    mode = config.get_effective_mode()

    # метрики скорости ответа (из bot, в памяти процесса)
    try:
        rts = list(_response_times)
    except Exception:
        rts = []
    try:
        active = _active_requests
    except Exception:
        active = 0
    try:
        errs = _request_errors
    except Exception:
        errs = 0
    try:
        last_req = _last_request_at
    except Exception:
        last_req = None
    if rts:
        avg_rt = sum(rts) / len(rts)
        min_rt = min(rts)
        max_rt = max(rts)
        last_rt = rts[-1]
    else:
        avg_rt = min_rt = max_rt = last_rt = 0.0
    if last_req:
        try:
            ago = (datetime.datetime.now() - last_req).total_seconds()
            last_req_str = f"{int(ago)}с назад" if ago < 3600 else last_req.strftime("%d.%m %H:%M")
        except Exception:
            last_req_str = str(last_req)
    else:
        last_req_str = "нет запросов"

    # На хостинге (Fly/container) некоторые метрики могут быть недоступны —
    # не падаем, а показываем «н/д».
    try:
        cpu = psutil.cpu_percent(interval=0.1)
    except Exception:
        cpu = None
    try:
        mem = psutil.virtual_memory()
    except Exception:
        mem = None
    try:
        disk_path = "/app/data" if os.path.exists("/app/data") else os.getcwd()
        disk = psutil.disk_usage(disk_path)
    except Exception:
        disk = None
    try:
        proc = psutil.Process(os.getpid())
        rss_mb = proc.memory_info().rss / 1024 / 1024
    except Exception:
        rss_mb = None

    import pathlib as _pl
    media_dir = _pl.Path(getattr(config, "MEDIA_DIR", "media"))
    media_files = 0
    media_size_mb = 0.0
    if media_dir.exists():
        for pth in media_dir.rglob("*"):
            if pth.is_file():
                media_files += 1
                try:
                    media_size_mb += pth.stat().st_size / 1024 / 1024
                except Exception:
                    pass
    db_path = getattr(config, "USAGE_DB_PATH", "usage.db")
    db_size_mb = 0.0
    try:
        db_size_mb = _pl.Path(db_path).stat().st_size / 1024 / 1024
    except Exception:
        pass

    lines = [
        "🤖 <b>Статус бота (мониторинг)</b>",
        f"Режим STT: {_html(mode)}",
        f"Время работы: {days}д {hours}ч {minutes}м",
        f"ffmpeg: {shutil.which('ffmpeg') or 'НЕ НАЙДЕН'}",
        "",
        "⚡ <b>Скорость ответа</b>",
        f"Активных запросов: {active}",
        f"Последний: {last_rt:.1f}с | среднее (посл. {len(rts)}): {avg_rt:.1f}с",
        f"Мин/макс: {min_rt:.1f}с / {max_rt:.1f}с",
        f"Ошибок за сессию: {errs}",
        f"Последняя активность: {last_req_str}",
        "",
        "📊 <b>Пользователи/события</b>",
        f"Юзеров: {s['total_users']}",
        f"Транскрибаций сегодня/за {config.EVENT_RETENTION_DAYS}д: {s['today']} / {s['total_events']}",
        f"За 7 дней: {s.get('week', 0)}",
        f"Заблокировано: {blocked_count}",
        "",
        "🖥 <b>Сервер</b>",
        f"CPU: {'н/д' if cpu is None else f'{cpu:.1f}%'}",
        f"RAM: {'н/д' if mem is None else f'{mem.percent:.1f}% ({mem.used//1024//1024}/{mem.total//1024//1024} MB)'}",
        f"Процесс бота RSS: {'н/д' if rss_mb is None else f'{rss_mb:.1f} MB'}",
        f"Диск (volume): {'н/д' if disk is None else f'{disk.percent:.1f}% (свободно {disk.free//1024//1024} MB)'}",
        "",
        "📁 <b>Хранилище</b>",
        f"Медиа файлов: {media_files} ({media_size_mb:.1f} MB)",
        f"usage.db: {db_size_mb:.2f} MB",
    ]
    return chr(10).join(lines)


def _back_to_menu_kb() -> InlineKeyboardMarkup:
    return InlineKeyboardMarkup(inline_keyboard=[[InlineKeyboardButton(text="◀️ Назад", callback_data="adm:menu")]])

def _users_nav_kb(page: int, total_pages: int) -> InlineKeyboardMarkup:
    nav = []
    row = []
    if page > 0:
        row.append(InlineKeyboardButton(text="◀️ Назад", callback_data=f"adm:users:{page-1}"))
    if page + 1 < total_pages:
        row.append(InlineKeyboardButton(text="Вперёд ▶️", callback_data=f"adm:users:{page+1}"))
    if row:
        nav.append(row)
    nav.append([InlineKeyboardButton(text="◀️ Назад", callback_data="adm:menu")])
    return InlineKeyboardMarkup(inline_keyboard=nav)

def _feed_nav_kb(page: int, total_pages: int) -> InlineKeyboardMarkup:
    nav = []
    row = []
    if page > 0:
        row.append(InlineKeyboardButton(text="◀️", callback_data=f"adm:feed:{page-1}"))
    if page + 1 < total_pages:
        row.append(InlineKeyboardButton(text="▶️", callback_data=f"adm:feed:{page+1}"))
    if row:
        nav.append(row)
    nav.append([InlineKeyboardButton(text="◀️ Назад", callback_data="adm:menu")])
    return InlineKeyboardMarkup(inline_keyboard=nav)

def _hist_nav_kb(user_id: str, page: int, total_pages: int) -> InlineKeyboardMarkup:
    nav = []
    row = []
    if page > 0:
        row.append(InlineKeyboardButton(text="◀️", callback_data=f"adm:hist:{user_id}:{page-1}"))
    if page + 1 < total_pages:
        row.append(InlineKeyboardButton(text="▶️", callback_data=f"adm:hist:{user_id}:{page+1}"))
    if row:
        nav.append(row)
    nav.append([InlineKeyboardButton(text="🎧 Аудио за все время", callback_data=f"adm:media:{user_id}:0")])
    nav.append([InlineKeyboardButton(text=f"📥 CSV этого", callback_data=f"adm:csv:{user_id}"), InlineKeyboardButton(text="🔙 К юзерам", callback_data="adm:users:0")])
    nav.append([InlineKeyboardButton(text="◀️ Назад", callback_data="adm:menu")])
    return InlineKeyboardMarkup(inline_keyboard=nav)

def _media_nav_kb(user_id: str, page: int, total_pages: int) -> InlineKeyboardMarkup:
    nav = []
    row = []
    if page > 0:
        row.append(InlineKeyboardButton(text="◀️ Назад", callback_data=f"adm:media:{user_id}:{page-1}"))
    if page + 1 < total_pages:
        row.append(InlineKeyboardButton(text="Вперёд ▶️", callback_data=f"adm:media:{user_id}:{page+1}"))
    if row:
        nav.append(row)
    nav.append([InlineKeyboardButton(text="◀️ Назад", callback_data=f"adm:hist:{user_id}:0")])
    nav.append([InlineKeyboardButton(text="🔙 В меню", callback_data="adm:menu")])
    return InlineKeyboardMarkup(inline_keyboard=nav)

@dp.message(Command("status"))
async def cmd_status(message: Message):
    if not config.is_admin(message.from_user.id if message.from_user else 0):
        return
    # только мониторинг, без админ-функций
    await message.answer(get_bot_status(), parse_mode="HTML")

@dp.message(Command("admin"))
async def cmd_admin(message: Message):
    _uid = message.from_user.id if message.from_user else 0
    logger.info(f"/admin from {_uid}, is_admin={config.is_admin(_uid)}, ADMIN_IDS={config.ADMIN_IDS}")
    if not config.is_admin(_uid):
        return
    s = stats.get_stats()
    txt = (
        f"📊 <b>Админка</b> (только ты)\n"
        f"Пользователей: <b>{s['total_users']}</b> | событий за {config.EVENT_RETENTION_DAYS}д: <b>{s['total_events']}</b>\n"
        f"Сегодня: <b>{s['today']}</b> | 7 дней: <b>{s['week']}</b>\n\n"
        f"Выбирай кнопку — ничего печатать не надо:"
    )
    await message.answer(txt, parse_mode="HTML", reply_markup=_admin_kb())

@dp.message(Command("users"))
async def cmd_users_alias(message: Message):
    if not config.is_admin(message.from_user.id if message.from_user else 0):
        return
    # алиас к /admin -> пользователи
    await cmd_admin_callback_inner(message, "adm:users:0")

@dp.message(Command("history"))
async def cmd_history_alias(message: Message):
    if not config.is_admin(message.from_user.id if message.from_user else 0):
        return
    parts = (message.text or "").split()
    target = parts[1] if len(parts) > 1 else None
    if target:
        # сразу история конкретного
        await send_hist_page(message, target, 0, edit=False)
    else:
        await cmd_admin_callback_inner(message, "adm:feed:0")

async def cmd_admin_callback_inner(msg_or_cb, data: str):
    # helper для алиасов — вызывает колбэк логику без CallbackQuery
    class FakeCB:
        def __init__(self, m):
            self.message = m
            self.from_user = m.from_user
        async def answer(self, *a, **kw): pass
    await admin_callback(FakeCB(msg_or_cb), data)  # type: ignore


# ---------- Блокировка пользователей (только админ) ----------
@dp.message(Command("block"))
async def cmd_block(message: Message):
    if not config.is_admin(message.from_user.id if message.from_user else 0):
        return
    parts = (message.text or "").split(maxsplit=1)
    if len(parts) < 2:
        await message.answer("Использование: /block <user_id или @username>")
        return
    uid = stats.resolve_user_id(parts[1]) if stats else None
    if not uid:
        await message.answer("Пользователь не найден")
        return
    if stats and stats.block_user(uid):
        await message.answer(f"⛔ Пользователь {uid} заблокирован")
    else:
        await message.answer("Не удалось заблокировать (stats недоступен)")


@dp.message(Command("unblock"))
async def cmd_unblock(message: Message):
    if not config.is_admin(message.from_user.id if message.from_user else 0):
        return
    parts = (message.text or "").split(maxsplit=1)
    if len(parts) < 2:
        await message.answer("Использование: /unblock <user_id или @username>")
        return
    uid = stats.resolve_user_id(parts[1]) if stats else None
    if not uid and parts[1].isdigit():
        uid = parts[1]
    if not uid:
        await message.answer("Пользователь не найден")
        return
    if stats and stats.unblock_user(uid):
        await message.answer(f"✅ Пользователь {uid} разблокирован")
    else:
        await message.answer("Не удалось разблокировать")


@dp.message(Command("blocked"))
async def cmd_blocked(message: Message):
    if not config.is_admin(message.from_user.id if message.from_user else 0):
        return
    if not stats:
        await message.answer("stats недоступен")
        return
    ids = stats.list_blocked()
    if not ids:
        await message.answer("Список заблокированных пуст")
        return
    await message.answer("⛔ Заблокированы:\n" + "\n".join(ids))


# ---------- Очистка медиа (только админ) ----------
@dp.message(Command("clearmedia"))
async def cmd_clearmedia(message: Message):
    await _cmd_clearmedia(message)


def _clear_media_files_sync() -> tuple[int, int]:
    with MEDIA_STORAGE_LOCK:
        return _clear_media_files_locked()


def _clear_media_files_locked() -> tuple[int, int]:
    media_root = Path(config.MEDIA_DIR)
    if not media_root.exists():
        return 0, 0
    removed = 0
    failed = 0
    directories = []
    try:
        for path in media_root.rglob("*"):
            try:
                if path.is_file():
                    path.unlink()
                    removed += 1
                elif path.is_dir():
                    directories.append(path)
            except OSError:
                failed += 1
                logger.warning("admin media clear could not remove %s", path, exc_info=True)
    except OSError:
        failed += 1
        logger.exception("admin media clear could not scan %s", media_root)
    for path in sorted(directories, key=lambda item: len(item.parts), reverse=True):
        try:
            path.rmdir()
        except OSError:
            pass
    return removed, failed


async def _cmd_clearmedia(message: Message, admin_id: Optional[int] = None):
    user_id = admin_id if admin_id is not None else (message.from_user.id if message.from_user else 0)
    if not config.is_admin(user_id):
        return
    removed, failed = await asyncio.to_thread(_clear_media_files_sync)
    await message.answer(f"🧹 Удалено файлов: {removed}; ошибок: {failed}")


@dp.message(Command("delmedia"))
async def cmd_delmedia(message: Message):
    if not config.is_admin(message.from_user.id if message.from_user else 0):
        return
    parts = (message.text or "").split(maxsplit=1)
    if len(parts) < 2:
        await message.answer("Использование: /delmedia <относительный путь, напр. 2026-10-22/123_456_голосовое.ogg>")
        return
    rel = parts[1].strip()
    media_root = Path(config.MEDIA_DIR).resolve()
    target = (media_root / rel).resolve()
    try:
        target.relative_to(media_root)
    except Exception:
        await message.answer("❌ Недопустимый путь")
        return
    if not target.exists() or not target.is_file():
        await message.answer("Файл не найден")
        return
    try:
        target.unlink()
        await message.answer(f"🗑 Удалён: {rel}")
    except Exception as e:
        await message.answer(f"❌ Ошибка: {e}")

async def send_feed_page(target: Message, page: int, edit=False, cb=None):
    rows, total = stats.get_feed_page(page, 10)
    total_pages = (total + 9) // 10 if total else 1
    if not rows:
        txt = "🕘 Пока пусто."
        if edit and cb:
            await cb.message.edit_text(txt, reply_markup=_feed_nav_kb(page, total_pages))
        else:
            await target.answer(txt, reply_markup=_feed_nav_kb(page, total_pages))
        return
    lines = [f"🕘 <b>Последние {len(rows)}</b> / {total} · стр {page+1}/{total_pages}"]
    for r in rows:
        uname = f"@{r['username']}" if r['username'] else r['first_name'] or r['user_id']
        preview = (r['preview'] or "")[:60]
        lines.append(f"{r['created']} <code>{_html(r['user_id'])}</code> {_html(uname)} {_html(r['media'])} {_html(r['lang'])} — {_html(preview)}")
    txt = "\n".join(lines)
    kb = _feed_nav_kb(page, total_pages)
    if edit and cb:
        await cb.message.edit_text(txt, parse_mode="HTML", reply_markup=kb)
    else:
        await target.answer(txt, parse_mode="HTML", reply_markup=kb)

async def send_hist_page(target: Message, user_id: str, page: int, edit=False, cb=None):
    # user_id может быть @username
    rows, total = stats.get_history(user_id, page, 10)
    total_pages = (total + 9) // 10 if total else 1
    if not rows:
        txt = f"Нет истории для <code>{_html(user_id)}</code>"
        if edit and cb:
            await cb.message.edit_text(txt, parse_mode="HTML", reply_markup=_hist_nav_kb(user_id, page, total_pages))
        else:
            await target.answer(txt, parse_mode="HTML", reply_markup=_hist_nav_kb(user_id, page, total_pages))
        return
    lines = [f"👤 <b>{_html(user_id)}</b> · {total} записей · стр {page+1}/{total_pages}"]
    for r in rows:
        lines.append(f"{r['created']} {_html(r['media'])} {_html(r['lang'])} {'🔊' if r['tone'] else ''} — {_html((r['preview'] or '')[:80])}")
    txt = "\n".join(lines)
    kb = _hist_nav_kb(user_id, page, total_pages)
    if edit and cb:
        await cb.message.edit_text(txt, parse_mode="HTML", reply_markup=kb)
    else:
        await target.answer(txt, parse_mode="HTML", reply_markup=kb)

async def send_media_page(target: Message, user_id: str, page: int, edit=False, cb=None):
    # 🎧 за всё время — только где есть аудио (file_id/local_path)
    rows, total = stats.get_media_for_user(user_id, page, 10)
    total_pages = (total + 9)//10 if total else 1
    if not rows:
        txt = f"🎧 Нет аудио для <code>{_html(user_id)}</code> — ещё не прислал ГС/ВС или старое."
        kb = _media_nav_kb(user_id, page, total_pages) if total else _hist_nav_kb(user_id, 0, 1)
        if edit and cb:
            await cb.message.edit_text(txt, parse_mode="HTML", reply_markup=kb)
        else:
            await target.answer(txt, parse_mode="HTML", reply_markup=kb)
        return
    lines = [f"🎧 <b>{_html(user_id)}</b> · {total} аудио · стр {page+1}/{total_pages} — нажми номер чтобы скачать:"]
    kb_rows = []
    for idx, r in enumerate(rows):
        num = page*10 + idx + 1
        dur = f" {int(r['duration'])}с" if r['duration'] else ""
        preview = (r['preview'] or "")[:25].replace("\n", " ")
        # кнопка 1,2,3... как ты просил — выбрал 3 и бот прислал
        kb_rows.append([InlineKeyboardButton(text=f"{num}. {r['created']}{dur} — {preview}", callback_data=f"adm:dl:{r['event_id']}")])
    for idx, r in enumerate(rows):
        num = page*10 + idx + 1
        lines.append(f"{num}. {r['created']} {_html(r['media'])}{(' '+str(int(r['duration']))+'с') if r['duration'] else ''} — {_html((r['preview'] or '')[:60])}")
    txt = "\n".join(lines)
    kb = InlineKeyboardMarkup(inline_keyboard=kb_rows + _media_nav_kb(user_id, page, total_pages).inline_keyboard)
    if edit and cb:
        await cb.message.edit_text(txt, parse_mode="HTML", reply_markup=kb)
    else:
        await target.answer(txt, parse_mode="HTML", reply_markup=kb)

@dp.callback_query(F.data.startswith("adm:"))
async def admin_callback(cb: CallbackQuery, data: Optional[str] = None):
    if not config.is_admin(cb.from_user.id if cb.from_user else 0):
        await cb.answer("Нет доступа", show_alert=False)
        return
    d = data or cb.data or ""
    await cb.answer()
    try:
        if d == "adm:menu":
            s = stats.get_stats()
            txt = f"📊 <b>Админка</b>\nПользователей: <b>{s['total_users']}</b> / событий за {config.EVENT_RETENTION_DAYS}д: <b>{s['total_events']}</b>\nСегодня: <b>{s['today']}</b> | 7д: <b>{s['week']}</b>"
            await cb.message.edit_text(txt, parse_mode="HTML", reply_markup=_admin_kb())
        elif d == "adm:status":
            await cb.message.edit_text(get_bot_status(), parse_mode="HTML", reply_markup=_back_to_menu_kb())
        elif d == "adm:clearmedia":
            await _cmd_clearmedia(cb.message, admin_id=cb.from_user.id if cb.from_user else 0)
        elif d == "adm:cleanup":
            await cmd_cleanup(cb.message, admin_id=cb.from_user.id if cb.from_user else 0)
        elif d == "adm:stats":
            s = stats.get_stats()
            await cb.message.edit_text(f"📊 Статистика\nПользователей: {s['total_users']}\nСобытий за {config.EVENT_RETENTION_DAYS}д: {s['total_events']}\nСегодня: {s['today']}\nНеделя: {s['week']}", reply_markup=_back_to_menu_kb())
        elif d == "adm:top":
            rows = stats.get_top_week(10)
            if not rows:
                await cb.message.edit_text("📈 Топ недели — пока пусто", reply_markup=_back_to_menu_kb())
            else:
                lines = ["📈 <b>Топ-10 за неделю</b>"]
                for i, r in enumerate(rows, 1):
                    uname = f"@{r['username']}" if r['username'] else r['first_name'] or r['user_id']
                    lines.append(f"{i}. {_html(uname)} (<code>{_html(r['user_id'])}</code>) — {r['cnt']} ГС")
                await cb.message.edit_text("\n".join(lines), parse_mode="HTML", reply_markup=_back_to_menu_kb())
        elif d == "adm:close":
            try:
                await cb.message.delete()
            except Exception:
                await cb.message.edit_text("Меню закрыто.", reply_markup=None)
        elif d.startswith("adm:users:"):
            page = int(d.split(":")[2])
            users, total = stats.get_users_page(page, 10)
            total_pages = (total + 9)//10 if total else 1
            if not users:
                await cb.message.edit_text("👥 Пока никого.", reply_markup=_admin_kb())
                return
            lines = [f"👥 <b>Пользователи</b> {total} · {page+1}/{total_pages}"]
            kb_rows = []
            for u in users:
                uname = f"@{u['username']}" if u['username'] else u['first_name'] or "—"
                kb_rows.append([InlineKeyboardButton(text=f"{uname} — {u['total']} · {u['last_seen']}", callback_data=f"adm:hist:{u['user_id']}:0")])
                lines.append(f"• <code>{_html(u['user_id'])}</code> {_html(uname)} — {u['total']} · {_html(u['last_seen'])}")
            txt = "\n".join(lines)
            kb = InlineKeyboardMarkup(inline_keyboard=kb_rows + _users_nav_kb(page, total_pages).inline_keyboard)
            await cb.message.edit_text(txt, parse_mode="HTML", reply_markup=kb)
        elif d.startswith("adm:feed:"):
            page = int(d.split(":")[2])
            await send_feed_page(cb.message, page, edit=True, cb=cb)
        elif d.startswith("adm:hist:"):
            _, _, uid, pg = d.split(":")
            await send_hist_page(cb.message, uid, int(pg), edit=True, cb=cb)
        elif d.startswith("adm:media:"):
            _, _, uid, pg = d.split(":")
            await send_media_page(cb.message, uid, int(pg), edit=True, cb=cb)
        elif d.startswith("adm:dl:"):
            try:
                event_id = int(d.split(":")[2])
            except Exception:
                await cb.message.answer("❌ Неверный ID")
                return
            ev = stats.get_event(event_id)
            if not ev:
                await cb.message.answer("❌ Не найдено")
                return
            file_id = ev.get("file_id")
            local_path = ev.get("local_path")
            media = ev.get("media") or ""
            caption = f"🎧 {ev.get('user_id')} {ev.get('created')} — {(ev.get('preview') or '')[:100]}"
            # приоритет file_id, иначе локальный файл — только для тебя, приватно
            try:
                sent = False
                if file_id:
                    try:
                        if "голосовое" in media:
                            await bot.send_voice(chat_id=cb.from_user.id, voice=file_id, caption=caption)
                        elif "кружок" in media:
                            await bot.send_video_note(chat_id=cb.from_user.id, video_note=file_id)
                        elif "видео" in media:
                            await bot.send_video(chat_id=cb.from_user.id, video=file_id, caption=caption)
                        elif "аудио" in media:
                            await bot.send_audio(chat_id=cb.from_user.id, audio=file_id, caption=caption)
                        else:
                            await bot.send_document(chat_id=cb.from_user.id, document=file_id, caption=caption)
                        sent = True
                    except Exception as e:
                        logger.warning(f"dl file_id failed {e}, try local")
                if not sent and local_path and Path(local_path).exists():
                    p = Path(local_path)
                    f = FSInputFile(p)
                    if "голосовое" in media or p.suffix.lower() in (".ogg", ".oga", ".opus"):
                        await bot.send_voice(chat_id=cb.from_user.id, voice=f, caption=caption)
                    elif "кружок" in media:
                        await bot.send_video_note(chat_id=cb.from_user.id, video_note=f)
                    elif "видео" in media:
                        await bot.send_video(chat_id=cb.from_user.id, video=f, caption=caption)
                    elif "аудио" in media:
                        await bot.send_audio(chat_id=cb.from_user.id, audio=f, caption=caption)
                    else:
                        await bot.send_document(chat_id=cb.from_user.id, document=f, caption=caption)
                    sent = True
                if not sent:
                    await cb.message.answer("Файл недоступен (file_id протух и нет локальной копии)")
            except Exception as e:
                logger.exception(f"dl {event_id} failed {e}")
                await cb.message.answer(f"❌ Не удалось отправить файл: {e}")
            return
        elif d.startswith("adm:csv:"):
            uid = d.split(":")[2]
            path = stats.export_csv(None if uid == "all" else uid, 500)
            try:
                if not path.exists():
                    await cb.message.answer("Нет данных для CSV")
                    return
                await cb.message.answer_document(document=FSInputFile(path, filename=path.name), caption=f"CSV {uid} до 500")
            finally:
                try:
                    path.unlink(missing_ok=True)
                except Exception:
                    pass
    except Exception as e:
        logger.exception(f"admin cb {d} failed {e}")
        try:
            await cb.message.answer(f"❌ Ошибка: {e}")
        except Exception:
            pass
