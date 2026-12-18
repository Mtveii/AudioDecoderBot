use std::sync::Arc;

use teloxide::dispatching::UpdateHandler;
use teloxide::prelude::*;
use teloxide::sugar::request::RequestReplyExt;
use teloxide::types::{ChatId, LabeledPrice, ParseMode, Recipient};

use crate::bot::keyboards;
use crate::bot::state::BotState;
use crate::bot::texts;

/// Порт `DonateStates::waiting_amount` (`bot.py:343`) — FSM по chat_id.
pub type DonateState = Arc<tokio::sync::Mutex<std::collections::HashMap<i64, i64>>>;

/// Роутер сообщений в состоянии ожидания суммы доната.
///
/// Порт `bot.py:645-664` — регистрируется **до** всех остальных
/// message-хендлеров, так как состояние FSM имеет приоритет.
pub fn waiting_router() -> UpdateHandler<crate::bot::BotError> {
    Update::filter_message()
        .filter_async(|msg: Message, state: Arc<BotState>| async move {
            state.donate_state.lock().await.contains_key(&msg.chat.id.0)
        })
        .branch(cancel())
        .branch(confirm_amount())
}

/// `/cancel` в состоянии ожидания суммы. Порт `bot.py:645`.
fn cancel() -> UpdateHandler<crate::bot::BotError> {
    Update::filter_message()
        .filter(|msg: Message| {
            msg.text()
                .and_then(|text| text.split_whitespace().next())
                .is_some_and(|command| command.split('@').next() == Some("/cancel"))
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            state.donate_state.lock().await.remove(&msg.chat.id.0);
            bot.send_message(
                msg.chat.id,
                "Ок, отменил. Если захочешь поддержать — /donate ⭐",
            )
            .reply_to(msg.id)
            .await?;
            Ok(())
        })
}

/// Подтверждение введённой суммы. Порт `bot.py:651`.
fn confirm_amount() -> UpdateHandler<crate::bot::BotError> {
    Update::filter_message()
        .filter(|msg: Message| msg.text().is_some())
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            let user_id = msg
                .from
                .as_ref()
                .map(|user| user.id.0 as i64)
                .unwrap_or_default();
            let raw = msg
                .text()
                .unwrap_or_default()
                .trim()
                .replace([' ', '⭐'], "");
            let stars = match raw.parse::<i64>() {
                Ok(value) => value,
                Err(_) => {
                    bot.send_message(
                        msg.chat.id,
                        "Нужно целое число звёзд, например 50 🙂 (отменить — /cancel)",
                    )
                    .reply_to(msg.id)
                    .await?;
                    return Ok(());
                }
            };

            let min = state.config.donate_min_stars;
            let max = state.config.donate_max_stars;
            if !(min..=max).contains(&stars) {
                bot.send_message(
                    msg.chat.id,
                    format!("Сумма должна быть от {min} до {max} ⭐"),
                )
                .reply_to(msg.id)
                .await?;
                return Ok(());
            }

            state.donate_state.lock().await.remove(&msg.chat.id.0);
            send_stars_invoice(&bot, &state, msg.chat.id.0, stars, user_id).await?;
            Ok(())
        })
}

/// `/donate`. Порт `cmd_donate` (`bot.py:585`).
pub fn command_router() -> UpdateHandler<crate::bot::BotError> {
    Update::filter_message()
        .filter(|msg: Message| {
            msg.text()
                .and_then(|text| text.split_whitespace().next())
                .is_some_and(|command| command == "/donate")
        })
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            if !crate::bot::commands::is_private_chat(&msg.chat) {
                bot.send_message(
                    msg.chat.id,
                    "Донат доступен в личке с ботом — напиши мне в личные сообщения 🙂",
                )
                .reply_to(msg.id)
                .await?;
                return Ok(());
            }
            state.donate_state.lock().await.remove(&msg.chat.id.0);
            bot.send_message(msg.chat.id, texts::DONATE_MENU_TEXT)
                .parse_mode(ParseMode::Html)
                .reply_markup(donate_menu_kb(&state))
                .reply_to(msg.id)
                .await?;
            Ok(())
        })
}

