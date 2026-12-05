# AudioDecoderBot — транскрибация голосовых и кружков в текст

Кинул ГС / кружок / видео → получаешь текст за 1-3 сек. Работает в личке и группах.

> Стек: `aiogram 3` + `faster-whisper` / `Groq` / `OpenAI` + `ffmpeg` + `Docker`

## Что умеет

- 🎤 `voice` (ogg) · 🔵 `video_note` (кружки) · 🎬 `video`/`audio`/`document` (mp3, m4a, wav, ogg, flac и т.д.)
- Автоопределение языка `ru / uk / en` + **форс любого языка** `99` штук через `/ru` `/en` `/de` ... (спасает на плохом аудио)
- 🎭 **Интонация** `/ton` — `[спокойный тон] [радостный] [злой] [шёпот] [крик] [сарказм/ирония]`
- ✅ **Проверка** `/check` — логичность, маты дословно, только после (от 1 мин `📌 /summary`)
- Предобработка `highpass + dynaudnorm + loudnorm` → чистый звук
- Чанкинг `>24MB` по 10 мин, кэш по `file_id` — повторный `/ru` мгновенно
- Таймкоды `00:00 —` для длинных `>2.5 мин` (`verbose_json`)
- Семафор `2` + антиспам `5/мин` на пользователя
- Медиа удаляется через `30` дней и ограничено `512 MB`; история админки — через `90` дней
- Платные chat-fallbacks и локальный STT-fallback выключены по умолчанию

## Быстрый старт

```bash
cp .env.example .env
nano .env  # BOT_TOKEN + GROQ_API_KEY (console.groq.com/keys)
python3 -m venv .venv && source .venv/bin/activate
pip install -r requirements.txt
sudo apt install ffmpeg
./start.sh && tail -f bot.log
```

## Docker (прод)

```bash
docker compose up -d --build
docker ps | grep ai-dehif_bot
docker logs -f ai-dehif_bot
```

`restart: unless-stopped` + `healthcheck 30s` + `limits 2cpu/1.5G` + `volumes` для персиста.
На Fly.io приложение настроено работать постоянно; compute и volume тарифицируются по условиям аккаунта Fly.

Админ-панель и сбор статистики (`admin_panel.py`, `stats.py`, `metrics.py`) хранятся
локально и намеренно исключены из GitHub. Без этих локальных файлов публичная сборка
бота не сохраняет пользовательскую аналитику и не включает админ-панель. Для локального
Docker/Fly deploy собирай образ из рабочей папки, где файлы присутствуют; Git-based build
из GitHub их не получит. Укажи Telegram ID администраторов в `ADMIN_IDS`.

## Команды

| Команда | Что делает |
|---------|------------|
| `/start` `/help` | Приветствие, справка |
| `/ru` `/en` `/de` … | Любой язык 99 шт. — перерасшифрует последнее/реплей |
| `/auto` | Авто + перерасшифровать |
| `/ton` | С интонацией (кнопки `🎭 Check 📝 Summary` под каждым ответом) |
| `/check` | Логичность, маты сохранены |
| `/summary` | Кратко 3-5 предл., от 1 мин (`300` симв) |
| `/admin` | Приватная интерактивная админ-панель (требуется локальный `admin_panel.py` и `ADMIN_IDS`) |

Кнопки под сообщением: `🎭 Тон` `✅ Check` `📌 Summary` и `💬 Подготовить ответ`
(создаёт черновик ответа по расшифровке, но не отправляет его за пользователя).
Под черновиком — 4 стиля: `Деловой` `Дружеский` `Юмористический` `Нейтральный`;
нажатие переписывает черновик в выбранном стиле.

## Конфиг `.env`

```ini
BOT_TOKEN=123456:AAH...
GROQ_API_KEY=gsk_...
GROQ_MODEL=whisper-large-v3-turbo
GROQ_CHAT_MODEL=openai/gpt-oss-20b
# Резервные провайдеры по умолчанию выключены, чтобы избежать неожиданных расходов.
# Для разрешения запросов к настроенным non-Groq chat API:
ALLOW_PAID_CHAT_FALLBACKS=false
# Локальный Whisper при сбое Groq (может не поместиться в 512 MB RAM на Fly):
ALLOW_LOCAL_STT_FALLBACK=false
MISTRAL_API_KEY=
CEREBRAS_API_KEY=
STT_MODE=auto
WHISPER_MODEL=small
AUTO_PROOF=false
RATE_LIMIT_PER_MIN=5
MEDIA_RETENTION_DAYS=30
MAX_MEDIA_STORAGE_MB=512
EVENT_RETENTION_DAYS=90
CACHE_RETENTION_DAYS=30
MAX_TRANSCRIPT_CACHE_ENTRIES=1000
MAX_FILE_SIZE_MB=20
MAX_DURATION_SEC=600
MAX_INPUT_DURATION_SEC=3600
UPDATE_CONCURRENCY_LIMIT=4
```

Резервные chat API включаются только явным `ALLOW_PAID_CHAT_FALLBACKS=true`; переход на следующий провайдер выполняется только при временной ошибке (например, `429`, `5xx`, timeout). Локальный STT fallback отдельно включается `ALLOW_LOCAL_STT_FALLBACK=true`.

Медиа по умолчанию хранится 30 дней, записи админ-истории — 90 дней, кэш транскрипций — максимум 30 дней и 1000 записей. Эти значения можно менять через переменные окружения.

## Как работает

- `bot.py` — `process_transcription` `file_id` кэш + `verbose` + `AUTO_PROOF` + `tone`
- `stt.py` — `ffmpeg` `highpass` + `Groq`/`local` + `chunk 600с`
- `tone.py`/`checker.py`/`summary.py` — `Groq Chat`, резервные API требуют opt-in
- `prefs.py` — `user_prefs.json` per-user

## Лимиты

`20MB` файл, `25MB` wav, `>60 мин` отклоняется, `Groq Chat +0.4с` `~$0.00004`.

## Разработка

```bash
python3 -m py_compile bot.py stt.py
.venv/bin/pytest tests/test_checker.py  # маты остаются
./backup.sh  # tar usage.db + user_prefs
```

MIT
