# План переноса AudioDecoderBot на чистый Rust

Статус: план утверждён, реализация начата (Этап 0).
Источник истины по поведению: Python-реализация в корне репозитория (удаляется на Этапе 16).

---

## 0. Цель и критерии готовности

**Цель:** runtime без Python — один бинарник, без `python`, без `pip`, без `faster-whisper`.
ffmpeg остаётся системной зависимостью (это не Python, это нормально).

**Definition of Done:**

- `docker compose up` поднимает контейнер из multi-stage `rust` builder → `debian-slim`, в образе нет `/usr/lib/python*`, нет `requirements.txt`
- `fly.toml` → `[processes] app = "/app/audio-decoder-bot"`
- Все ~30 тестов из `tests/` переписаны на Rust и проходят
- CI: `fmt` + `clippy -D warnings` + `test` + `cargo audit` + `docker build` — зелёные
- Поведение Telegram-бота неотличимо: те же тексты, кнопки, `callback_data`, промпты
- `usage.db` и `user_prefs.json` переносятся без конвертации (совместимая схема)

---

## 1. Инвентарь: что переносим

| Python-модуль | Строк | Назначение | Rust-модуль |
|---|---|---|---|
| `config.py` | 126 | env, валидация, `get_effective_mode` | `src/config.rs` |
| `prefs.py` | 134 | 99 языков, per-user язык/тон, JSON-персист | `src/prefs.rs` |
| `stt.py` | 395 | ffmpeg, Groq/OpenAI/local STT, chat fallback | `src/stt/{mod,ffmpeg,groq,openai,local}.rs` |
| `tone.py` | 67 | разметка интонации | `src/ai/tone.rs` |
| `checker.py` | 67 | корректура транскриба | `src/ai/checker.rs` |
| `summary.py` | 43 | пересказ | `src/ai/summary.rs` |
| `bot.py` | 1723 | диспетчер, хендлеры, кэши, донаты, LRU, rate-limit | `src/bot/{mod,commands,media,actions,donate}.rs`, `src/cache.rs` |
| `admin_panel.py` | 781 | админка, статус хостинга | `src/admin.rs` |
| `stats.py` | 586 | SQLite, аналитика, retention | `src/db/{mod,models}.rs`, `db/migrations/` |
| `metrics.py` | 28 | метрики процесса | `src/metrics.rs` + `GET /metrics` |
| `run.py` | 6 | точка входа | `src/main.rs` |
| `tests/*` | ~500 | 3 файла, ~25 тестов | `tests/*.rs` |

### Критичные элементы (потеря = регресс поведения)

- 7 LRU-кэшей в `bot.py:172-183` (`last_media_by_chat`, `last_text_by_chat`, `last_text_by_media_id`,
  `last_text_by_msg_id`, `last_file_by_msg_id`, `last_lang_by_msg_id`, `last_author_by_msg_id`)
- IDOR-защита `act:*` через `last_author_by_msg_id` (`bot.py:1094`)
- Burst pacing middleware 0.2 с/юзер (`bot.py:99`)
- Цепочка фолбэков Groq→Cerebras→Mistral→OpenAI с opt-in (`stt.py:90`) и классификация retryable (`stt.py:73`)
- «Не платные фолбэки по умолчанию» — `ALLOW_PAID_CHAT_FALLBACKS=false` (`stt.py:103`)
- Защита CSV от formula injection (`stats.py:467`)
- Media quota eviction по mtime (`bot.py:281`)
- Все промпты — дословно (раздел 6)

---

## 2. Целевой стек

```toml
[dependencies]
teloxide           = "0.17"      # Telegram Bot API, dptree-диспетчер
tokio             = "1"         # features = ["full"]
async-openai       = "0.43"      # Groq/OpenAI/Cerebras/Mistral (OpenAI-совместимые)
reqwest            = "0.12"     # сырой multipart для Groq-экзотики
axum               = "0.8"      # health/metrics HTTP-сервер
sqlx               = "0.9"      # SQLite (WAL), features = ["runtime-tokio","sqlite"]
serde              = "1"        # + derive
serde_json         = "1"
dotenvy            = "0.15"     # .env
tracing            = "0.1"
tracing-subscriber = "0.3"      # + env-filter, fmt, json
anyhow             = "1"
thiserror          = "2"
lru                = "0.12"     # LRU-кэши
regex              = "1"
chrono             = "0.4"
csv                = "1"
tempfile           = "3"
tokio-util         = "0.7"
futures-util       = "3"
sysinfo            = "0.33"     # CPU/RSS/диск (замена psutil)
num_cpus           = "1"
uuid               = "1"        # payload доната
whisper-rs         = "0.16"     # локальный STT (whisper.cpp), optional-feature
```

Проверенные версии (crates.io/docs.rs, 15.12.2026): `teloxide 0.17.0`, `sqlx 0.9.1`,
`whisper-rs 0.16.0`, `async-openai 0.43.0`. Остальные фиксировать через `cargo add` на момент
старта этапа; пины — в `Cargo.lock`.

### Опасности API, которые проверяются первым делом

- `async-openai` 0.43 **не имеет** полей `timestamp_granularities` (Groq verbose_json) и
  `reasoning_effort` (Groq gpt-oss). Это нестандартные расширения OpenAI-схемы → Groq-verbose и
  gpt-oss писать **сырым multipart/JSON через `reqwest`**, `async-openai` — только для стандартной схемы.
- `teloxide` 0.17: `Dispatcher::builder(...).enable_ctrlc_handler()`, `PollingBuilder::drop_pending_updates()`,
  `dptree::case!` для маршрутизации, `dialogue::InMemStorage<State>` для FSM.
- `sqlx` 0.9: compile-time макросы требуют живой БД → **offline mode** (`cargo sqlx prepare`,
  коммитить `.sqlx/`) либо `query_as` без макросов.

---

## 3. Структура Rust-проекта

```
audio-decoder-bot/
├── Cargo.toml
├── Cargo.lock
├── .sqlx/                       # offline-запросы sqlx (коммитится)
├── .env.example
├── db/
│   └── migrations/
│       ├── 20260101000000_init.sql
│       └── 20260101000100_add_event_columns.sql   # порт _ensure_columns
├── src/
│   ├── main.rs                  # bootstrap, validate_config, dispatcher
│   ├── config.rs                # env + валидация (порт config.py)
│   ├── error.rs                 # thiserror-иерархия
│   ├── text.rs                  # все текстовые константы Telegram
│   ├── prefs.rs                 # порт prefs.py
│   ├── cache.rs                 # LRU-обёртки (7 кэшей)
│   ├── rate_limit.rs            # sliding window + tier lookup
│   ├── pacing.rs                # middleware burst pacing
│   ├── metrics.rs               # sysinfo + счётчики (порт metrics.py)
│   ├── cleanup.rs               # медиа-Retention + prune БД, 24h loop
│   ├── server.rs                # axum: /health, /metrics
│   ├── stt/
│   │   ├── mod.rs               # transcribe_file — оркестратор
│   │   ├── ffmpeg.rs            # convert_to_wav, get_audio_duration, chunking
│   │   ├── groq.rs              # transcribe_groq, transcribe_groq_verbose
│   │   ├── openai.rs            # transcribe_api
│   │   └── local.rs             # whisper-rs (feature = "local-stt")
│   ├── ai/
│   │   ├── mod.rs               # chat_with_fallback + retryable-классификация
│   │   ├── tone.rs
│   │   ├── checker.rs
│   │   ├── summary.rs
│   │   └── reply_draft.rs       # _draft_reply_to_transcript + 4 стиля
│   ├── db/
│   │   ├── mod.rs               # порт stats.py (queries)
│   │   └── models.rs            # структуры Users/Events/Cache/Blocked/Limits
│   ├── bot/
│   │   ├── mod.rs               # schema(), dispatcher, set_my_commands
│   │   ├── commands.rs          # /start /help /about /auto /donate /summary …
│   │   ├── media.rs             # handle_media/document + process_transcription
│   │   ├── actions.rs           # act:* (ton/check/sum/reply/rtone/lang)
│   │   └── donate.rs            # Stars-инвойс, FSM, pre_checkout, payment
│   └── admin.rs                 # админка + статус хостинга
├── tests/
│   ├── checker.rs
│   ├── smoke.rs
│   └── production_safety.rs
└── assets/prompts/              # промпты в файлах (include_str!)
```

