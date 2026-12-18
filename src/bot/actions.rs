use std::sync::Arc;

use teloxide::dispatching::UpdateHandler;
use teloxide::net::Download;
use teloxide::prelude::*;
use teloxide::types::{FileId, MaybeInaccessibleMessage};
use teloxide::RequestError;
use tokio::io::AsyncWriteExt;

use crate::bot::keyboards;
use crate::bot::pipeline;
use crate::bot::state::BotState;
use crate::cache::CacheUpdate;

pub type BotResult = Result<(), RequestError>;

/// Порт `act_callback` (`bot.py:1113`) — обработчик кнопок под результатом.
pub fn callback_router() -> UpdateHandler<RequestError> {
    Update::filter_callback_query()
        .filter(|cb: CallbackQuery| {
            cb.data
                .as_deref()
                .is_some_and(|data| data.starts_with("act:"))
        })
        .endpoint(handle_act)
}

/// Порт `_check_act_owner` (`bot.py:1094`) — защита от IDOR/накрутки LLM.
///
/// Кликающий должен быть автором сообщения (или админом). Если автора
/// определить нельзя (старый кэш) — разрешено только в личке.
pub fn check_act_owner(state: &BotState, clicker: i64, msg_id: i64, is_private: bool) -> bool {
    match state.cache.author_by_msg_id(msg_id) {
        Some(author) => clicker == author || state.config.is_admin(clicker),
        None => is_private,
    }
}

/// Разбирает `act:<action>:<msg_id>[:<arg>]`.
fn parse_act_data(data: &str) -> Option<(String, i64, Option<String>)> {
    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() < 3 {
        return None;
    }
    let action = parts[1].to_string();
    let msg_id = parts[2].parse::<i64>().ok()?;
    let arg = parts.get(3).map(|value| value.to_string());
    Some((action, msg_id, arg))
}

/// Ответ на callback без всплывающего окна.
async fn answer(bot: &Bot, cb: &CallbackQuery) -> Result<(), RequestError> {
    bot.answer_callback_query(cb.id.clone()).await?;
    Ok(())
}

/// Ответ на callback с всплывающим окном.
async fn answer_alert(bot: &Bot, cb: &CallbackQuery, text: &str) -> Result<(), RequestError> {
    bot.answer_callback_query(cb.id.clone())
        .text(text.to_string())
        .show_alert(true)
        .await?;
    Ok(())
}

