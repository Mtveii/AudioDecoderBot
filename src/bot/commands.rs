use std::sync::Arc;

use teloxide::dispatching::UpdateHandler;
use teloxide::prelude::*;
use teloxide::sugar::request::RequestReplyExt;
use teloxide::types::ParseMode;
use teloxide::RequestError;

use crate::bot::keyboards;
use crate::bot::state::BotState;
use crate::bot::texts;
use crate::bot::transcribe;
use crate::prefs;

/// Результат хендлера. Порт исключений aiogram → `RequestError` teloxide.
pub type BotResult = Result<(), RequestError>;

/// Порт `LANG_RE` (`bot.py:132`) — `^/([a-z]{2,3})(?:@\w+)?\s*$`.
pub fn extract_lang_code(text: &str) -> Option<String> {
    let trimmed = text.trim().to_lowercase();
    let body = trimmed.strip_prefix('/')?;
    let mut code = String::new();
    for character in body.chars() {
        if character.is_ascii_lowercase() && code.len() < 3 {
            code.push(character);
        } else {
            break;
        }
    }
    if code.len() < 2 {
        return None;
    }
    let rest = body[code.len()..].trim();
    if rest.is_empty() {
        return Some(code);
    }
    if let Some(nickname) = rest.strip_prefix('@') {
        if !nickname.is_empty()
            && nickname
                .chars()
                .all(|character| character.is_alphanumeric() || character == '_')
        {
            return Some(code);
        }
    }
    None
}

/// Имя команды из текста сообщения: `/help`, `/help@bot`.
fn command_name(text: &str) -> Option<String> {
    let token = text.split_whitespace().next()?;
    let token = token.strip_prefix('/')?;
    let name = token.split('@').next().unwrap_or(token).to_lowercase();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// Текст сообщения (или подписи к медиа).
fn message_text(msg: &Message) -> Option<&str> {
    msg.text().or_else(|| msg.caption())
}

/// Команды, не проверяющие rate limit. Порт `cmd_start`/`cmd_help`/`cmd_about`
/// (`bot.py:696,704,769`) — у них нет вызова `_check_rate_limit`.
pub fn command_needs_rate_limit(name: &str) -> bool {
    matches!(name, "auto" | "ton" | "check" | "summary" | "sum")
}

/// Решение проверки доступа. Порт `_check_rate_limit` (`bot.py:419`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessDecision {
    Allowed,
    Blocked,
    RateLimited(i64),
}

/// Проверка доступа с сохранением причины отказа. Порт `bot.py:419-458`.
pub async fn check_access(state: &Arc<BotState>, user_id: i64) -> AccessDecision {
    if state.is_blocked(user_id).await {
        return AccessDecision::Blocked;
    }
    if state.config.donate_excluded_users.contains(&user_id) {
        return AccessDecision::Allowed;
    }
    match state.user_rate_limit(user_id).await {
        Some(limit) if state.rate_limiter.is_rate_limited(user_id, Some(limit)) => {
            AccessDecision::RateLimited(limit)
        }
        _ => AccessDecision::Allowed,
    }
}

/// Обратная совместимость: true, если доступ запрещён.
pub async fn rate_limit_exceeded(state: &Arc<BotState>, user_id: i64) -> bool {
    check_access(state, user_id).await != AccessDecision::Allowed
}

/// Роутер команд. Порт порядка регистрации хендлеров в `bot.py`.
///
/// `fallback_text` **обязан** быть последней веткой — иначе он съест `/admin`.
pub fn message_router() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .branch(command_basic())
        .branch(command_start())
        .branch(command_help())
        .branch(command_about())
        .branch(command_status())
        .branch(command_auto())
        .branch(command_ton())
        .branch(command_dynamic_lang())
        .branch(command_check())
        .branch(command_summary())
}