**Решение по workspace:** один крейт — проект не избыточен, offline-режим `sqlx` и
`cargo sqlx prepare` проще в одном крейте. `whisper-rs` — **optional feature** `local-stt`,
а не отдельный крейт.

---

## 4. Этапы миграции

### Этап 0 — Фундамент и «нулевой» бот (1–2 дня)

ШАГ 1: [выполнен] Каркас крейта — `Cargo.toml`, `.gitignore` (`/target`), `src/main.rs`, `src/error.rs`
ШАГ 2: [выполнен] `src/config.rs` — полный порт `config.py:1-126` (44 env, `validate_config`, `get_effective_mode`)
ШАГ 3: [выполнен] `src/server.rs` — axum `GET /` и `GET /health` → `"ok"` (порт `bot.py:1565`)
ШАГ 4: [выполнен] `cargo build` + `cargo clippy -- -D warnings` + `cargo fmt --check` — self-verification

### Этап 1 — Telegram-каркас и все тексты (2–3 дня)

СТАТУС: [выполнен]

- `src/bot/mod.rs`: `Dispatcher::builder(bot, schema()).enable_ctrlc_handler()`, polling с `drop_pending_updates()` (порт `bot.py:1689-1693`)
- `schema()` на `dptree::case!`: `Update::filter_message()` / `filter_callback_query()`
- **Критично:** порядок регистрации хендлеров сохранить — catch-all `fallback_text` (`bot.py:1708`)
  обязан быть **последним**, иначе он съест `/admin`. В teloxide ветви `.branch()` вычисляются по
  порядку — fallback выносится в последнюю ветку `message_handler`
- Текстовые константы — дословно: `START_TEXT` (`bot.py:49`), `get_help_text` (`bot.py:63`,
  `parse_mode=Markdown` — **именно legacy Markdown**), `DONATE_MENU_TEXT` (`bot.py:347`),
  `RATE_LIMIT_TEXT` (`bot.py:405`), `DAILY_LIMIT_TEXT` (`bot.py:410`), `cmd_about` (`bot.py:769-798`)
- `set_my_commands`: `base_cmds` (10 шт, `bot.py:1641`) → `BotCommandScopeDefault`;
  `admin_cmds` (15 шт, `bot.py:1654`) → `BotCommandScopeChat` для каждого `ADMIN_IDS` (`bot.py:1670-1679`)

### Этап 2 — Prefs и кэши (1–2 дня)

СТАТУС: [выполнен]

- `src/prefs.rs` — порт `prefs.py`: `WHISPER_LANGS` (99 кодов, `prefs.py:17-27`), `LANG_NAMES`
  (44 записи, `prefs.py:30-36`), `RESERVED_CODES` (`prefs.py:56`), все геттеры/сеттеры
  (`prefs.py:58-118`), JSON `{ "langs": {...}, "tones": {...} }`, атомарная запись `.tmp` + rename
  (`prefs.py:79-88`), `set_user_lang` → `Result<(), PrefsError>` (в Python кидает `ValueError`)
- `src/cache.rs` — 7 LRU через `lru::LruCache` + `Mutex`:
  `last_media_by_chat` (500, значение — `MediaRef`, а не целый `Message`),
  `last_text_by_chat` (500), `last_text_by_media_id` (1000), `last_text_by_msg_id` (1000),
  `last_file_by_msg_id` (1000), `last_lang_by_msg_id` (1000), `last_author_by_msg_id` (1000)
  — `LruCache::get` обновляет позицию, что ровно воспроизводит `move_to_end` из `LRUDict` (`bot.py:153`)

### Этап 3 — SQLite и аналитика (3–4 дня)

СТАТУС: [выполнен]

- `db/migrations/0001_init.sql` — дословно схема `stats.py:45-91`:
  `users`, `events` (с `file_id`/`local_path`/`file_size`/`duration`/`tg_message_id`),
  `transcript_cache` (PK `(file_id, lang)`), `blocked_users`, `user_limits`
  (CHECK `tier IN ('standard','boosted','unlimited')`) + индексы `idx_events_user_time`,
  `idx_events_time`, `idx_users_lower` (на `lower(username)`), `idx_cache_file` (`stats.py:69-80`)
- `db/migrations/0002_add_event_columns.sql` — порт `_ensure_columns` (`stats.py:26-38`) для старых БД.
  **Критично:** у пользователя уже есть `usage.db` со старой схемой — без этой миграции админка упадёт
- `src/db/mod.rs` — порт всех функций `stats.py`: `log_event` (96), `get_stats` (140),
  `get_daily_count` (153), `get_users_page` (169), `get_user_profile` (197), `get_feed_page` (242),
  `get_history` (263), `get_media_for_user` (291), `get_event` (321), `get_cached` (332),
  `put_cached` (344), `prune_expired_data` (357), `get_top_week` (403), `export_csv` (421),
  `_safe_csv_cell` (467), `is_blocked` (474), `get_user_limit_tier` (489), `set_user_limit_tier` (504),
  `block_user` (531), `unblock_user` (545), `list_blocked` (558), `resolve_user_id` (569)
- Тонкости, которые легко потерять:
  - `lang_used`/`lang` пишется как `"auto"` вместо NULL (`stats.py:108,117`)
  - `export_csv` — `utf-8-sig` (BOM) + защита ячеек, начинающихся с `= + - @ \t \r` (`stats.py:469`)
  - `export_csv` валидирует `@username` regex `[a-z0-9_]{1,32}` и при невалидном тихо выгружает **всё** (`stats.py:429-437`)
  - `get_user_limit_tier` при ошибке БД → `"standard"` + лог (`stats.py:500`); `is_blocked` при ошибке → `false` (`stats.py:482`)
  - `init_db` создаёт `DB_PATH.parent` (`stats.py:41`)
- WAL: `SqliteConnectOptions::new().create_if_missing(true).journal_mode(Wal).busy_timeout(5s).synchronous(Normal)`
- Пули: **не** один коннект на запрос (Python открывал новый на каждый вызов — тормозит).
  `SqlitePool` с `max_connections(4)`; WAL позволяет параллельные читатели