/// Основной обработчик `act:*`. Порт `bot.py:1113-1265`.
async fn handle_act(bot: Bot, state: Arc<BotState>, cb: CallbackQuery) -> BotResult {
    let clicker = cb.from.id.0 as i64;
    match crate::bot::commands::check_access(&state, clicker).await {
        crate::bot::commands::AccessDecision::Blocked => {
            answer_alert(&bot, &cb, crate::bot::texts::BLOCKED_TEXT).await?;
            return Ok(());
        }
        crate::bot::commands::AccessDecision::RateLimited(_) => {
            answer_alert(&bot, &cb, crate::bot::texts::RATE_LIMIT_CALLBACK_TEXT).await?;
            return Ok(());
        }
        crate::bot::commands::AccessDecision::Allowed => {}
    }

    let data = cb.data.clone().unwrap_or_default();
    let Some((action, msg_id, arg)) = parse_act_data(&data) else {
        answer(&bot, &cb).await?;
        answer_alert(&bot, &cb, "Неверный ID").await?;
        return Ok(());
    };

    let Some(message) = callback_message(&cb) else {
        answer(&bot, &cb).await?;
        return Ok(());
    };

    let is_private = crate::bot::commands::is_private_chat(&message.chat);
    if !check_act_owner(&state, clicker, msg_id, is_private) {
        answer(&bot, &cb).await?;
        answer_alert(&bot, &cb, "Это не твоё сообщение").await?;
        return Ok(());
    }

    let Some(orig_text) = state.cache.text_by_msg_id(msg_id) else {
        answer(&bot, &cb).await?;
        answer_alert(&bot, &cb, "Текст уже устарел, пришли ГС заново").await?;
        return Ok(());
    };

    // Убираем заголовки для обработки. Порт `bot.py:1140`.
    let clean = crate::ai::strip_header(&orig_text);

    answer(&bot, &cb).await?;

    match action.as_str() {
        "ton" => {
            bot.edit_message_text(message.chat.id, message.id, "🎭 Обрабатываю...")
                .await?;
            let annotated =
                crate::ai::tone::annotate_tone(&state.config, &state.http, &clean, None).await;
            if annotated.trim().is_empty() || !annotated.contains('[') {
                answer_alert(&bot, &cb, "Не удалось").await?;
                bot.edit_message_text(message.chat.id, message.id, format!("📝 Текст:\n{clean}"))
                    .reply_markup(keyboards::result_kb(msg_id))
                    .await?;
                return Ok(());
            }
            bot.edit_message_text(
                message.chat.id,
                message.id,
                format!("🎭 Текст с интонацией:\n{annotated}"),
            )
            .reply_markup(keyboards::result_kb(msg_id))
            .await?;
            state.cache.cache_text(
                CacheUpdate::new(message.chat.id.0, &annotated)
                    .msg_id(message.id.0 as i64)
                    .author_id(clicker),
            );
        }
        "check" => {
            bot.edit_message_text(message.chat.id, message.id, "🔍 Проверяю...")
                .await?;
            let lang = state.cache.lang_by_msg_id(msg_id);
            let fixed = crate::ai::checker::proofread(
                &state.config,
                &state.http,
                &clean,
                lang.as_deref(),
                None,
            )
            .await
            .map_err(|error| crate::error::AppError::Runtime(error.to_string()))?;
            if fixed.trim().is_empty() || fixed.trim() == clean.trim() {
                bot.edit_message_text(
                    message.chat.id,
                    message.id,
                    format!("✅ Уже логично:\n{clean}"),
                )
                .reply_markup(keyboards::result_kb(msg_id))
                .await?;
                return Ok(());
            }
            bot.edit_message_text(
                message.chat.id,
                message.id,
                format!("✅ Проверено:\n{fixed}"),
            )
            .reply_markup(keyboards::result_kb(msg_id))
            .await?;
            state.cache.cache_text(
                CacheUpdate::new(message.chat.id.0, &fixed)
                    .msg_id(message.id.0 as i64)
                    .author_id(clicker),
            );
        }
        "sum" => {
            if clean.chars().count() < 300 {
                answer_alert(&bot, &cb, "Слишком коротко (нужно от 1 мин)").await?;
                return Ok(());
            }
            bot.edit_message_text(message.chat.id, message.id, "📌 Сжимаю...")
                .await?;
            let out = crate::ai::summary::summarize(&state.config, &state.http, &clean, None, None)
                .await
                .map_err(|error| crate::error::AppError::Runtime(error.to_string()))?;
            if out.trim().is_empty() {
                bot.edit_message_text(message.chat.id, message.id, "❌ Не удалось сжать")
                    .reply_markup(keyboards::result_kb(msg_id))
                    .await?;
                return Ok(());
            }
            bot.edit_message_text(message.chat.id, message.id, format!("📌 Кратко:\n{out}"))
                .reply_markup(keyboards::result_kb(msg_id))
                .await?;
        }
        "reply" => {
            let status = bot
                .send_message(message.chat.id, "💬 Готовлю черновик ответа...")
                .await?;
            match crate::ai::reply_draft::draft_reply(&state.config, &state.http, &clean, None)
                .await
            {
                Ok(draft) => {
                    bot.edit_message_text(
                        status.chat.id,
                        status.id,
                        format!("💬 Вариант ответа:\n{draft}"),
                    )
                    .reply_markup(keyboards::reply_tone_kb(msg_id, None))
                    .await?;
                }
                Err(error) => {
                    tracing::error!(error = %error, "reply draft generation failed");
                    bot.edit_message_text(
                        status.chat.id,
                        status.id,
                        "❌ Не удалось подготовить ответ. Попробуй позже.",
                    )
                    .reply_markup(keyboards::result_kb(msg_id))
                    .await?;
                }
            }
        }
        "rtone" => {
            let Some(slug) = arg else {
                answer_alert(&bot, &cb, "Нет стиля").await?;
                return Ok(());
            };
            let Some((_, label)) = crate::ai::prompts::REPLY_TONE_LABELS
                .iter()
                .find(|(key, _)| *key == slug)
            else {
                answer_alert(&bot, &cb, "Неизвестный стиль").await?;
                return Ok(());
            };
            bot.edit_message_text(
                message.chat.id,
                message.id,
                format!("💬 Переписываю в стиле «{label}»..."),
            )
            .await?;
            match crate::ai::reply_draft::draft_reply(
                &state.config,
                &state.http,
                &clean,
                Some(label),
            )
            .await
            {
                Ok(draft) => {
                    bot.edit_message_text(
                        message.chat.id,
                        message.id,
                        format!("💬 Вариант ответа:\n{draft}"),
                    )
                    .reply_markup(keyboards::reply_tone_kb(msg_id, Some(&slug)))
                    .await?;
                }
                Err(error) => {
                    tracing::error!(error = %error, "reply tone draft generation failed");
                    bot.edit_message_text(
                        message.chat.id,
                        message.id,
                        format!(
                            "❌ Не удалось подготовить ответ в стиле «{label}». Попробуй позже."
                        ),
                    )
                    .reply_markup(keyboards::reply_tone_kb(msg_id, None))
                    .await?;
                }
            }
        }
        "lang" => {
            let Some(lang_code) = arg else {
                answer_alert(&bot, &cb, "Нет языка").await?;
                return Ok(());
            };
            let Some(file_id) = state.cache.file_by_msg_id(msg_id) else {
                answer_alert(&bot, &cb, "Файл уже устарел, нужен повторный ГС").await?;
                return Ok(());
            };
            bot.edit_message_text(
                message.chat.id,
                message.id,
                format!("🌍 Перерасшифровываю как {lang_code}..."),
            )
            .await?;
            match retranscribe_with_lang(&bot, &state, message, &file_id, &lang_code).await {
                Ok(text) => {
                    bot.edit_message_text(
                        message.chat.id,
                        message.id,
                        format!("📝 Текст ({lang_code}):\n{text}"),
                    )
                    .reply_markup(keyboards::result_kb(message.id.0 as i64))
                    .await?;
                    state.cache.cache_text(
                        CacheUpdate::new(message.chat.id.0, &text)
                            .msg_id(message.id.0 as i64)
                            .file_id(&file_id)
                            .lang(&lang_code)
                            .author_id(clicker),
                    );
                }
                Err(error) => {
                    tracing::error!(error = %error, "act lang failed");
                    let text = if error.to_string().starts_with('❌') {
                        error.to_string()
                    } else {
                        format!("❌ Ошибка {lang_code}: {error}")
                    };
                    bot.edit_message_text(message.chat.id, message.id, text)
                        .reply_markup(keyboards::result_kb(msg_id))
                        .await?;
                }
            }
        }
        _ => {
            answer_alert(&bot, &cb, "Неизвестно").await?;
        }
    }

    Ok(())
}