/// Прямой обработчик базовых команд. Не полагается на вложенное ветвление
/// teloxide-хендлеров, которое в polling-режиме оставляло команды без ответа.
fn command_basic() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            matches!(
                command_name(message_text(&msg).unwrap_or_default()).as_deref(),
                Some("start") | Some("help") | Some("about")
            )
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            match command_name(message_text(&msg).unwrap_or_default()).as_deref() {
                Some("start") => {
                    let kb = keyboards::sibling_kb(
                        &state.config.sibling_bot_username,
                        &state.config.sibling_bot_label,
                    );
                    if let Some(kb) = kb {
                        bot.send_message(msg.chat.id, texts::START_TEXT)
                            .reply_markup(kb)
                            .reply_to(msg.id)
                            .await?;
                    } else {
                        bot.send_message(msg.chat.id, texts::START_TEXT)
                            .reply_to(msg.id)
                            .await?;
                    }
                }
                Some("help") => {
                    let user_id = msg.from.as_ref().map(|user| user.id.0 as i64);
                    bot.send_message(
                        msg.chat.id,
                        texts::help_text(&state.config, &state.prefs, user_id),
                    )
                    .parse_mode(ParseMode::MarkdownV2)
                    .await?;
                }
                Some("about") => {
                    let sibling = keyboards::sibling_kb(
                        &state.config.sibling_bot_username,
                        &state.config.sibling_bot_label,
                    );
                    let kb = keyboards::about_kb(&state.config.donate_url, sibling);
                    bot.send_message(msg.chat.id, texts::about_text(&state.config))
                        .parse_mode(ParseMode::Html)
                        .reply_markup(kb)
                        .link_preview_options(teloxide::types::LinkPreviewOptions {
                            is_disabled: true,
                            url: None,
                            prefer_small_media: false,
                            prefer_large_media: false,
                            show_above_text: false,
                        })
                        .reply_to(msg.id)
                        .await?;
                }
                _ => return Ok(()),
            }
            Ok(())
        })
}

/// `/start`. Порт `cmd_start` (`bot.py:696`).
fn command_start() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            command_name(message_text(&msg).unwrap_or_default()).as_deref() == Some("start")
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let kb = keyboards::sibling_kb(
                &state.config.sibling_bot_username,
                &state.config.sibling_bot_label,
            );
            match kb {
                Some(kb) => {
                    bot.send_message(msg.chat.id, texts::START_TEXT)
                        .reply_markup(kb)
                        .reply_to(msg.id)
                        .await?;
                }
                None => {
                    bot.send_message(msg.chat.id, texts::START_TEXT)
                        .reply_to(msg.id)
                        .await?;
                }
            }
            Ok(())
        })
}

/// `/help`. Порт `cmd_help` (`bot.py:704`).
#[allow(deprecated)]
fn command_help() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            command_name(message_text(&msg).unwrap_or_default()).as_deref() == Some("help")
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let user_id = msg.from.as_ref().map(|user| user.id.0 as i64);
            bot.send_message(
                msg.chat.id,
                texts::help_text(&state.config, &state.prefs, user_id),
            )
            .parse_mode(ParseMode::Markdown)
            .await?;
            Ok(())
        })
}

/// `/about`. Порт `cmd_about` (`bot.py:769`).
fn command_about() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            command_name(message_text(&msg).unwrap_or_default()).as_deref() == Some("about")
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let sibling = keyboards::sibling_kb(
                &state.config.sibling_bot_username,
                &state.config.sibling_bot_label,
            );
            let kb = keyboards::about_kb(&state.config.donate_url, sibling);
            bot.send_message(msg.chat.id, texts::about_text(&state.config))
                .parse_mode(ParseMode::Html)
                .reply_markup(kb)
                .link_preview_options(teloxide::types::LinkPreviewOptions {
                    is_disabled: true,
                    url: None,
                    prefer_small_media: false,
                    prefer_large_media: false,
                    show_above_text: false,
                })
                .reply_to(msg.id)
                .await?;
            Ok(())
        })
}

/// `/status`. Порт `cmd_status` (`bot.py` — админ мониторинг).
fn command_status() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            command_name(message_text(&msg).unwrap_or_default()).as_deref() == Some("status")
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let user_id = msg
                .from
                .as_ref()
                .map(|user| user.id.0 as i64)
                .unwrap_or_default();
            if !state.config.is_admin(user_id) {
                bot.send_message(
                    msg.chat.id,
                    "⛔ Нет доступа. Проверьте ADMIN_IDS в настройках хостинга.",
                )
                .reply_to(msg.id)
                .await?;
                return Ok(());
            }
            match crate::bot::status::get_bot_status(&state, state.db.as_deref()).await {
                Ok(text) => {
                    bot.send_message(msg.chat.id, text)
                        .parse_mode(ParseMode::Html)
                        .reply_to(msg.id)
                        .await?;
                }
                Err(_) => {
                    bot.send_message(
                        msg.chat.id,
                        "❌ Не удалось собрать статус. Ошибка записана в лог.",
                    )
                    .await?;
                }
            }
            Ok(())
        })
}

