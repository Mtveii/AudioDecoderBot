use std::path::{Path, PathBuf};
use std::sync::Arc;

use teloxide::net::Download;
use teloxide::prelude::*;
use teloxide::sugar::request::RequestReplyExt;
use teloxide::types::{Chat, ChatKind, FileId, PublicChatKind};
use tokio::io::AsyncWriteExt;

use crate::bot::keyboards;
use crate::bot::pipeline;
use crate::bot::state::BotState;
use crate::cache::{CacheUpdate, MediaRef, MediaType};
use crate::error::AppError;
use crate::stt;

/// Описание входящего медиа. Порт `process_transcription` (`bot.py:1329`).
#[derive(Debug, Clone)]
pub struct IncomingMedia {
    pub file_id: String,
    pub file_size: Option<i64>,
    pub file_name: String,
    pub media_type: MediaType,
}

/// Извлекает медиа из сообщения. Порт `bot.py:1339-1367`.
pub fn incoming_media(msg: &Message) -> Option<IncomingMedia> {
    if let Some(voice) = msg.voice() {
        return Some(IncomingMedia {
            file_id: voice.file.id.0.clone(),
            file_size: Some(voice.file.size as i64),
            file_name: "voice.ogg".to_string(),
            media_type: MediaType::Voice,
        });
    }
    if let Some(note) = msg.video_note() {
        return Some(IncomingMedia {
            file_id: note.file.id.0.clone(),
            file_size: Some(note.file.size as i64),
            file_name: "video_note.mp4".to_string(),
            media_type: MediaType::VideoNote,
        });
    }
    if let Some(video) = msg.video() {
        return Some(IncomingMedia {
            file_id: video.file.id.0.clone(),
            file_size: Some(video.file.size as i64),
            file_name: "video.mp4".to_string(),
            media_type: MediaType::Video,
        });
    }
    if let Some(audio) = msg.audio() {
        return Some(IncomingMedia {
            file_id: audio.file.id.0.clone(),
            file_size: Some(audio.file.size as i64),
            file_name: audio
                .file_name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "audio.mp3".to_string()),
            media_type: MediaType::Audio,
        });
    }
    if let Some(document) = msg.document() {
        if !crate::bot::media::is_audio_document(
            document.file_name.as_deref(),
            document.mime_type.as_ref().map(|mime| mime.essence_str()),
        ) {
            return None;
        }
        return Some(IncomingMedia {
            file_id: document.file.id.0.clone(),
            file_size: Some(document.file.size as i64),
            file_name: document
                .file_name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "document.mp3".to_string()),
            media_type: MediaType::Document,
        });
    }
    None
}

/// Порт `has_media` (`bot.py:199`).
pub fn has_media(msg: Option<&Message>) -> bool {
    msg.and_then(incoming_media).is_some()
}

/// Порт `_get_target_media` (`bot.py:210`) — приоритет: reply с медиа → последнее в чате.
pub fn target_media(state: &BotState, msg: &Message) -> Option<MediaRef> {
    if let Some(reply) = msg.reply_to_message() {
        if let Some(media) = incoming_media(reply) {
            return Some(MediaRef {
                file_id: media.file_id,
                file_size: media.file_size,
                file_name: media.file_name,
                media_type: media.media_type,
                message_id: reply.id.0 as i64,
                chat_id: reply.chat.id.0,
                user_id: reply
                    .from
                    .as_ref()
                    .map(|user| user.id.0 as i64)
                    .unwrap_or_default(),
            });
        }
    }
    state.cache.last_media(msg.chat.id.0)
}

/// Имя типа чата для БД. Порт `str(status_target.chat.type)` (`bot.py:1538`).
pub fn chat_type_name(chat: &Chat) -> &'static str {
    match &chat.kind {
        ChatKind::Private(_) => "private",
        ChatKind::Public(public) => match public.kind {
            PublicChatKind::Group => "group",
            PublicChatKind::Supergroup(_) => "supergroup",
            PublicChatKind::Channel(_) => "channel",
        },
    }
}