- Offline mode: `cargo install sqlx-cli && cargo sqlx prepare` → коммитить `.sqlx/`

### Этап 4 — ffmpeg/ffprobe и аудио-конвейер (2 дня)

СТАТУС: [выполнен]

- `convert_to_wav` (`stt.py:150`) — **точные** аргументы:
  `-hide_banner -loglevel error -threads 0 -i IN -af "highpass=f=200,dynaudnorm=f=150:g=15,loudnorm=I=-16:TP=-1.5:LRA=11" -ar 16000 -ac 1 -c:a pcm_s16le -y OUT`
- **fallback без фильтров** при ненулевом exit code (`stt.py:173-184`) — обязателен:
  `dynaudnorm`/`loudnorm` есть не во всех сборках ffmpeg
- Проверка «файл создан и не пуст» (`stt.py:185`)
- `get_audio_duration` (`stt.py:382`) — `ffprobe -v error -threads 0 -show_entries format=duration
  -of default=noprint_wrappers=1:nokey=1`, при ошибке → `None`
- Чанкование (`stt.py:275`): `ffmpeg -i WAV -f segment -segment_time {MAX_DURATION_SEC} -c copy chunk_%03d.wav`
- Запуск через `tokio::process::Command` с `stdout/stderr = Stdio::piped()`

### Этап 5 — STT-провайдеры (3–4 дня)

СТАТУС: [выполнен]

- `src/stt/groq.rs`:
  - `transcribe_groq` (`stt.py:246`) — `POST {GROQ_BASE_URL}/audio/transcriptions`, multipart:
    `file`, `model`, `response_format=json`, опц. `language`
  - **fallback без `language`**, если провайдер ругается на `language` (`stt.py:263-269`)
  - `transcribe_groq_verbose` (`stt.py:210`) — `response_format=verbose_json` + `timestamp_granularities[]=segment`,
    разбор сегментов → `MM:SS — текст` (`stt.py:240-243`), при отсутствии сегментов → `.text`
  - **исключение:** `distil-whisper-large-v3-en` не принимает `language` (`stt.py:218,259`)
- `src/stt/openai.rs`: `transcribe_api` (`stt.py:189`) — `whisper-1`, `response_format=text`,
  опц. `language`, `prompt`; порог чанкинга 24MB (`stt.py:195`)
- `src/stt/mod.rs` — оркестратор `transcribe_file` (`stt.py:348`): приоритет `groq > api > local`;
  `ALLOW_LOCAL_STT_FALLBACK=false` → при ошибке Groq **бросаем ошибку, НЕ грузим локальную модель**
  (`stt.py:364-367`) — критично для теста `test_groq_failure_does_not_load_local_whisper_by_default`;
  tempdir через `tempfile::TempDir` — автоудаление в `Drop`
- `src/stt/local.rs` (feature `local-stt`) — **whisper-rs** вместо `faster-whisper`:
  `WhisperContext::new_with_params(path, WhisperContextParameters::default())` — модель теперь GGML-файл
  (`ggml-small.bin`), а не HF-репозиторий; `FullParams::new(SamplingStrategy::Beam { beam_size: 5 })`
  + `set_language(Option<&str>)`; VAD через `whisper-rs-vad` (проверить актуальность)
  - **отличия от faster-whisper:** `best_of=5`, `condition_on_previous_text`,
    `compression_ratio_threshold=2.4`, `log_prob_threshold=-1.0`, `no_speech_threshold=0.6`
    (`stt.py:324-342`) — часть порогов в whisper.cpp имеет другие эквиваленты; качество будет отличаться.
    **Главный риск миграции** → раздел 10
  - предзагрузка модели в фоне при старте (`bot.py:1627-1634`) — `tokio::task::spawn_blocking`

### Этап 6 — LLM-слой и промпты (2–3 дня)

СТАТУС: [выполнен]

- `src/ai/mod.rs` — порт `chat_with_fallback` (`stt.py:90`):
  - провайдеры: **Groq всегда**; Cerebras/Mistral/OpenAI — **только** при `ALLOW_PAID_CHAT_FALLBACKS=true` (`stt.py:103-112`)
  - если ни одного ключа → ошибка `"no chat client / all failed: no keys"` (`stt.py:134`)
  - `reasoning_effort` — **только** провайдеру `groq` и только если модель содержит `"gpt-oss"` (`stt.py:123-124`) → сырой JSON через `reqwest`
  - возвращать `(String, String)` — `(текст, "provider:model")` вместо объекта OpenAI SDK
- `_is_retryable_chat_error` (`stt.py:73`) — **дословно**: статусы `408, 425, 429, 500, 502, 503, 504`
  → retryable; иначе по имени типа ошибки: содержит `timeout`, `connection`, `network`, `ratelimit` → retryable;
  **не-retryable → немедленный raise, БЕЗ фолбэка** (`stt.py:129-130`)
- `src/ai/tone.rs` — `SYSTEM_PROMPT` из `tone.py:23` **дословно**, `temperature=0.25`, `max_tokens=2048`,
  обрезка до 3000 символов + `"..."` (`tone.py:49-51`), проверка «есть `[` и `]`» → иначе исходный текст (`tone.py:54-56`)
- `src/ai/checker.rs` — `SYSTEM_PROMPT` из `checker.py:8` **дословно**, `temperature=0.15`, `max_tokens=2048`,
  обрезка до 3500 (`checker.py:38`), защита «слишком длинный ответ» `len(fixed) > len(raw)*1.6` → исходник (`checker.py:61`),
  снятие обрамляющих кавычек `" ' “ «` (`checker.py:65`)
- `src/ai/summary.rs` — `SYSTEM_PROMPT` из `summary.py:8` **дословно**, `temperature=0.3`, `max_tokens=700`,
  порог **300 символов** → `""` (`summary.py:30`), обрезка до 3500
- `src/ai/reply_draft.rs` — порт `_draft_reply_to_transcript` (`bot.py:1057`):
  `_REPLY_DRAFT_PROMPT` (`bot.py:988`) **дословно**; 4 стиля `business/friendly/humorous/neutral`
  → `REPLY_TONE_LABELS` (`bot.py:940`), `_REPLY_STYLE_GUIDES` (`bot.py:948`) **дословно**;
  температуры `0.55 / 0.9 / 0.65 / 0.4`, дефолт `0.8` (`bot.py:979-984`);
  `max_tokens=480`, `reasoning_effort="low"` (`bot.py:1082-1084`); вход обрезается до 6000 символов + `…` (`bot.py:1059`);
  `_clean_reply_draft` (`bot.py:1043`): снятие пар кавычек `" ' « » “ ” „ “`,
  удаление преамбулы регексом `^(?:черновик|вариант ответа|ответ|вот ответ|вот черновик)\s*:\s*`,
  для стилей `Юмористический`/`Нейтральный` — обрезка до первого предложения

### Этап 7 — Rate limit, pacing, блокировки (1–2 дня)

СТАТУС: [выполнен]

- `src/rate_limit.rs` — порт `_is_rate_limited` (`bot.py:301`): sliding window 60 с,
  `VecDeque<f64>` на пользователя в `Mutex<HashMap<i64, VecDeque<f64>>>`,
  периодическая чистка каждые 100 проверок (`bot.py:307-313`)