/// `/auto`. Порт `cmd_auto` (`bot.py:802`).
fn command_auto() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            command_name(message_text(&msg).unwrap_or_default()).as_deref() == Some("auto")
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let user_id = msg
                .from
                .as_ref()
                .map(|user| user.id.0 as i64)
                .unwrap_or_default();
            if rate_limit_exceeded(&state, user_id).await {
                send_rate_limit(&bot, &state, &msg).await?;
                return Ok(());
            }
            state
                .prefs
                .set_user_lang(user_id, None)
                .map_err(prefs_error)?;
            bot.send_message(msg.chat.id, "✅ Язык сброшен в автоопределение (auto).")
                .reply_to(msg.id)
                .await?;

            let target = transcribe::target_media(&state, &msg);
            if let Some(media) = target {
                let is_reply = msg
                    .reply_to_message()
                    .is_some_and(|reply| reply.id.0 as i64 == media.message_id);
                let hint = if is_reply {
                    "то аудио, на которое ты ответил, "
                } else {
                    "последнее аудио "
                };
                bot.send_message(
                    msg.chat.id,
                    format!("🔄 Перерасшифровываю {hint}с автоопределением..."),
                )
                .await?;
                retranscribe(&bot, &state, &msg, &media, None, false).await?;
            }
            Ok(())
        })
}

/// `/ton`. Порт `cmd_ton` (`bot.py:816`).
fn command_ton() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            command_name(message_text(&msg).unwrap_or_default()).as_deref() == Some("ton")
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let user_id = msg.from.as_ref().map(|user| user.id.0 as i64).unwrap_or_default();
            if rate_limit_exceeded(&state, user_id).await {
                send_rate_limit(&bot, &state, &msg).await?;
                return Ok(());
            }
            let target = transcribe::target_media(&state, &msg);
            if let Some(media) = target {
                retranscribe(&bot, &state, &msg, &media, None, true).await?;
                return Ok(());
            }
            bot.send_message(
                msg.chat.id,
                "❌ Нет аудио для тон. Пришли ГС/ВС или ответь на ГС командой /ton — покажу с метками [спокойный тон] на 1 сообщение.",
            )
            .await?;
            Ok(())
        })
}

/// Динамический хендлер языка. Порт `cmd_dynamic_lang` (`bot.py:827`).
fn command_dynamic_lang() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            message_text(&msg)
                .and_then(extract_lang_code)
                .is_some_and(|code| {
                    !prefs::RESERVED_CODES.contains(&code.as_str()) && prefs::is_valid_lang(&code)
                })
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let user_id = msg
                .from
                .as_ref()
                .map(|user| user.id.0 as i64)
                .unwrap_or_default();
            if rate_limit_exceeded(&state, user_id).await {
                send_rate_limit(&bot, &state, &msg).await?;
                return Ok(());
            }
            let Some(code) = message_text(&msg).and_then(extract_lang_code) else {
                return Ok(());
            };
            if prefs::RESERVED_CODES.contains(&code.as_str()) || !prefs::is_valid_lang(&code) {
                return Ok(());
            }
            state
                .prefs
                .set_user_lang(user_id, Some(&code))
                .map_err(prefs_error)?;
            bot.send_message(
                msg.chat.id,
                format!(
                    "✅ Язык установлен: {}\nСбросить: /auto",
                    prefs::lang_display(Some(&code))
                ),
            )
            .await?;

            let target = transcribe::target_media(&state, &msg);
            if let Some(media) = target {
                let is_reply = msg
                    .reply_to_message()
                    .is_some_and(|reply| reply.id.0 as i64 == media.message_id);
                let hint = if is_reply {
                    "то аудио, на которое ты ответил, "
                } else {
                    "последнее аудио "
                };
                bot.send_message(
                    msg.chat.id,
                    format!("🔄 Перерасшифровываю {hint}с языком {code}..."),
                )
                .await?;
                retranscribe(&bot, &state, &msg, &media, Some(&code), false).await?;
            }
            Ok(())
        })
}