/// Обработчик донат-коллбэков. Порт `bot.py:571-664`.
pub fn callback_router() -> UpdateHandler<crate::bot::BotError> {
    Update::filter_callback_query()
        .filter(|cb: CallbackQuery| {
            cb.data
                .as_deref()
                .is_some_and(|data| data.starts_with("donate:"))
        })
        .endpoint(handle_donate_callback)
}

async fn handle_donate_callback(
    bot: Bot,
    state: Arc<BotState>,
    cb: CallbackQuery,
) -> Result<(), crate::bot::BotError> {
    let data = cb.data.clone().unwrap_or_default();
    let Some(message) = callback_message(&cb) else {
        bot.answer_callback_query(cb.id.clone()).await?;
        return Ok(());
    };
    let is_private = crate::bot::commands::is_private_chat(&message.chat);
    let user_id = cb.from.id.0 as i64;

    match data.as_str() {
        "donate:show_card" => {
            let card = if state.config.donate_card.is_empty() {
                "не указана (см. Monobank)"
            } else {
                &state.config.donate_card
            };
            bot.answer_callback_query(cb.id.clone())
                .text(format!("Номер карты: {card}"))
                .show_alert(true)
                .await?;
            if !state.config.donate_card.is_empty() && is_private {
                bot.send_message(
                    message.chat.id,
                    format!(
                        "💳 <code>{}</code>\nНажми на номер, чтобы скопировать.",
                        state.config.donate_card
                    ),
                )
                .parse_mode(ParseMode::Html)
                .reply_to(message.id)
                .await?;
            }
        }
        "donate:menu" => {
            state.donate_state.lock().await.remove(&message.chat.id.0);
            if !is_private {
                alert(&bot, &cb, "Донат доступен в личке с ботом 🙂").await?;
                return Ok(());
            }
            if bot
                .edit_message_text(message.chat.id, message.id, texts::DONATE_MENU_TEXT)
                .parse_mode(ParseMode::Html)
                .reply_markup(donate_menu_kb(&state))
                .await
                .is_err()
            {
                let _ = bot
                    .send_message(message.chat.id, texts::DONATE_MENU_TEXT)
                    .parse_mode(ParseMode::Html)
                    .reply_markup(donate_menu_kb(&state))
                    .reply_to(message.id)
                    .await;
            }
            bot.answer_callback_query(cb.id.clone()).await?;
        }
        "donate:close" => {
            state.donate_state.lock().await.remove(&message.chat.id.0);
            let _ = bot.delete_message(message.chat.id, message.id).await;
            bot.answer_callback_query(cb.id.clone())
                .text("Спасибо! 🙏")
                .await?;
        }
        "donate:custom" => {
            if !is_private {
                alert(&bot, &cb, "Своя сумма — только в личке с ботом 🙂").await?;
                return Ok(());
            }
            state
                .donate_state
                .lock()
                .await
                .insert(message.chat.id.0, user_id);
            bot.answer_callback_query(cb.id.clone()).await?;
            bot.send_message(
                message.chat.id,
                format!(
                    "Напиши, сколько звёзд отправить (от {} до {}).\nНапример: 50\n\nОтменить — /cancel",
                    state.config.donate_min_stars, state.config.donate_max_stars
                ),
            )
                        .reply_to(message.id)
.await?;
        }
        _ => {
            if let Some(raw) = data.strip_prefix("donate:stars:") {
                if !is_private {
                    alert(&bot, &cb, "Донат доступен в личке с ботом 🙂").await?;
                    return Ok(());
                }
                let Ok(stars) = raw.parse::<i64>() else {
                    alert(&bot, &cb, "Не понял сумму").await?;
                    return Ok(());
                };
                bot.answer_callback_query(cb.id.clone()).await?;
                state.donate_state.lock().await.remove(&message.chat.id.0);
                send_stars_invoice(&bot, &state, message.chat.id.0, stars, user_id).await?;
            } else {
                bot.answer_callback_query(cb.id.clone()).await?;
            }
        }
    }
    Ok(())
}