- Тир-лимиты (`bot.py:325`): `unlimited` → `None`, `boosted` → 20, `standard` → `RATE_LIMIT_PER_MIN`
- `_check_rate_limit` (`bot.py:419`) — **разные пути для message и callback**:
  callback → `cb.answer("⏳ Слишком часто, подожди 1 мин", show_alert=true)`;
  message → `RATE_LIMIT_TEXT` с `DONATE_KB`; оба: сначала `stats.is_blocked` → `"⛔ Вы заблокированы"`;
  `DONATE_EXCLUDED_USERS` → **полный bypass** (`bot.py:431,448`)
- `src/pacing.rs` — burst pacing (`bot.py:99`): для каждого юзера — минимум 0.2 с между обработкой
  апдейтов; чистка карты каждые 100 проверок (`bot.py:117-119`). Применяется и к message, и к callback
- `UPDATE_CONCURRENCY_LIMIT` (`config.py:42`) → лимит параллельных задач в dispatcher

### Этап 8 — Медиа-конвейер и кэш транскриптов (3–4 дня)

СТАТУС: [выполнен]

- `src/bot/media.rs` — порт `process_transcription` (`bot.py:1329`):
  - тип медиа → `media_type` = `голосовое|кружок|видео|аудио|файл` (**русские строки — они в БД и в логике отправки**)
  - проверка лимита размера **до** скачивания (`bot.py:1369`) и **после** (`bot.py:1409`)
  - проверка длительности > `MAX_INPUT_DURATION_SEC` (`bot.py:1419`)
  - verbose для аудио > 150 с (`bot.py:1448`) → `transcribe_groq_verbose`, при ошибке → обычный `transcribe_file`
  - **кэш по `(file_id, lang)`** (`bot.py:1439-1446`) → при cache-hit пропускаем STT целиком
  - `AUTO_PROOF` (`bot.py:1468`) — авто-коррекция после STT
  - `force_tone` → `tone::annotate_tone`
  - разбиение на сообщения по **4096 символов** с паузой **0.3 с** (`bot.py:1514-1520`)
  - `_cache_text` (`bot.py:217`) → запись в 7 LRU
  - `stats.log_event` (`bot.py:1533`) с `file_id`, `local_path`, `file_size`, `duration`, `tg_message_id`
- `handle_media` (`bot.py:1308`) и `handle_document` (`bot.py:1319`): фильтр `is_audio_document` (`bot.py:188`) —
  расширения `.mp3 .m4a .wav .ogg .oga .flac .aac .wma .opus .mp4 .mov .avi .mkv` **или** mime `audio/*`/`video/*`
- `_save_media_copy` (`bot.py:248`): путь `MEDIA_DIR/{YYYY-MM-DD}/{user_id}_{message_id}_{media_type}.{ext}`,
  пробелы → `_` (`bot.py:270`); расширения по типу: голосовое→ogg, кружок→mp4, видео→mp4, аудио→mp3, файл→ogg (`bot.py:263-269`);
  **quota eviction** — при превышении `MAX_MEDIA_STORAGE_MB` удалять самые старые по mtime (`bot.py:281-288`);
  блокировка `MEDIA_STORAGE_LOCK` (`bot.py:90`) → `tokio::sync::Mutex`

### Этап 9 — Команды и `act:*`-кнопки (3 дня)

СТАТУС: [выполнен]

- `src/bot/commands.rs`: `cmd_auto` (802), `cmd_ton` (816), `cmd_summary`/`/sum` (1267), `cmd_check` (852)
- **динамический хендлер языка** (`bot.py:827`): регексп `^/([a-z]{2,3})(?:@\w+)?\s*$` на lowercase-тексте;
  проверка `RESERVED_CODES`; проверка по `WHISPER_LANGS`; невалидный код — **молча игнорировать** (`bot.py:838-839`)
- `_get_target_media` (`bot.py:210`): приоритет **reply с медиа** → `last_media_by_chat`
- `cmd_check`: выбор текста — reply на сообщение бота (заголовки `📝 Текст:` / `🎭 Текст` / `✅ Проверено:`)
  → reply на своё медиа (`last_text_by_media_id`) → `last_text_by_chat` (`bot.py:860-880`);
  порог длины < 5 символов → отказ; разбиение на 4096 с паузой **0.2 с** (`bot.py:918`)
- `cmd_summary`: порог **300 символов** (`bot.py:1284`)
- `src/bot/actions.rs` — `act_callback` (`bot.py:1113`), `callback_data` **дословно**:
  `act:ton:{msg_id}`, `act:check:{msg_id}`, `act:sum:{msg_id}`, `act:reply:{msg_id}`,
  `act:rtone:{msg_id}:{slug}`, `act:lang:{msg_id}:{code}`
- `_result_kb` (`bot.py:927`) — 4 кнопки: 🎭 Тон / ✅ Check / 📌 Summary / 💬 Подготовить ответ
- `_reply_tone_kb` (`bot.py:1020`) — 4 стиля, 2 в ряд, `✓` у выбранного
- **IDOR-защита** `_check_act_owner` (`bot.py:1094`) — кликающий должен быть автором (или админом);
  если автора нет — разрешено только в личке
- Заголовки `📝 Текст:\n`, `🎭 Текст с интонацией:\n`, `✅ Проверено:\n`, `📌 Кратко:\n`
  → константа `HEADER_PREFIXES` + `strip_header` (`stt.py:57-71`)

### Этап 10 — Донаты Stars (2 дня)

СТАТУС: [выполнен]

- FSM `DonateStates::WaitingAmount` — `dialogue::InMemStorage<State>` или `HashMap<i64, State>` в `Mutex`
- Меню `_build_donate_menu_kb` (`bot.py:356`): пресеты звёзд по 3 в ряд (первые 6 из `DONATE_STARS_PRESETS`),
  «✍️ Своя сумма», «☕ Monobank (карта)» (URL-кнопка, если `DONATE_URL` задан),
  «💳 Номер карты» (только если `DONATE_CARD` задан), «⬅️ Закрыть»
- `donate:stars:{n}`, `donate:custom`, `donate:show_card`, `donate:close`, `donate:menu`
- Инвойс (`bot.py:376`): `provider_token=""`, `currency="XTR"`, `prices=[LabeledPrice{label:"Донат", amount:stars}]`,
  `payload = "donate:{user_id}:{stars}:{uuid}"`, `title="Поддержка AudioDecoderBot"`, description с числом звёзд
- `pre_checkout_query` (`bot.py:667`) — `ok=true` только если payload начинается с `"donate:"`
- `successful_payment` (`bot.py:675`) — очистить FSM, ответ «🙏 Спасибо…»,
  залогировать `total_amount` и `telegram_payment_charge_id`
- Донат только в личке (`_is_private_chat`, `bot.py:565`) — во всех точках входа
- `DONATE_MIN_STARS`/`MAX_STARS` — кламп

### Этап 11 — Админка (4–5 дней) — самый объёмный блок

СТАТУС: [выполнен]

- Меню `_admin_kb` (`admin_panel.py:21`) — 9 кнопок дословно:
  `🖥 Статус сервера`→`adm:status`, `📊 Статистика`→`adm:stats`, `📈 Топ недели`→`adm:top`,
  `🏆 Пользователи и рейтинг`→`adm:users:most:0`, `🕘 Последние 20`→`adm:feed:0`,
  `🧹 Очистить media`→`adm:clearmedia`, `🧼 Запустить cleanup`→`adm:cleanup`,
  `📥 Скачать CSV (всё)`→`adm:csv:all`, `◀️ Назад`→`adm:close`
