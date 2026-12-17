pub mod actions;
pub mod admin;
pub mod cleanup;
pub mod commands;
pub mod donate;
pub mod keyboards;
pub mod media;
pub mod pipeline;
pub mod state;
pub mod status;
pub mod texts;
pub mod transcribe;

use std::sync::Arc;

use teloxide::dispatching::UpdateHandler;
use teloxide::prelude::*;
use teloxide::types::{BotCommand, BotCommandScope};
use teloxide::update_listeners::Polling;
use teloxide::RequestError;

use crate::config::Config;
use state::BotState;

/// Тип ошибки хендлера — порт aiogram-исключений.
pub type BotError = RequestError;

/// Схема маршрутизации апдейтов. Порт `dp` из `bot.py`.
///
/// **Критично:** ветка `fallback_text` обязана быть последней в
/// `commands::message_router()`, иначе она съест `/admin` и прочие команды.
pub fn schema() -> UpdateHandler<BotError> {
    // Порт outer-мидлварей `_pace_user_updates` (`bot.py:123-124`) —
    // растягиваем пачку апдейтов одного пользователя на 0.2 с каждый.
    let paced = dptree::entry().inspect_async(
        |update: teloxide::types::Update, state: Arc<BotState>| async move {
            if let Some(user) = update.from() {
                let delay = state.pacer.reserve(user.id.0 as i64);
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
            }
        },
    );

    let message_handler = donate::waiting_router()
        .branch(donate::command_router())
        .branch(admin::command_router())
        .branch(commands::message_router())
        .branch(media_router())
        .branch(donate::paid_router())
        .branch(commands::fallback_text());

    let callback_handler = actions::callback_router()
        .branch(donate::callback_router())
        .branch(admin::callback_router());
    let payment_handler = donate::pre_checkout_router();

    paced
        .branch(message_handler)
        .branch(callback_handler)
        .branch(payment_handler)
}

/// Роутер медиа. Порт `handle_media` (`bot.py:1308`) и `handle_document` (`bot.py:1319`).
pub fn media_router() -> UpdateHandler<BotError> {
    Update::filter_message()
        .filter(|msg: Message| transcribe::incoming_media(&msg).is_some())
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let user_id = msg
                .from
                .as_ref()
                .map(|user| user.id.0 as i64)
                .unwrap_or_default();
            match commands::check_access(&state, user_id).await {
                commands::AccessDecision::Blocked => {
                    bot.send_message(msg.chat.id, texts::BLOCKED_TEXT).await?;
                    return Ok(());
                }
                commands::AccessDecision::RateLimited(limit) => {
                    let text = texts::RATE_LIMIT_TEXT.replace("{limit}", &limit.to_string());
                    bot.send_message(msg.chat.id, text)
                        .reply_markup(keyboards::donate_kb(
                            &state.config.donate_url,
                            &state.config.donate_card,
                        ))
                        .await?;
                    return Ok(());
                }
                commands::AccessDecision::Allowed => {}
            }

            // Кэшируем медиа для `/ton` и `/ru` без реплая.
            let Some(media) = transcribe::incoming_media(&msg) else {
                return Ok(());
            };
            state.cache.set_last_media(
                msg.chat.id.0,
                crate::cache::MediaRef {
                    file_id: media.file_id.clone(),
                    file_size: media.file_size,
                    file_name: media.file_name.clone(),
                    media_type: media.media_type,
                    message_id: msg.id.0 as i64,
                    chat_id: msg.chat.id.0,
                    user_id,
                },
            );

            let username = msg.from.as_ref().and_then(|user| user.username.clone());
            let first_name = msg.from.as_ref().map(|user| user.first_name.clone());
            transcribe::process_transcription(
                &bot,
                &state,
                &media,
                msg.id.0 as i64,
                user_id,
                username.as_deref(),
                first_name.as_deref(),
                &msg,
                None,
                false,
            )
            .await?;
            Ok(())
        })
}