/// Скачивает файл Telegram во временный файл.
pub(crate) async fn download_to(bot: &Bot, file_id: &str, dest: &Path) -> Result<(), AppError> {
    let file = bot.get_file(FileId(file_id.to_string())).await?;
    let mut out = tokio::fs::File::create(dest).await?;
    bot.download_file(&file.path, &mut out)
        .await
        .map_err(|error| AppError::Runtime(error.to_string()))?;
    out.flush().await?;
    Ok(())
}

/// Обрабатывает входящее медиа. Порт `process_transcription` (`bot.py:1329`).
///
/// `media` — источник аудио (новое сообщение или кэшированный `MediaRef`),
/// `media_message_id` — id исходного сообщения с медиа,
/// `status_target` — сообщение, на которое бот отвечает статусом.
#[allow(clippy::too_many_arguments)]
pub async fn process_transcription(
    bot: &Bot,
    state: &Arc<BotState>,
    media: &IncomingMedia,
    media_message_id: i64,
    user_id: i64,
    username: Option<&str>,
    first_name: Option<&str>,
    status_target: &Message,
    lang_override: Option<&str>,
    force_tone: bool,
) -> Result<(), AppError> {
    let description = media.media_type.as_str();

    if let Err(error) =
        pipeline::check_size_before_download(media.file_size, state.config.max_file_size_mb)
    {
        bot.send_message(status_target.chat.id, error.message)
            .reply_to(status_target.id)
            .await?;
        return Ok(());
    }

    // Язык: явный override важнее prefs пользователя. Порт `bot.py:1374-1377`.
    let eff_lang: Option<String> = match lang_override {
        Some(lang) => Some(lang.to_string()),
        None => state.prefs.get_user_lang(user_id),
    };

    let status_msg = bot
        .send_message(
            status_target.chat.id,
            format!("⏳ Распознаю {description}..."),
        )
        .reply_to(status_target.id)
        .await?;

    let tmpdir = tempfile::TempDir::new()?;
    let input_path = tmpdir.path().join(&media.file_name);
    let started = std::time::Instant::now();
    {
        let mut counter = state.active_requests.lock().await;
        *counter += 1;
    }
    *state.last_request_at.lock().await = Some(chrono::Utc::now());

    let result = run_pipeline(
        bot,
        state,
        media_message_id,
        user_id,
        username,
        first_name,
        status_target,
        &status_msg,
        media,
        &input_path,
        eff_lang.as_deref(),
        force_tone,
    )
    .await;

    {
        let mut counter = state.active_requests.lock().await;
        *counter = (*counter - 1).max(0);
    }
    {
        let mut times = state.response_times.lock().await;
        if times.len() == 50 {
            times.pop_front();
        }
        times.push_back(started.elapsed().as_secs_f64());
        if result.is_err() {
            *state.request_errors.lock().await += 1;
        }
    }
    tracing::info!(
        media = description,
        elapsed_ms = started.elapsed().as_millis() as i64,
        "media processing finished"
    );
    result
}