/// Сообщение, к которому привязан callback.
fn callback_message(cb: &CallbackQuery) -> Option<&Message> {
    match cb.message.as_ref()? {
        MaybeInaccessibleMessage::Regular(message) => Some(message),
        MaybeInaccessibleMessage::Inaccessible(_) => None,
    }
}

/// Перерасшифровка по сохранённому file_id. Порт `bot.py:1213-1257`.
async fn retranscribe_with_lang(
    bot: &Bot,
    state: &Arc<BotState>,
    _message: &Message,
    file_id: &str,
    lang_code: &str,
) -> Result<String, crate::error::AppError> {
    let tmpdir = tempfile::TempDir::new()?;
    let tmp_path = tmpdir.path().join("audio.ogg");

    let file = bot
        .get_file(FileId(file_id.to_string()))
        .await
        .map_err(|error| crate::error::AppError::Runtime(error.to_string()))?;
    let mut out = tokio::fs::File::create(&tmp_path)
        .await
        .map_err(crate::error::AppError::Io)?;
    bot.download_file(&file.path, &mut out)
        .await
        .map_err(|error| crate::error::AppError::Runtime(error.to_string()))?;
    out.flush().await.map_err(crate::error::AppError::Io)?;

    let size_mb = std::fs::metadata(&tmp_path)
        .map(|meta| meta.len())
        .unwrap_or(0) as f64
        / 1024.0
        / 1024.0;
    if size_mb > state.config.max_file_size_mb as f64 {
        return Err(crate::error::AppError::Runtime(format!(
            "❌ Файл слишком большой ({size_mb:.1}MB). Лимит {}MB",
            state.config.max_file_size_mb
        )));
    }

    let duration = crate::stt::ffmpeg::get_audio_duration(&tmp_path).await;
    if let Err(error) = pipeline::check_duration(duration, state.config.max_input_duration_sec) {
        return Err(crate::error::AppError::Runtime(error.message));
    }

    let permit = state.transcribe_semaphore.acquire().await;
    let result = match permit {
        Ok(permit) => {
            let result =
                crate::stt::transcribe_file(&state.config, &state.http, &tmp_path, Some(lang_code))
                    .await;
            drop(permit);
            result
        }
        Err(_) => Err(crate::error::AppError::Runtime(
            "семафор отменён".to_string(),
        )),
    };

    let text = result?;
    if text.trim().is_empty() {
        return Err(crate::error::AppError::Runtime(format!(
            "❌ Пусто после {lang_code}"
        )));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::CacheStore;

    #[test]
    fn parse_act_data_splits_action_and_id() {
        let (action, msg_id, arg) = parse_act_data("act:ton:789").unwrap();
        assert_eq!(action, "ton");
        assert_eq!(msg_id, 789);
        assert!(arg.is_none());

        let (action, msg_id, arg) = parse_act_data("act:rtone:12:friendly").unwrap();
        assert_eq!(action, "rtone");
        assert_eq!(msg_id, 12);
        assert_eq!(arg.as_deref(), Some("friendly"));
    }

    #[test]
    fn parse_act_data_rejects_broken_payload() {
        assert!(parse_act_data("act:ton").is_none());
        assert!(parse_act_data("act:ton:abc").is_none());
    }

    #[test]
    fn act_owner_requires_author_or_admin() {
        let mut config = crate::config::Config::from_env();
        config.admin_ids.insert("999".to_string());
        let prefs = crate::prefs::Prefs::new(config.user_prefs_path.clone());
        let state = BotState::new(
            std::sync::Arc::new(config),
            std::sync::Arc::new(prefs),
            None,
        )
        .unwrap();

        let cache = CacheStore::new();
        cache.cache_text(CacheUpdate::new(1, "text").msg_id(42).author_id(7));

        let state = BotState {
            cache: std::sync::Arc::new(cache),
            ..state
        };

        assert!(check_act_owner(&state, 7, 42, false));
        assert!(!check_act_owner(&state, 8, 42, false));
        assert!(check_act_owner(&state, 999, 42, false));
        // Автора нет — разрешено только в личке.
        assert!(check_act_owner(&state, 8, 43, true));
        assert!(!check_act_owner(&state, 8, 43, false));
    }
}