/// Базовые команды в меню Telegram. Порт `base_cmds` (`bot.py:1641`).
pub fn base_commands() -> Vec<BotCommand> {
    vec![
        BotCommand::new("admin", "📊 Админ-панель"),
        BotCommand::new("help", "Справка"),
        BotCommand::new("about", "О проекте, GitHub, донаты"),
        BotCommand::new("donate", "⭐ Поддержать бота (любая сумма)"),
        BotCommand::new("summary", "Краткий пересказ"),
        BotCommand::new("auto", "Сбросить язык в авто"),
        BotCommand::new("ru", "Язык: русский"),
        BotCommand::new("en", "Language: English"),
        BotCommand::new("de", "Sprache: Deutsch"),
        BotCommand::new("uk", "Мова: українська"),
    ]
}

/// Команды для админов. Порт `admin_cmds` (`bot.py:1654`).
pub fn admin_commands() -> Vec<BotCommand> {
    vec![
        BotCommand::new("admin", "📊 Админ-панель"),
        BotCommand::new("status", "🖥 Мониторинг сервера"),
        BotCommand::new("summary", "Краткий пересказ"),
        BotCommand::new("check", "Перепроверить логичность (маты сохраню)"),
        BotCommand::new("ton", "Перерасшифровать с интонацией"),
        BotCommand::new("broadcast", "📣 Рассылка всем (админ)"),
        BotCommand::new("about", "О проекте, GitHub, донаты"),
        BotCommand::new("donate", "⭐ Поддержать бота (любая сумма)"),
        BotCommand::new("help", "Справка"),
        BotCommand::new("auto", "Сбросить язык в авто"),
        BotCommand::new("ru", "Язык: русский"),
        BotCommand::new("en", "Language: English"),
        BotCommand::new("de", "Sprache: Deutsch"),
        BotCommand::new("uk", "Мова: українська"),
    ]
}

/// Порт `bot.py:1670-1679` — регистрация меню команд.
pub async fn set_my_commands(bot: &Bot, config: &Config) {
    if let Err(error) = bot
        .set_my_commands(base_commands())
        .scope(BotCommandScope::Default)
        .await
    {
        tracing::warn!(error = %error, "set_my_commands failed");
    }

    for admin_id in &config.admin_ids {
        let Ok(chat_id) = admin_id.parse::<i64>() else {
            tracing::warn!(admin_id, "admin id is not numeric — menu skipped");
            continue;
        };
        let result = bot
            .set_my_commands(admin_commands())
            .scope(BotCommandScope::Chat {
                chat_id: ChatId(chat_id).into(),
            })
            .await;
        match result {
            Ok(_) => tracing::info!(admin_id, "admin menu set"),
            Err(error) => tracing::warn!(admin_id, error = %error, "admin menu failed"),
        }
    }
}

/// Запускает polling. Порт `bot.py:1688-1694` — с дропом pending-апдейтов.
pub async fn run_polling(bot: Bot, state: Arc<BotState>) {
    let concurrency = state.config.update_concurrency_limit;
    let listener = Polling::builder(bot.clone())
        .timeout(std::time::Duration::from_secs(10))
        .drop_pending_updates()
        .build();

    let error_handler = Arc::new(|error: RequestError| async move {
        tracing::error!(?error, "An error from the update listener");
    });

    Dispatcher::builder(bot, schema())
        .dependencies(dptree::deps![state])
        .worker_queue_size(concurrency)
        .enable_ctrlc_handler()
        .build()
        .dispatch_with_listener(listener, error_handler)
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_commands_match_python_list() {
        let commands = base_commands();
        assert_eq!(commands.len(), 10);
        assert_eq!(commands[0].command, "admin");
        assert_eq!(commands[1].command, "help");
        assert_eq!(commands[2].command, "about");
        assert_eq!(commands[3].command, "donate");
        assert_eq!(commands[4].command, "summary");
        assert_eq!(commands[5].command, "auto");
        assert_eq!(commands[6].command, "ru");
        assert_eq!(commands[7].command, "en");
        assert_eq!(commands[8].command, "de");
        assert_eq!(commands[9].command, "uk");
    }

    #[test]
    fn admin_commands_match_python_list() {
        let commands = admin_commands();
        assert_eq!(commands.len(), 14);
        let names: Vec<&str> = commands
            .iter()
            .map(|command| command.command.as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "admin",
                "status",
                "summary",
                "check",
                "ton",
                "broadcast",
                "about",
                "donate",
                "help",
                "auto",
                "ru",
                "en",
                "de",
                "uk"
            ]
        );
    }
}