- `adm:menu` — меню с числами
- `adm:clearmedia` → подтверждение `_confirm_clear_media_kb` (`adm:clearconfirm` / `adm:menu`) → `adm:clearconfirm` удаляет всё
- `adm:users:{order}:{page}` — пагинация 10/стр, сортировка most/least, переключатель порядка (`admin_panel.py:209`)
- `adm:profile:{user_id}` — профиль + `_user_profile_kb` (`admin_panel.py:225`):
  📜 История / 📎 Медиа / ⛔ Забанить (или ✅ Разбанить) /
  3 кнопки тира (`adm:tier:{uid}:{standard|boosted|unlimited}`) / ◀️ К списку
- `adm:hist:{uid}:{page}` — `_hist_nav_kb` (`admin_panel.py:337`): пагинация, 📎 Медиа, 📥 CSV, 👤 Профиль, ◀️ К списку
- `adm:media:{uid}:{page}` — `_media_nav_kb` (`admin_panel.py:351`), кнопки `adm:dl:{event_id}`
- `adm:dl:{event_id}` (`admin_panel.py:711`) — приоритет `file_id`, при ошибке/отсутствии — локальный файл;
  выбор метода по `media_type` (`голосовое`→`send_voice`, `кружок`→`send_video_note`,
  `видео`→`send_video`, `аудио`→`send_audio`, иначе `send_document`) + `caption`
- `adm:csv:{uid|all}` — `export_csv` → `send_document` → удалить временный файл (`admin_panel.py:763-774`)
- `adm:ban:{uid}` / `adm:unban:{uid}` — **защита админа**: нельзя менять доступ администратора (`admin_panel.py:688`)
- `adm:close` — удалить сообщение, при ошибке — отредактировать в «Меню закрыто.»
- `adm:cleanup` → `cmd_cleanup`
- Команды админа: `/admin` (`bot.py:710`), `/status` (`admin_panel.py:364`), `/users` (385), `/history` (392),
  `/block` (415), `/unblock` (433), `/blocked` (453), `/clearmedia` (468), `/delmedia` (521),
  `/cleanup` (`bot.py:534`), `/broadcast` (`bot.py:743`)
  - **`/delmedia` — защита от path traversal**: `resolve()` + проверка, что путь внутри `MEDIA_DIR` (`admin_panel.py:529-536`)
  - `/broadcast`: текст из reply или аргумента; список юзеров из `users`; пауза **0.05 с** между отправками;
    отчёт `📣 Отправлено: X, ошибок: Y` (`bot.py:768`)
- `get_bot_status` (`admin_panel.py:34`) — порт всех блоков, **длина < 4096**:
  `platform.node`, PID, состояние процесса → `sysinfo`; версия Python → **версия Rust**
  (`env!("CARGO_PKG_VERSION")` + `std::env::consts`); uptime → `Instant::elapsed()`;
  health endpoint → TCP-connect к `127.0.0.1:PORT` с таймаутом 250 мс (`admin_panel.py:148-152`);
  режим STT, путь к ffmpeg; `ADMIN_IDS` задан?; активные запросы; последнее/среднее/мин/макс время ответа
  из `VecDeque` (50); ошибки; время последней активности; CPU/RSS/потоки → `sysinfo`;
  память контейнера → `/sys/fs/cgroup/memory.current` + `memory.max` и fallback
  `/sys/fs/cgroup/memory/memory.usage_in_bytes` (`admin_panel.py:124-142`); диск → `sysinfo::Disks`;
  медиа: количество файлов, суммарный размер, % от квоты, ошибка обхода не должна ронять (`admin_panel.py:71-86`);
  SQLite: размер `usage.db` + `-wal` + `-shm` (`admin_panel.py:89-101`); юзеры/события/сегодня/7д/заблокировано;
  последняя очистка: `_last_media_cleanup_status` (`bot.py:522`) → `Mutex<Option<CleanupStatus>>`

### Этап 12 — Retention, cleanup, метрики (1–2 дня)

СТАТУС: [выполнен]

- `_cleanup_media_locked` (`bot.py:478`) — удалить файлы старше `MEDIA_RETENTION_DAYS` по mtime,
  затем удалить пустые директории (сортировка по глубине, как в `bot.py:501`)
- `prune_expired_data` — вызов из `db`
- `_cleanup_loop` (`bot.py:547`) — Tokio-интервал **24 ч**, логирование `media_removed/media_failed`
- `_record_media_cleanup` / `_last_media_cleanup_status` → `Mutex<Option<CleanupStatus>>`
- `src/metrics.rs` — порт `metrics.py`: BOT_PID, BOT_RSS_MB, BOT_CPU_PCT, RAM_TOTAL/USED/PCT,
  DISK_TOTAL/USED/FREE, USERS, EVENTS, CACHE, MEDIA_FILES, MEDIA_MB —
  как `axum::GET /metrics` в JSON + одноразовый CLI-режим (`--metrics` печатает и выходит)

### Этап 13 — Тесты (4–5 дней)

СТАТУС: [выполнен]

| Python-тест | Rust-тест | Что проверяет |
|---|---|---|
| `test_lru_eviction` | `cache::tests` | LRU-вытеснение |
| `test_rate_limit_allows_ten...` | `rate_limit::tests` | 10 запросов/мин, 11-й блокируется |
| `test_burst_pacing_spreads_updates...` | `pacing::tests` | интервал ≥ 0.19 с между 10 апдейтами |
| `test_start_is_not_rejected_by_request_rate_limit` | `commands::tests` | `/start` не блокируется rate-limit'ом |
| `test_cleanup_removes_only_expired_media` | `cleanup::tests` | удаляются только старые |
| `test_media_copy_evicts_old_files_before_exceeding_quota` | `media_store::tests` | eviction до превышения квоты |
| `test_language_action_rejects_audio_over_duration_limit` | `actions::tests` | слишком длинное аудио не транскрибируется |
| `test_result_keyboard_replaces_english_with_reply_draft_action` | `actions::tests` | **точный** список `callback_data` |
| `test_reply_draft_uses_transcript_as_bounded_input` | `reply_draft::tests` | обрезка до 6000, `max_tokens=480`, `temperature=0.8`, `reasoning_effort=low` |
| `test_reply_draft_callback_returns_draft_without_sending_it_as_user` | `actions::tests` | черновик приходит ответом |
| `test_reply_tone_keyboard_has_four_styles` | `reply_draft::tests` | 4 стиля, порядок кнопок |
| `test_reply_tone_callback_regenerates_draft_in_selected_style` | `actions::tests` | `✓ Деловой` в выбранном |
| `test_draft_prompt_uses_requested_tone` | `reply_draft::tests` | «Стиль ответа: Деловой» в промпте, `temp=0.55` |
| `test_friendly_reply_prompt_rejects_counselor_voice` | `reply_draft::tests` | запрет «не как человек за 40» |
| `test_humor_is_one_dry_line_and_neutral_is_one_sentence` | `reply_draft::tests` | обрезка до 1 предложения, `temp=0.65/0.4` |
| `test_admin_clear_callback_uses_callback_admin_identity` | `admin::tests` | очистка по admin_id из callback |
| `test_admin_cleanup_callback_uses_callback_admin_identity` | `admin::tests` | cleanup по admin_id |
| `test_broadcast_user_query_returns_ids_synchronously` | `db::tests` | только валидные id |
| `test_user_profiles_ranking_bans_and_limit_tiers` | `db::tests` + `admin::tests` | рейтинг, бан, тиры, `callback_data` профиля |
| `test_database_retention_prunes_events_and_bounds_transcript_cache` | `db::tests` | `{"events":1,"cache":2}` |
| `test_paid_chat_fallbacks_are_not_consulted_by_default` | `ai::tests` | без ключей → «no chat client», платные не трогаются |
| `test_chat_does_not_fallback_after_non_retryable_error` | `ai::tests` | 400 → без фолбэка |
| `test_groq_failure_does_not_load_local_whisper_by_default` | `stt::tests` | локальная модель не грузится |
| `test_csv_cells_are_safe_for_spreadsheet_formulas` | `db::tests` | `'=SUM(A1:A2)` |
| `test_about_command_is_registered` | `bot::tests` | хендлер зарегистрирован |
| `test_admin_panel_status_command_...` | `admin::tests` | статус содержит «Медиа: 1 файлов», «SQLite:», «Health endpoint:», «Последняя очистка:», длина < 4096 |
| `test_admin_commands_explain_missing_admin_access` | `admin::tests` | «Проверьте ADMIN_IDS» |
| `test_full_media_cleanup_requires_confirmation` | `admin::tests` | `["adm:clearconfirm","adm:menu"]` |
| `test_bot_admin_command_opens_restored_admin_panel` | `admin::tests` | `/admin` открывает панель |
| `test_checker.py::test_mats_preserved` | `ai::tests` (ignored без ключа) | маты сохранены, `privet→привет` |