/// `/check`. Порт `cmd_check` (`bot.py:852`).
fn command_check() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            command_name(message_text(&msg).unwrap_or_default()).as_deref() == Some("check")
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let user_id = msg.from.as_ref().map(|user| user.id.0 as i64).unwrap_or_default();
            if rate_limit_exceeded(&state, user_id).await {
                send_rate_limit(&bot, &state, &msg).await?;
                return Ok(());
            }

            let mut target_text: Option<String> = None;
            let mut lang_hint: Option<String> = None;

            if let Some(reply) = msg.reply_to_message() {
                if let Some(text) = reply.text() {
                    if is_bot_result_text(text) {
                        target_text = Some(crate::ai::strip_header(text).to_string());
                        lang_hint = state.prefs.get_user_lang(user_id);
                    }
                }
                if target_text.is_none() && transcribe::has_media(Some(reply)) {
                    target_text = state.cache.text_by_media_id(reply.id.0 as i64);
                    if target_text.is_none() {
                        target_text = state.cache.text_by_chat(msg.chat.id.0);
                    }
                    if target_text.is_some() {
                        lang_hint = state.prefs.get_user_lang(user_id);
                    }
                }
            }

            if target_text.is_none() {
                target_text = state.cache.text_by_chat(msg.chat.id.0);
            }

            let Some(target_text) = target_text else {
                bot.send_message(
                    msg.chat.id,
                    "❌ Нет текста для проверки. Сначала пришли ГС/ВС, я его расшифрую, потом напиши /check или ответь на моё сообщение с текстом командой /check.",
                )
                .await?;
                return Ok(());
            };

            if target_text.trim().chars().count() < 5 {
                bot.send_message(msg.chat.id, "❌ Текст слишком короткий для проверки.")
                    .reply_to(msg.id)
                    .await?;
                return Ok(());
            }

            let status_target = msg.reply_to_message().unwrap_or(&msg);
            let status = bot
                .send_message(status_target.chat.id, "🔍 Проверяю логичность...")
                .reply_to(status_target.id)
                .await?;

            let lang = lang_hint.or_else(|| state.prefs.get_user_lang(user_id));
            let fixed = crate::ai::checker::proofread(
                &state.config,
                &state.http,
                &target_text,
                lang.as_deref(),
                None,
            )
            .await;

            let fixed = match fixed {
                Ok(fixed) => fixed,
                Err(error) => {
                    bot.edit_message_text(
                        status.chat.id,
                        status.id,
                        format!("❌ Ошибка проверки: {error}"),
                    )
                    .await?;
                    return Ok(());
                }
            };

            if fixed.trim() == target_text.trim() {
                bot.edit_message_text(
                    status.chat.id,
                    status.id,
                    "✅ Текст уже логичен, исправлений не нужно.",
                )
                .await?;
                return Ok(());
            }

            let full = format!("✅ Проверено:\n{}", fixed.trim());
            let chunks = crate::bot::pipeline::split_message(&full);
            let send_result: Result<(), teloxide::RequestError> = async {
                let mut first = true;
                for chunk in chunks {
                    if first {
                        bot.edit_message_text(status.chat.id, status.id, chunk).await?;
                        first = false;
                    } else {
                        bot.send_message(status_target.chat.id, chunk)
                            .reply_to(status_target.id)
                            .await?;
                        tokio::time::sleep(std::time::Duration::from_secs_f64(0.2)).await;
                    }
                }
                Ok(())
            }
            .await;
            if let Err(error) = send_result {
                let _ = bot
                    .edit_message_text(
                        status.chat.id,
                        status.id,
                        format!("❌ Не удалось отправить: {error}"),
                    )
                    .await;
                return Ok(());
            }

            if user_id > 0 {
                state.cache.cache_text(
                    crate::cache::CacheUpdate::new(msg.chat.id.0, fixed.trim())
                        .author_id(user_id),
                );
            } else {
                state.cache.cache_text(crate::cache::CacheUpdate::new(
                    msg.chat.id.0,
                    fixed.trim(),
                ));
            }
            Ok(())
        })
}