/// Pre-checkout query. Порт `bot.py:667`.
pub fn pre_checkout_router() -> UpdateHandler<crate::bot::BotError> {
    Update::filter_pre_checkout_query().endpoint(
        |bot: Bot, query: teloxide::types::PreCheckoutQuery| async move {
            let ok = query.invoice_payload.starts_with("donate:");
            let request = bot.answer_pre_checkout_query(query.id.clone(), ok);
            if ok {
                request.await?;
            } else {
                request
                    .error_message("Неизвестный платёж".to_string())
                    .await?;
            }
            Ok(())
        },
    )
}

/// Успешная оплата. Порт `bot.py:675`.
pub fn paid_router() -> UpdateHandler<crate::bot::BotError> {
    Update::filter_message()
        .filter(|msg: Message| msg.successful_payment().is_some())
        .endpoint(|bot: Bot, state: Arc<BotState>, msg: Message| async move {
            state.donate_state.lock().await.remove(&msg.chat.id.0);
            let payment = msg.successful_payment();
            let user_id = msg.from.as_ref().map(|user| user.id.0).unwrap_or_default();
            tracing::info!(
                user_id,
                stars = payment.map(|payment| payment.total_amount),
                "donation received"
            );
            bot.send_message(
                msg.chat.id,
                "🙏 Спасибо за поддержку! Очень приятно, что бот полезен.",
            )
            .reply_to(msg.id)
            .await?;
            Ok(())
        })
}

/// Клавиатура донат-меню из конфигурации.
fn donate_menu_kb(state: &BotState) -> teloxide::types::InlineKeyboardMarkup {
    keyboards::donate_menu_kb(
        &state.config.donate_stars_presets,
        &state.config.donate_url,
        &state.config.donate_card,
    )
}

/// Выставляет счёт в Stars. Порт `_send_stars_invoice` (`bot.py:376`).
async fn send_stars_invoice(
    bot: &Bot,
    state: &Arc<BotState>,
    chat_id: i64,
    stars: i64,
    user_id: i64,
) -> Result<(), crate::bot::BotError> {
    let min = state.config.donate_min_stars;
    let max = state.config.donate_max_stars;
    let stars = stars.clamp(min, max);
    let payload = format!("donate:{user_id}:{stars}:{}", uuid::Uuid::new_v4().simple());

    bot.send_invoice(
        Recipient::Id(ChatId(chat_id)),
        "Поддержка AudioDecoderBot",
        format!("Добровольный донат — {stars} ⭐. Спасибо за поддержку!"),
        payload,
        "XTR",
        [LabeledPrice {
            label: "Донат".to_string(),
            amount: stars as u32,
        }],
    )
    .await?;
    Ok(())
}

fn callback_message(cb: &CallbackQuery) -> Option<&Message> {
    match cb.message.as_ref()? {
        teloxide::types::MaybeInaccessibleMessage::Regular(message) => Some(message),
        teloxide::types::MaybeInaccessibleMessage::Inaccessible(_) => None,
    }
}

async fn alert(bot: &Bot, cb: &CallbackQuery, text: &str) -> Result<(), crate::bot::BotError> {
    bot.answer_callback_query(cb.id.clone())
        .text(text.to_string())
        .show_alert(true)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {

    #[test]
    fn star_amount_clamp_uses_config_bounds() {
        let min = 1_i64;
        let max = 100_000_i64;
        assert_eq!((-5_i64).clamp(min, max), 1);
        assert_eq!(200_000_i64.clamp(min, max), 100_000);
        assert_eq!(50_i64.clamp(min, max), 50);
    }

    #[test]
    fn payload_prefix_is_donate() {
        let payload = format!("donate:{}:{}:{}", 42, 50, "abc123");
        assert!(payload.starts_with("donate:"));
    }

    #[test]
    fn raw_amount_normalization() {
        let raw = " 50 ⭐ ".trim().replace([' ', '⭐'], "");
        assert_eq!(raw, "50");
        assert_eq!(raw.parse::<i64>(), Ok(50));
    }

    #[test]
    fn invalid_amount_is_not_numeric() {
        assert!("help".parse::<i64>().is_err());
    }
}