Дополнительно (новое, чего нет в Python):
- `wiremock`/`httpmock` — мок HTTP для Groq/OpenAI: multipart, fallback-цепочка, retryable-классификация
- golden-тесты промптов: `tests/fixtures/prompts/*.txt` — сгенерировать из Python **до** удаления Python-кода
- `insta` — snapshot HTML/текстов админки
- `tempfile` + `serial_test` для тестов с общей БД

### Этап 14 — CI/CD (1–2 дня)

СТАТУС: [выполнен]

Заменить `.github/workflows/ci.yml`:

```yaml
jobs:
  fmt:        # cargo fmt --check
  clippy:     # cargo clippy --all-targets --all-features -- -D warnings
  test:       # cargo test --all-features --locked
  audit:      # cargo install cargo-audit && cargo audit
  deny:       # cargo install cargo-deny && cargo deny check
  build:      # cargo build --release --locked
  docker:     # docker build -t audio-decoder-bot:ci .
  sqlx:       # cargo sqlx prepare --check
```

Обязательно: `--locked` (Cargo.lock в репозитории), `--all-features` (ловить ошибки в `local-stt`),
`cargo sqlx prepare --check` для актуальности `.sqlx/`.

### Этап 15 — Docker, Fly, деплой (1–2 дня)

СТАТУС: [выполнен]

- `Dockerfile` — **multi-stage**:
  ```dockerfile
  FROM rust:1-slim AS builder
  WORKDIR /src
  COPY Cargo.toml Cargo.lock ./
  COPY src ./src
  COPY db ./db
  RUN cargo build --release --locked && strip target/release/audio-decoder-bot

  FROM debian:bookworm-slim
  RUN apt-get update && apt-get install -y --no-install-recommends \
      ffmpeg ca-certificates && rm -rf /var/lib/apt/lists/*
  RUN useradd -r -m bot
  COPY --from=builder /src/target/release/audio-decoder-bot /usr/local/bin/
  WORKDIR /app
  COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
  RUN mkdir -p /app/data && chown -R bot:bot /app
  USER bot
  EXPOSE 8080
  HEALTHCHECK CMD ["/usr/local/bin/audio-decoder-bot","--health-check"]
  ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
  CMD ["audio-decoder-bot"]
  ```
  - `docker-entrypoint.sh` — оставить (создание `/app/data`, `chown`, drop root), поменять `setpriv`-строку на бинарь
  - **в образе не должно быть Python** — проверить: `docker run --rm img sh -c "which python || echo OK"`
  - сборка whisper.cpp C++ требует `cmake`, `g++`, `make` в builder-стадии
- `docker-compose.yml` — те же тома (`bot_data:/app/data`), те же `env_file`, те же лимиты
  (2 CPU / 1.5 GB), healthcheck через `CMD` бинаря (не `python -c`), logging `10m × 3`
- `fly.toml`:
  - `[processes] app = "/app/audio-decoder-bot"` (было `python run.py`)
  - `[http_service]` — порт 8080, check `GET /health` — без изменений
  - `[vm] memory = '512mb'` — **учесть:** whisper.cpp в 512 MB не влезет → либо локальный STT только на
    self-hosted (Docker), либо поднять до `1gb`
  - `[mounts]` — `audio_decoder_data` → `/app/data` — без изменений
- `start.sh`/`stop.sh` — заменить `python.*run\.py` на `audio-decoder-bot`; `backup.sh` — без изменений
- `metrics.py` → `audio-decoder-bot --metrics`

### Этап 16 — Миграция данных и продакшн (1 день)

СТАТУС: [выполнен]

- **Миграция `usage.db`:** Rust-версия читает **ту же** БД. Перед деплоем: `cp usage.db usage.db.bak`;
  Rust-приложение при старте применяет миграцию `0002`. Проверить `PRAGMA table_info(events)` до/после
- **Миграция `user_prefs.json`:** формат совпадает (`{"langs":…,"tones":…}`) — копия не нужна.
  **Проверить:** `serde_json` с `HashMap<String,String>` и `HashMap<String,bool>` — Python писал `str(key)` для ключей
- **Миграция `media/`:** каталоги и имена совпадают → оставить на volume
- **Стратегия раскатки:**
  1. Собрать и прогнать локально с тестовым `BOT_TOKEN`
  2. Собрать Docker-образ, поднять рядом с Python-инстансом на другом токене
  3. Прогнать сценарии: голосовое, кружок, документ, `/ru`, `/ton`, `/check`, `/summary`, `/donate`,
     `/admin`, все `act:*` кнопки, `adm:*` кнопки, `/broadcast`, `/status`
  4. Сравнить вывод Python vs Rust **побайтово** на одном и том же аудио
  5. Остановить Python, переключить systemd/докер на Rust
  6. **Откат:** переключение обратно; `usage.db` совместим в обе стороны
- Удалить Python-файлы из репозитория **после** успешной раскатки (отдельный коммит), сохранив
  их в ветке `legacy-python` для сверки

---

## 5. Маппинг «горячих» мест Python → Rust