/// `/summary` и `/sum`. Порт `cmd_summary` (`bot.py:1267`).
fn command_summary() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            matches!(
                command_name(message_text(&msg).unwrap_or_default()).as_deref(),
                Some("summary") | Some("sum")
            )
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let user_id = msg
                .from
                .as_ref()
                .map(|user| user.id.0 as i64)
                .unwrap_or_default();
            if rate_limit_exceeded(&state, user_id).await {
                send_rate_limit(&bot, &state, &msg).await?;
                return Ok(());
            }

            let mut target_text: Option<String> = None;
            let mut lang_hint: Option<String> = None;

            if let Some(reply) = msg.reply_to_message() {
                if let Some(text) = reply.text() {
                    if is_summary_result_text(text) {
                        target_text = Some(crate::ai::strip_header(text).to_string());
                        lang_hint = state.prefs.get_user_lang(user_id);
                    }
                }
                if target_text.is_none() && transcribe::has_media(Some(reply)) {
                    target_text = state.cache.text_by_media_id(reply.id.0 as i64);
                    if target_text.is_none() {
                        target_text = state.cache.text_by_chat(msg.chat.id.0);
                    }
                }
            }

            if target_text.is_none() {
                target_text = state.cache.text_by_chat(msg.chat.id.0);
            }

            let Some(target_text) = target_text else {
                bot.send_message(
                    msg.chat.id,
                    "❌ Слишком коротко (нужно от 1 мин). Пришли ГС/ВС от 1 мин.",
                )
                .await?;
                return Ok(());
            };
            if target_text.trim().chars().count() < 300 {
                bot.send_message(
                    msg.chat.id,
                    "❌ Слишком коротко (нужно от 1 мин). Пришли ГС/ВС от 1 мин.",
                )
                .await?;
                return Ok(());
            }

            let status_target = msg.reply_to_message().unwrap_or(&msg);
            let status = bot
                .send_message(status_target.chat.id, "📌 Сжимаю...")
                .reply_to(status_target.id)
                .await?;

            let lang = lang_hint.or_else(|| state.prefs.get_user_lang(user_id));
            let out = crate::ai::summary::summarize(
                &state.config,
                &state.http,
                &target_text,
                lang.as_deref(),
                None,
            )
            .await;

            let out = match out {
                Ok(out) => out,
                Err(error) => {
                    bot.edit_message_text(status.chat.id, status.id, format!("❌ Ошибка: {error}"))
                        .await?;
                    return Ok(());
                }
            };

            if out.trim().is_empty() {
                bot.edit_message_text(status.chat.id, status.id, "❌ Не удалось сжать")
                    .await?;
                return Ok(());
            }

            let full = format!("📌 Кратко:\n{}", out.trim());
            let chunks = crate::bot::pipeline::split_message(&full);
            let send_result: Result<(), teloxide::RequestError> = async {
                let mut first = true;
                for chunk in chunks {
                    if first {
                        bot.edit_message_text(status.chat.id, status.id, chunk)
                            .await?;
                        first = false;
                    } else {
                        bot.send_message(status_target.chat.id, chunk)
                            .reply_to(status_target.id)
                            .await?;
                    }
                }
                Ok(())
            }
            .await;
            if let Err(error) = send_result {
                let _ = bot
                    .edit_message_text(
                        status.chat.id,
                        status.id,
                        format!("❌ Не удалось отправить: {error}"),
                    )
                    .await;
                return Ok(());
            }
            Ok(())
        })
}

/// Catch-all для текста. Порт `fallback_text` (`bot.py:1708`).
///
/// **Должен оставаться последней веткой** в роутере сообщений.
pub fn fallback_text() -> UpdateHandler<RequestError> {
    Update::filter_message()
        .filter(|msg: Message| {
            msg.text().is_some()
                && msg.via_bot.is_none()
                && !matches!(msg.chat.kind, teloxide::types::ChatKind::Public(_))
        })
        .endpoint(|bot: Bot, msg: Message| async move {
            if let Some(text) = msg.text() {
                if text.starts_with('/') {
                    if extract_lang_code(text).is_some() {
                        return Ok(());
                    }
                    bot.send_message(msg.chat.id, texts::UNKNOWN_COMMAND_TEXT)
                        .reply_to(msg.id)
                        .await?;
                    return Ok(());
                }
            }
            bot.send_message(msg.chat.id, texts::SEND_MEDIA_HINT_TEXT)
                .reply_to(msg.id)
                .await?;
            Ok(())
        })
}

/// Текст бота, пригодный для проверки/пересказа. Порт `bot.py:864`.
fn is_bot_result_text(text: &str) -> bool {
    text.contains("📝 Текст:") || text.contains("🎭 Текст") || text.contains("✅ Проверено:")
}

fn is_summary_result_text(text: &str) -> bool {
    is_bot_result_text(text) || text.contains("📌 Кратко:")
}