/// Основной конвейер: скачивание → длительность → STT → постобработка → ответ.
#[allow(clippy::too_many_arguments)]
async fn run_pipeline(
    bot: &Bot,
    state: &Arc<BotState>,
    media_message_id: i64,
    user_id: i64,
    username: Option<&str>,
    first_name: Option<&str>,
    status_target: &Message,
    status_msg: &Message,
    media: &IncomingMedia,
    input_path: &Path,
    eff_lang: Option<&str>,
    force_tone: bool,
) -> Result<(), AppError> {
    let description = media.media_type.as_str();

    if let Err(error) = download_to(bot, &media.file_id, input_path).await {
        tracing::error!(error = %error, "download failed");
        let _ = bot
            .edit_message_text(
                status_msg.chat.id,
                status_msg.id,
                format!("❌ Не удалось скачать файл: {error}"),
            )
            .await;
        state.mark_request_failed().await;
        return Ok(());
    }

    let file_size_bytes = std::fs::metadata(input_path)
        .map(|meta| meta.len())
        .unwrap_or(0) as i64;
    if let Err(error) =
        pipeline::check_size_after_download(file_size_bytes, state.config.max_file_size_mb)
    {
        let _ = bot
            .edit_message_text(status_msg.chat.id, status_msg.id, error.message)
            .await;
        state.mark_request_failed().await;
        return Ok(());
    }

    let duration = stt::ffmpeg::get_audio_duration(input_path).await;
    if let Err(error) = pipeline::check_duration(duration, state.config.max_input_duration_sec) {
        let _ = bot
            .edit_message_text(status_msg.chat.id, status_msg.id, error.message)
            .await;
        state.mark_request_failed().await;
        return Ok(());
    }

    // Сохранение копии медиа — блокирующий файловый I/O, выносим в spawn_blocking.
    let media_dir = state.config.media_dir.clone();
    let input_path = input_path.to_path_buf();
    let max_bytes = state.config.max_media_storage_bytes();
    let media_type = media.media_type;
    let input_path_for_copy = input_path.clone();
    let saved_path: Option<PathBuf> = tokio::task::spawn_blocking(move || {
        crate::bot::media::save_media_copy(
            &input_path_for_copy,
            user_id,
            media_message_id,
            media_type,
            &media_dir,
            max_bytes,
        )
        .unwrap_or(None)
    })
    .await
    .unwrap_or(None);

    // Транскрибация: кэш по file_id → verbose для длинных → обычный STT.
    let mut text = match &state.db {
        Some(db) => db.get_cached(&media.file_id, eff_lang).await,
        None => None,
    };

    if text.is_none() {
        let permit = state.transcribe_semaphore.acquire().await;
        match permit {
            Ok(permit) => {
                let result = if pipeline::use_verbose(duration)
                    && state.config.effective_mode() == crate::config::STT_MODE_GROQ
                {
                    match transcribe_verbose(state, &input_path, eff_lang).await {
                        Ok(value) => Ok(value),
                        Err(error) => {
                            tracing::warn!(error = %error, "verbose failed, fallback normal");
                            stt::transcribe_file(&state.config, &state.http, &input_path, eff_lang)
                                .await
                        }
                    }
                } else {
                    stt::transcribe_file(&state.config, &state.http, &input_path, eff_lang).await
                };
                drop(permit);
                match result {
                    Ok(value) => {
                        if !value.is_empty() {
                            if let Some(db) = &state.db {
                                db.put_cached(&media.file_id, eff_lang, &value).await;
                            }
                        }
                        text = Some(value);
                    }
                    Err(error) => {
                        tracing::error!(error = %error, "transcribe failed");
                        let message = stt_error_text(&error);
                        let _ = bot
                            .edit_message_text(status_msg.chat.id, status_msg.id, message)
                            .await;
                        state.mark_request_failed().await;
                        return Ok(());
                    }
                }
            }
            Err(_) => {
                let _ = bot
                    .edit_message_text(
                        status_msg.chat.id,
                        status_msg.id,
                        "❌ Не удалось распознать: семафор отменён",
                    )
                    .await;
                state.mark_request_failed().await;
                return Ok(());
            }
        }
    }

    let Some(mut text) = text else {
        let _ = bot
            .edit_message_text(
                status_msg.chat.id,
                status_msg.id,
                "🤷 Не удалось распознать речь — возможно, тишина или неразборчиво",
            )
            .await;
        state.mark_request_failed().await;
        return Ok(());
    };

    if text.trim().is_empty() {
        let _ = bot
            .edit_message_text(
                status_msg.chat.id,
                status_msg.id,
                "🤷 Не удалось распознать речь — возможно, тишина или неразборчиво",
            )
            .await;
        state.mark_request_failed().await;
        return Ok(());
    }

    // AUTO_PROOF. Порт `bot.py:1467-1475`.
    if state.config.auto_proof && text.trim().chars().count() > 20 {
        let _ = bot
            .edit_message_text(status_msg.chat.id, status_msg.id, "🔍 Автопроверка...")
            .await;
        match crate::ai::checker::proofread(&state.config, &state.http, &text, eff_lang, None).await
        {
            Ok(fixed) if !fixed.trim().is_empty() && fixed.trim() != text.trim() => {
                text = fixed;
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(error = %error, "auto proof failed"),
        }
    }

    // Интонация. Порт `bot.py:1476-1486`.
    if force_tone && !text.trim().is_empty() {
        let _ = bot
            .edit_message_text(
                status_msg.chat.id,
                status_msg.id,
                format!("🎭 Распознаю {description}... (+ интонация)"),
            )
            .await;
        let annotated =
            crate::ai::tone::annotate_tone(&state.config, &state.http, &text, None).await;
        if !annotated.trim().is_empty() && annotated.contains('[') {
            text = annotated;
        } else {
            tracing::warn!("tone annotate returned empty/invalid, using raw");
        }
    }

    let header = pipeline::result_header(force_tone);
    let full = format!("{header}{}", text.trim());
    let kb = keyboards::result_kb(status_msg.id.0 as i64);
    let chunks = pipeline::split_message(&full);

    let mut first = true;
    for chunk in chunks {
        if first {
            let _ = bot
                .edit_message_text(status_msg.chat.id, status_msg.id, chunk)
                .reply_markup(kb.clone())
                .await;
            first = false;
        } else {
            bot.send_message(status_target.chat.id, chunk)
                .reply_to(status_target.id)
                .await?;
            tokio::time::sleep(std::time::Duration::from_secs_f64(
                pipeline::SPLIT_SLEEP_SEC,
            ))
            .await;
        }
    }

    // Суточная поддержка. Порт `_maybe_send_daily_support` (`bot.py:460`).
    if let Some(db) = &state.db {
        if user_id > 0 && !state.config.donate_excluded_users.contains(&user_id) {
            let count = db.get_daily_count(user_id).await;
            if state.config.support_milestones.contains(&count) {
                bot.send_message(status_target.chat.id, crate::bot::texts::DAILY_LIMIT_TEXT)
                    .reply_markup(keyboards::donate_kb(
                        &state.config.donate_url,
                        &state.config.donate_card,
                    ))
                    .await?;
            }
        }
    }

    let mut update = CacheUpdate::new(status_target.chat.id.0, text.trim())
        .media_msg_id(media_message_id)
        .msg_id(status_msg.id.0 as i64)
        .file_id(&media.file_id);
    if let Some(lang) = eff_lang {
        update = update.lang(lang);
    }
    if user_id > 0 {
        update = update.author_id(user_id);
    }
    state.cache.cache_text(update);

    if let Some(db) = &state.db {
        db.log_event(
            user_id,
            username,
            first_name,
            status_target.chat.id.0,
            chat_type_name(&status_target.chat),
            description,
            eff_lang,
            force_tone,
            text.trim(),
            Some(&media.file_id),
            saved_path.as_ref().and_then(|path| path.to_str()),
            Some(file_size_bytes),
            duration,
            Some(media_message_id),
        )
        .await;
    }

    Ok(())
}

/// Текст ошибки распознавания. Порт `bot.py:1487-1503`.
fn stt_error_text(error: &AppError) -> String {
    let raw = error.to_string().to_lowercase();
    if raw.contains("auth") || raw.contains("api_key") || raw.contains("unauthorized") {
        return "❌ Ошибка ключа OpenAI. Проверь OPENAI_API_KEY в .env или переключи на STT_MODE=local".to_string();
    }
    if raw.contains("quota") || raw.contains("insufficient") {
        return "❌ Закончился баланс OpenAI API".to_string();
    }
    format!("❌ Ошибка распознавания: {error}")
}

/// Verbose-транскрибация Groq с таймкодами.
async fn transcribe_verbose(
    state: &Arc<BotState>,
    input_path: &Path,
    eff_lang: Option<&str>,
) -> Result<String, AppError> {
    let base_url = std::env::var("GROQ_BASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| stt::GROQ_BASE_URL.to_string());
    let client = stt::groq::GroqClient::new(
        &state.config.groq_api_key,
        &state.config.groq_model,
        state.config.max_duration_sec,
        state.http.clone(),
    )
    .with_base_url(&base_url);
    client.transcribe_verbose(input_path, eff_lang).await
}