| Python | Rust | Сложность |
|---|---|---|
| `bot.py:147-168` `LRUDict` | `lru::LruCache` + `Mutex` | низкая |
| `bot.py:99` pacing middleware | `src/pacing.rs` + обёртка в `schema()` | средняя |
| `bot.py:301` sliding window | `HashMap<i64, VecDeque<f64>>` + `Mutex` | низкая |
| `bot.py:217` `_cache_text` | `src/cache.rs::cache_text` | низкая |
| `bot.py:248` `_save_media_copy` | `src/media_store.rs` + `tokio::sync::Mutex` | средняя |
| `bot.py:1329` `process_transcription` | `src/bot/media.rs` | высокая |
| `bot.py:1113` `act_callback` | `src/bot/actions.rs` | высокая |
| `stt.py:150` `convert_to_wav` | `src/stt/ffmpeg.rs` | низкая |
| `stt.py:90` `chat_with_fallback` | `src/ai/mod.rs` | средняя |
| `stt.py:318` `transcribe_local` | `src/stt/local.rs` (whisper-rs) | **высокая — отличие движка** |
| `stats.py:20` `_get_conn` | `sqlx::SqlitePool` | низкая |
| `stats.py:26` `_ensure_columns` | `db/migrations/0002` | низкая |
| `admin_panel.py:34` `get_bot_status` | `src/admin.rs::bot_status` + `sysinfo` | средняя |
| `bot.py:1565` aiohttp health | `axum` | низкая |
| `bot.py:343` `DonateStates` | `dialogue::InMemStorage<State>` | средняя |
| `bot.py:668` `pre_checkout_query` | `Update::filter_pre_checkout_query()` | низкая |

---

## 6. Промпты — перенести дословно

Файлы `tone.py:23`, `checker.py:8`, `summary.py:8`, `bot.py:948` (`_REPLY_STYLE_GUIDES`),
`bot.py:988` (`_REPLY_DRAFT_PROMPT`) содержат большие системные промпты с few-shot примерами.

**Процедура:** до удаления Python-кода выгрузить их в `tests/fixtures/prompts/*.txt` скриптом,
затем в Rust — `include_str!("../tests/fixtures/prompts/tone.txt")`. Тест сверяет `include_str!`
с ожидаемым значением → **гарантия, что промпт не поплыл при переносе**.

Строковые константы Telegram (тексты ответов, подписи кнопок, заголовки `📝 Текст:` /
`🎭 Текст с интонацией:` / `✅ Проверено:` / `📌 Кратко:`) — вынести в `src/text.rs` и покрыть
snapshot-тестами.

---

## 7. Конфигурация — полная карта env

| Переменная | Дефолт | Модуль Rust |
|---|---|---|
| `BOT_TOKEN` | `""` | `config.rs` |
| `OPENAI_API_KEY` | `""` | |
| `GROQ_API_KEY` | `""` | |
| `GROQ_MODEL` | `whisper-large-v3-turbo` | |
| `STT_MODE` | `auto` | `get_effective_mode()` |
| `WHISPER_MODEL` | `small` | `local.rs` (GGML-путь) |
| `WHISPER_DEVICE` | `cpu` | |
| `WHISPER_BEAM_SIZE` | `5` | |
| `WHISPER_CPU_THREADS` | `8` | |
| `WHISPER_VAD_MIN_SILENCE_MS` | `500` | |
| `WHISPER_LANGUAGE` | `""`→None | |
| `WHISPER_INITIAL_PROMPT` | `""`→None | |
| `GROQ_CHAT_MODEL` | `openai/gpt-oss-20b` | |
| `MISTRAL_API_KEY` / `MISTRAL_KEY` | `""` | |
| `MISTRAL_MODEL` | `mistral-small-latest` | |
| `CEREBRAS_API_KEY` / `CEREBRAS_KEY` | `""` | |
| `CEREBRAS_MODEL` | `llama3.1-8b` | |
| `USER_PREFS_PATH` | `user_prefs.json` | `prefs.rs` |
| `MEDIA_DIR` | `media` | `media_store.rs` |
| `MEDIA_RETENTION_DAYS` | `30` | |
| `MAX_MEDIA_STORAGE_MB` | `512` | |
| `EVENT_RETENTION_DAYS` | `90` | |
| `CACHE_RETENTION_DAYS` | `30` | |
| `MAX_TRANSCRIPT_CACHE_ENTRIES` | `1000` | |
| `ADMIN_IDS` | `""` | `HashSet<String>` |
| `USAGE_DB_PATH` | `usage.db` | `db/mod.rs` |
| `AUTO_PROOF` | `false` | |
| `ALLOW_PAID_CHAT_FALLBACKS` | `false` | `ai/mod.rs` |
| `ALLOW_LOCAL_STT_FALLBACK` | `false` | `stt/mod.rs` |
| `MAX_FILE_SIZE_MB` | `20` | |
| `MAX_DURATION_SEC` | `600` | `stt/ffmpeg.rs` |
| `MAX_INPUT_DURATION_SEC` | `3600` | |
| `RATE_LIMIT_PER_MIN` | `10` | `rate_limit.rs` |
| `UPDATE_CONCURRENCY_LIMIT` | `4` | dispatcher |
| `SIBLING_BOT_USERNAME` | `TextFixerBot` | `bot/commands.rs` |
| `SIBLING_BOT_LABEL` | `TextFixerBot — исправление текста` | |
| `DONATE_CARD` | `""` | `bot/donate.rs` |
| `DONATE_URL` | `""` | |
| `DONATE_MIN_STARS` | `1` | |
| `DONATE_MAX_STARS` | `100000` | |
| `DONATE_STARS_PRESETS` | `25,50,100,250,500` | |
| `DONATE_EXCLUDED_IDS` | `""` | |
| `SUPPORT_MILESTONES` | `5,7,9,11,13,15,17,19,21` | |
| `PORT` | `8080` | `server.rs` |

`.env.example` — обновить: убрать комментарии про Python, добавить `RUST_LOG`,
`WHISPER_MODEL_PATH` (новое: путь к GGML-файлу вместо HF-имени).

---

## 8. Логирование и наблюдаемость

| Python | Rust |
|---|---|
| `logging.basicConfig(INFO, "%(asctime)s\|%(levelname)s\|%(name)s\|%(message)s")` | `tracing_subscriber::fmt().with_env_filter(EnvFilter::from_default_env())` |
| `logger.info(f"cache hit {file_id} lang={eff_lang}")` | `info!(file_id, lang = ?lang, "cache hit")` |
| `logger.exception("...")` | `error!(error = ?e, "...")` |
| `_response_times: deque(maxlen=50)` | `VecDeque<f64>` в `Mutex` (для `/status`) |
| `_request_errors`, `_active_requests`, `_last_request_at` | `AtomicU64` / `Mutex<Option<Instant>>` |
| `metrics.py` | `src/metrics.rs` + `GET /metrics` |

Правило: **не логировать** токен, API-ключи, `file_id` целиком, `local_path` пользователей в публичных логах.
`ADMIN_IDS` — только факт «задан/нет».

---

## 9. Docker / Fly / эксплуатация — чеклист

- [ ] Multi-stage Dockerfile, финальный образ — `debian:bookworm-slim` + `ffmpeg` (~250 MB вместо ~1.2 GB с Python)
- [ ] Непривилегированный пользователь `bot`, `USER bot` в Dockerfile (в Python был `setpriv` в entrypoint)
- [ ] `HEALTHCHECK` через `audio-decoder-bot --health-check`
- [ ] `docker-compose.yml` — те же тома/лимиты/логирование
- [ ] `fly.toml` — процесс → бинарь; **поднять `memory` до `1gb`**, если включается локальный STT
- [ ] `backup.sh` — без изменений (работает с `usage.db`, `user_prefs.json`, `media/`)
- [ ] `start.sh`/`stop.sh` — переписать под бинарь
- [ ] `README.md` — раздел «Сборка из исходников», «Переменные окружения», «Локальный запуск», «Почему Rust»