/// Перерасшифровка медиа по file_id. Порт `process_transcription` с override.
async fn retranscribe(
    bot: &Bot,
    state: &Arc<BotState>,
    msg: &Message,
    media: &crate::cache::MediaRef,
    lang_override: Option<&str>,
    force_tone: bool,
) -> Result<(), RequestError> {
    let incoming = transcribe::IncomingMedia {
        file_id: media.file_id.clone(),
        file_size: media.file_size,
        file_name: media.file_name.clone(),
        media_type: media.media_type,
    };
    // Автор расшифровки — пользователь, отправивший команду. Порт `bot.py:1375`.
    let user_id = msg
        .from
        .as_ref()
        .map(|user| user.id.0 as i64)
        .unwrap_or_default();
    let username = msg.from.as_ref().and_then(|user| user.username.clone());
    let first_name = msg.from.as_ref().map(|user| user.first_name.clone());
    transcribe::process_transcription(
        bot,
        state,
        &incoming,
        media.message_id,
        user_id,
        username.as_deref(),
        first_name.as_deref(),
        msg,
        lang_override,
        force_tone,
    )
    .await?;
    Ok(())
}

/// Отправка сообщения о превышении rate limit. Порт `bot.py:452-456`.
async fn send_rate_limit(
    bot: &Bot,
    state: &Arc<BotState>,
    msg: &Message,
) -> Result<(), RequestError> {
    let user_id = msg
        .from
        .as_ref()
        .map(|user| user.id.0 as i64)
        .unwrap_or_default();
    match check_access(state, user_id).await {
        AccessDecision::Blocked => {
            bot.send_message(msg.chat.id, texts::BLOCKED_TEXT)
                .reply_to(msg.id)
                .await?;
        }
        AccessDecision::RateLimited(limit) => {
            let text = texts::RATE_LIMIT_TEXT.replace("{limit}", &limit.to_string());
            bot.send_message(msg.chat.id, text)
                .reply_markup(keyboards::donate_kb(
                    &state.config.donate_url,
                    &state.config.donate_card,
                ))
                .reply_to(msg.id)
                .await?;
        }
        AccessDecision::Allowed => {}
    }
    Ok(())
}

/// Конвертация ошибки prefs для teloxide.
fn prefs_error(error: prefs::PrefsError) -> RequestError {
    RequestError::Io(std::sync::Arc::new(std::io::Error::other(
        error.to_string(),
    )))
}

/// Приватный ли чат. Порт `_is_private_chat` (`bot.py:565`).
pub fn is_private_chat(chat: &teloxide::types::Chat) -> bool {
    matches!(chat.kind, teloxide::types::ChatKind::Private(_))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_lang_code_matches_python_regex() {
        assert_eq!(extract_lang_code("/ru"), Some("ru".to_string()));
        assert_eq!(extract_lang_code("/rus"), Some("rus".to_string()));
        assert_eq!(extract_lang_code("/ru@bot"), Some("ru".to_string()));
        assert_eq!(extract_lang_code("  /EN  "), Some("en".to_string()));
        assert_eq!(extract_lang_code("/ru extra"), None);
        assert_eq!(extract_lang_code("/rusya"), None);
        assert_eq!(extract_lang_code("/r"), None);
        assert_eq!(extract_lang_code("/ru@"), None);
        assert_eq!(extract_lang_code("привет"), None);
    }

    #[test]
    fn command_name_strips_bot_mention() {
        assert_eq!(command_name("/help"), Some("help".to_string()));
        assert_eq!(command_name("/help@my_bot"), Some("help".to_string()));
        assert_eq!(command_name("/summary now"), Some("summary".to_string()));
        assert_eq!(command_name("привет"), None);
    }

    #[test]
    fn start_help_about_are_not_rate_limited() {
        assert!(!command_needs_rate_limit("start"));
        assert!(!command_needs_rate_limit("help"));
        assert!(!command_needs_rate_limit("about"));
        assert!(!command_needs_rate_limit("donate"));
        assert!(command_needs_rate_limit("auto"));
        assert!(command_needs_rate_limit("ton"));
        assert!(command_needs_rate_limit("check"));
        assert!(command_needs_rate_limit("summary"));
    }

    #[test]
    fn bot_result_text_detection() {
        assert!(is_bot_result_text("📝 Текст:\nпривет"));
        assert!(is_bot_result_text("🎭 Текст с интонацией:\nпривет"));
        assert!(is_bot_result_text("✅ Проверено:\nпривет"));
        assert!(!is_bot_result_text("📌 Кратко:\nпривет"));
        assert!(is_summary_result_text("📌 Кратко:\nпривет"));
        assert!(!is_bot_result_text("обычный текст"));
    }
}