---

## 10. Риски и митигации

| # | Риск | Вероятность | Влияние | Митигация |
|---|---|---|---|---|
| 1 | **Локальный STT: faster-whisper → whisper-rs = другой движок** (CTranslate2 vs whisper.cpp): другая точность, VAD, пороги, формат модели | высокая | среднее | Локальный STT — опциональный feature и **fallback**, не основной путь. Основной — Groq (как сейчас). Модель скачивается заранее (`ggml-small.bin`), `WHISPER_MODEL` → `WHISPER_MODEL_PATH`. Прогнать 20 реальных аудио и сравнить WER с Python |
| 2 | `async-openai` не поддерживает `timestamp_granularities` и `reasoning_effort` | высокая | среднее | Писать эти два вызова **сырым `reqwest`** (multipart + JSON). Остальное — `async-openai` |
| 3 | teloxide 0.17 API отличается от привычного aiogram: `dptree::case!`, диалоги, `PollingBuilder` | высокая | среднее | Собрать spike на 1 день: текстовый бот + inline-кнопки + FSM до начала основной работы |
| 4 | `sqlx` compile-time макросы требуют БД → CI падает | средняя | низкая | Offline mode: `cargo sqlx prepare` + коммит `.sqlx/`, проверка `--check` в CI |
| 5 | Порядок хендлеров: catch-all съест команды | средняя | высокое | Fallback — последняя ветка `schema()`; тест на `/admin`, `/ru` |
| 6 | Тексты/промпты разъезжаются при переносе | высокая | среднее | Golden-тесты на `include_str!` фикстур + snapshot-тесты текстов |
| 7 | Новый парсер `callback_data` (`act:`/`adm:`/`donate:`) | средняя | среднее | Единый enum `CallbackKind` + `FromStr` вместо `split(':')`; тест на каждый префикс |
| 8 | Потеря `\r\n`/BOM в CSV | низкая | низкая | `csv` + `utf-8-sig` (BOM писать вручную) |
| 9 | 512 MB Fly + локальная модель → OOM | средняя | высокое | Локальный STT только на Docker/self-hosted; на Fly — Groq |
| 10 | Разные пути к `media/` после деплоя | низкая | среднее | Абсолютные пути в `fly.toml` уже заданы; проверить `MEDIA_DIR` |
| 11 | Утечка секретов в логах/бинаре | низкая | высокое | Не печатать ключи; `cargo audit`; ревью `.env` |

---

## 11. Оценка трудозатрат

| Этап | Дней | Накопленно |
|---|---|---|
| 0 Фундамент | 1–2 | 2 |
| 1 Telegram-каркас | 2–3 | 5 |
| 2 Prefs + кэши | 1–2 | 7 |
| 3 SQLite | 3–4 | 11 |
| 4 ffmpeg | 2 | 13 |
| 5 STT-провайдеры | 3–4 | 17 |
| 6 LLM + промпты | 2–3 | 20 |
| 7 Rate limit + pacing | 1–2 | 22 |
| 8 Медиа-конвейер | 3–4 | 26 |
| 9 Команды + act:* | 3 | 29 |
| 10 Донаты | 2 | 31 |
| 11 Админка | 4–5 | 36 |
| 12 Cleanup + метрики | 1–2 | 38 |
| 13 Тесты | 4–5 | 43 |
| 14 CI | 1–2 | 45 |
| 15 Docker + Fly | 1–2 | 47 |
| 16 Миграция данных + раскатка | 1 | **48** |

**Итого: ~48 рабочих дней** (≈ 10 недель) для полного переноса «в чистый Rust» с полным покрытием
тестами и без регрессий по поведению.

**Ускоренные варианты:**
- **MVP (18–22 дня):** этапы 0–9 без админки, донатов, локального STT, CSV и `/status`.
  Остаётся рабочий STT-бот с `/ru`, `/ton`, `/check`, `/summary`, кнопками.
- **Сократить объём:** оставить локальный STT выключенным (Groq-only) — экономит 3–4 дня и снимает риск №1.

---

## 12. Финальный чеклист приёмки

- [ ] `cargo fmt --check` и `cargo clippy --all-targets --all-features -- -D warnings` — чисто
- [ ] `cargo test --all-features --locked` — все тесты зелёные, включая 25 портированных
- [ ] `cargo audit` — 0 уязвимостей
- [ ] `cargo sqlx prepare --check` — проходит
- [ ] `docker build` проходит; в образе нет Python: `docker run --rm img sh -c 'command -v python || echo CLEAN'`
- [ ] `docker compose up -d` → контейнер `healthy`; `/health` → `ok`
- [ ] Ручной прогон всех сценариев (§ Этап 16, п.3) — 100% успех
- [ ] Сравнение вывода Python vs Rust на 10 одинаковых аудио — тексты эквивалентны
- [ ] `usage.db` открывается Rust-версией, статистика совпадает, `adm:dl` отдаёт файлы
- [ ] `user_prefs.json` — язык пользователя сохранился после рестарта
- [ ] `/admin` — все 9 кнопок, пагинация, бан/тир, CSV, `adm:dl`
- [ ] `/status` — длина < 4096, показывает CPU/RSS/диск/cgroup/медиа/БД
- [ ] Донат 1⭐ проходит, `pre_checkout` ok, FSM очищается
- [ ] Rate-limit: 11-й запрос за минуту блокируется; `/start` при этом работает
- [ ] Burst pacing: 10 сообщений подряд обрабатываются с интервалом ≥ 0.2 с
- [ ] Утечка секретов: `grep -rE 'gsk_|csk-|sk-proj-|BOT_TOKEN=.{10}' src/ → пусто`
- [ ] Python-файлы удалены из репозитория, ветка `legacy-python` сохранена
- [ ] README обновлён, `.env.example` актуален

---

## 13. Что осознанно НЕ переносится

| Python-артефакт | Решение | Причина |
|---|---|---|
| `prefs._user_tone` (авто-тон toggle) | Убрать | Функция уже удалена из UI (`bot.py:1378` — тон только разово) |
| `stats` как опциональный модуль (`try: import stats`) | Убрать | В Rust stats — обязательный; падение БД = падение бота (в Python `main` уже падает, `bot.py:1608-1612`) |
| `admin_panel` через `from bot import *` | Убрать | Циклический импорт; в Rust — обычные вызовы модулей |
| `bot.py:1700-1705` «регистрация админ-панели» | Убрать | Статическая регистрация в `schema()` |
| `config.py:38-45` обработка Windows-пути `USAGE_DB_PATH` | Упростить | Fly/Docker передают абсолютный путь; оставить только fallback на `./usage.db` |
| `metrics.py` как отдельный скрипт | Сохранить как `--metrics` | Совместимость с текущим ops-процессом |
| `requirements.txt`, `pyproject.toml` | Удалить | Цель — «чистый Rust» |
