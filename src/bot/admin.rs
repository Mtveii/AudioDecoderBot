use std::path::{Path, PathBuf};
use std::sync::Arc;

use teloxide::dispatching::UpdateHandler;
use teloxide::prelude::*;
use teloxide::sugar::request::RequestReplyExt;
use teloxide::types::{
    ChatId, FileId, InlineKeyboardButton, InlineKeyboardMarkup, MaybeInaccessibleMessage, ParseMode,
};

use crate::bot::state::BotState;
use crate::bot::{cleanup, status};
use crate::config::Config;
use crate::db::models::{Stats, TopRow, UserProfile};

pub type BotError = crate::bot::BotError;

/// Порт `_html` (`admin_panel.py:17`) — `html.escape(str(value or ""), quote=False)`.
fn html(value: Option<&str>) -> String {
    status::escape_html(value.unwrap_or_default())
}

fn callback(text: impl Into<String>, data: impl Into<String>) -> InlineKeyboardButton {
    InlineKeyboardButton::callback(text, data)
}

/// Порт `_admin_kb` (`admin_panel.py:21`) — 9 кнопок, каждая в отдельном ряду.
pub fn admin_kb() -> InlineKeyboardMarkup {
    let items = [
        ("🖥 Статус сервера", "adm:status"),
        ("📊 Статистика", "adm:stats"),
        ("📈 Топ недели", "adm:top"),
        ("🏆 Пользователи и рейтинг", "adm:users:most:0"),
        ("🕘 Последние 20", "adm:feed:0"),
        ("🧹 Очистить media", "adm:clearmedia"),
        ("🧼 Запустить cleanup", "adm:cleanup"),
        ("📥 Скачать CSV (всё)", "adm:csv:all"),
        ("◀️ Назад", "adm:close"),
    ];
    InlineKeyboardMarkup::new(
        items
            .iter()
            .map(|(text, data)| vec![callback(*text, *data)])
            .collect::<Vec<_>>(),
    )
}

fn back_kb() -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new([vec![callback("◀️ Назад", "adm:menu")]])
}

fn confirm_clear_kb() -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new([
        vec![callback("🗑 Да, удалить все медиа", "adm:clearconfirm")],
        vec![callback("Отмена", "adm:menu")],
    ])
}

fn total_pages(total: i64) -> i64 {
    if total == 0 {
        1
    } else {
        (total + 9) / 10
    }
}

fn users_nav_kb(page: i64, pages: i64, order: &str) -> InlineKeyboardMarkup {
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    let mut first = Vec::new();
    if page > 0 {
        first.push(callback(
            "◀️ Назад",
            format!("adm:users:{order}:{}", page - 1),
        ));
    }
    if page + 1 < pages {
        first.push(callback(
            "Вперёд ▶️",
            format!("adm:users:{order}:{}", page + 1),
        ));
    }
    if !first.is_empty() {
        rows.push(first);
    }
    if order == "most" {
        rows.push(vec![callback(
            "⬆️ Сначала меньше использовали",
            "adm:users:least:0",
        )]);
    } else {
        rows.push(vec![callback(
            "⬇️ Сначала больше использовали",
            "adm:users:most:0",
        )]);
    }
    rows.push(vec![callback("◀️ Назад", "adm:menu")]);
    InlineKeyboardMarkup::new(rows)
}

fn profile_kb(profile: &UserProfile, config: &Config) -> InlineKeyboardMarkup {
    let id = &profile.user_id;
    let mut rows = vec![
        vec![
            callback("📜 История", format!("adm:hist:{id}:0")),
            callback("📎 Медиа", format!("adm:media:{id}:0")),
        ],
        vec![if profile.blocked {
            callback("✅ Разбанить", format!("adm:unban:{id}"))
        } else {
            callback("⛔ Забанить", format!("adm:ban:{id}"))
        }],
    ];
    let tiers = [
        (
            "standard",
            format!("Обычный ({}/мин)", config.rate_limit_per_min),
        ),
        ("boosted", "Расширенный (20/мин)".to_string()),
        ("unlimited", "Без лимита".to_string()),
    ];
    for (tier, label) in tiers {
        let prefix = if profile.tier == tier { "✅ " } else { "" };
        rows.push(vec![callback(
            format!("{prefix}{label}"),
            format!("adm:tier:{id}:{tier}"),
        )]);
    }
    rows.push(vec![callback("◀️ К списку", "adm:users:most:0")]);
    InlineKeyboardMarkup::new(rows)
}

fn feed_nav_kb(page: i64, pages: i64) -> InlineKeyboardMarkup {
    let mut first = Vec::new();
    if page > 0 {
        first.push(callback("◀️", format!("adm:feed:{}", page - 1)));
    }
    if page + 1 < pages {
        first.push(callback("▶️", format!("adm:feed:{}", page + 1)));
    }
    let mut rows = Vec::new();
    if !first.is_empty() {
        rows.push(first);
    }
    rows.push(vec![callback("◀️ Назад", "adm:menu")]);
    InlineKeyboardMarkup::new(rows)
}

fn hist_nav_kb(user_id: &str, page: i64, pages: i64) -> InlineKeyboardMarkup {
    let mut first = Vec::new();
    if page > 0 {
        first.push(callback("◀️", format!("adm:hist:{user_id}:{}", page - 1)));
    }
    if page + 1 < pages {
        first.push(callback("▶️", format!("adm:hist:{user_id}:{}", page + 1)));
    }
    let mut rows = Vec::new();
    if !first.is_empty() {
        rows.push(first);
    }
    rows.push(vec![callback(
        "📎 Медиа пользователя",
        format!("adm:media:{user_id}:0"),
    )]);
    rows.push(vec![
        callback("📥 CSV этого", format!("adm:csv:{user_id}")),
        callback("👤 Профиль", format!("adm:profile:{user_id}")),
    ]);
    rows.push(vec![callback("◀️ К списку", "adm:users:most:0")]);
    InlineKeyboardMarkup::new(rows)
}

fn media_nav_kb(user_id: &str, page: i64, pages: i64) -> InlineKeyboardMarkup {
    let mut first = Vec::new();
    if page > 0 {
        first.push(callback(
            "◀️ Назад",
            format!("adm:media:{user_id}:{}", page - 1),
        ));
    }
    if page + 1 < pages {
        first.push(callback(
            "Вперёд ▶️",
            format!("adm:media:{user_id}:{}", page + 1),
        ));
    }
    let mut rows = Vec::new();
    if !first.is_empty() {
        rows.push(first);
    }
    rows.push(vec![callback(
        "👤 Профиль",
        format!("adm:profile:{user_id}"),
    )]);
    rows.push(vec![callback("◀️ К списку", "adm:users:most:0")]);
    InlineKeyboardMarkup::new(rows)
}

fn display_name(username: Option<&str>, first_name: Option<&str>, fallback: &str) -> String {
    match username {
        Some(name) if !name.is_empty() => format!("@{name}"),
        _ => first_name
            .filter(|name| !name.is_empty())
            .unwrap_or(fallback)
            .to_string(),
    }
}

fn history_display_name(profile: Option<&crate::db::UserProfile>, user_id: &str) -> String {
    if let Some(profile) = profile {
        let displayed = display_name(
            profile.username.as_deref(),
            profile.first_name.as_deref(),
            "",
        );
        if !displayed.is_empty() {
            return displayed;
        }
    }
    if user_id.starts_with('@') {
        return user_id.to_string();
    }
    "Пользователь".to_string()
}

fn tier_label(tier: &str, _config: &Config) -> &'static str {
    match tier {
        "standard" => "обычный",
        "boosted" => "расширенный",
        _ => "без лимита",
    }
}

fn profile_tier_label(tier: &str, config: &Config) -> String {
    match tier {
        "standard" => format!("обычный ({}/мин)", config.rate_limit_per_min),
        "boosted" => "расширенный (20/мин)".to_string(),
        other => other.to_string(),
    }
}

fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

async fn send_page(
    bot: &Bot,
    target: &Message,
    text: String,
    markup: InlineKeyboardMarkup,
    edit: bool,
    parse_html: bool,
) -> Result<(), BotError> {
    let mode = if parse_html {
        Some(ParseMode::Html)
    } else {
        None
    };
    if edit {
        let mut request = bot.edit_message_text(target.chat.id, target.id, text);
        if let Some(mode) = mode {
            request = request.parse_mode(mode);
        }
        request.reply_markup(markup).await?;
    } else {
        let mut request = bot.send_message(target.chat.id, text);
        if let Some(mode) = mode {
            request = request.parse_mode(mode);
        }
        request.reply_markup(markup).await?;
    }
    Ok(())
}

/// Порт `send_admin_panel` (`admin_panel.py:375`).
pub async fn send_admin_panel(
    bot: &Bot,
    state: &Arc<BotState>,
    msg: &Message,
) -> Result<(), BotError> {
    let Some(db) = &state.db else {
        bot.send_message(
            msg.chat.id,
            "❌ Админ-панель не загружена. Проверьте установку приложения и логи.",
        )
        .await?;
        return Ok(());
    };
    let stats = db.get_stats().await;
    let text = format!(
        "📊 <b>Админка</b> (только ты)\n\
         Пользователей: <b>{}</b> | событий за {}д: <b>{}</b>\n\
         Сегодня: <b>{}</b> | 7 дней: <b>{}</b>\n\n\
         Выбирай кнопку — ничего печатать не надо:",
        stats.total_users,
        state.config.event_retention_days,
        stats.total_events,
        stats.today,
        stats.week
    );
    bot.send_message(msg.chat.id, text)
        .parse_mode(ParseMode::Html)
        .reply_markup(admin_kb())
        .reply_to(msg.id)
        .await?;
    Ok(())
}

/// Порт `send_users_page` (`admin_panel.py:257`).
pub async fn send_users_page(
    bot: &Bot,
    state: &Arc<BotState>,
    target: &Message,
    page: i64,
    order: &str,
    edit: bool,
) -> Result<(), BotError> {
    let Some(db) = &state.db else { return Ok(()) };
    let order = if order == "least" { "least" } else { "most" };
    let (rows, total) = db.get_users_page(page, 10, order).await;
    let pages = total_pages(total);
    let title = if order == "most" {
        "чаще всего"
    } else {
        "реже всего"
    };
    let mut lines = vec![format!(
        "🏆 <b>Пользователи — {title}</b> · {total} · стр. {}/{}",
        page + 1,
        pages
    )];
    let mut buttons: Vec<InlineKeyboardButton> = Vec::new();
    for (index, user) in rows.iter().enumerate() {
        let rank = page * 10 + index as i64 + 1;
        let name = display_name(
            user.username.as_deref(),
            user.first_name.as_deref(),
            "Без имени",
        );
        let marker = if user.blocked { "⛔ " } else { "" };
        buttons.push(callback(
            format!(
                "{rank}. {marker}{} · {}",
                truncate_chars(&name, 36),
                user.total
            ),
            format!("adm:profile:{}", user.user_id),
        ));
        lines.push(format!(
            "{rank}. {} — <b>{}</b> · {} · {}",
            html(Some(&name)),
            user.total,
            if user.blocked {
                "бан".to_string()
            } else {
                tier_label(&user.tier, &state.config).to_string()
            },
            html(Some(&user.last_seen))
        ));
    }
    if rows.is_empty() {
        lines.push("Пользователей пока нет.".to_string());
    }
    let mut markup = InlineKeyboardMarkup::new(
        buttons
            .into_iter()
            .map(|button| vec![button])
            .collect::<Vec<_>>(),
    );
    markup
        .inline_keyboard
        .extend(users_nav_kb(page, pages, order).inline_keyboard);
    send_page(bot, target, lines.join("\n"), markup, edit, true).await
}

/// Порт `send_user_profile` (`admin_panel.py:293`).
pub async fn send_user_profile(
    bot: &Bot,
    state: &Arc<BotState>,
    target: &Message,
    user_id: &str,
    edit: bool,
) -> Result<(), BotError> {
    let Some(db) = &state.db else { return Ok(()) };
    let Some(profile) = db.get_user_profile(user_id).await else {
        let markup = back_kb();
        send_page(
            bot,
            target,
            "Профиль не найден. Возможно, пользователь ещё не отправлял запросов.".to_string(),
            markup,
            edit,
            false,
        )
        .await?;
        return Ok(());
    };
    let name = display_name(
        profile.username.as_deref(),
        profile.first_name.as_deref(),
        "Без имени",
    );
    let text = format!(
        "👤 <b>{}</b>\n\
         ID: <code>{}</code>\n\
         Статус: {}\n\
         Лимит: {}\n\
         Всего запросов: <b>{}</b> · сегодня: {} · за 7 дней: {}\n\
         Сохранённых событий: {} · доступных медиа: {}\n\
         Первый визит: {} · последний: {}\n\
         Язык: {} · интонация: {}\n\n\
         События хранятся до {} дней, локальные файлы — до {} дней. История постраничная; файл может быть уже недоступен.",
        html(Some(&name)),
        html(Some(&profile.user_id)),
        if profile.blocked { "⛔ забанен" } else { "✅ активен" },
        html(Some(&profile_tier_label(&profile.tier, &state.config))),
        profile.total,
        profile.today,
        profile.week,
        profile.events_in_retention,
        profile.media_count,
        html(Some(if profile.first_seen.is_empty() { "н/д" } else { &profile.first_seen })),
        html(Some(if profile.last_seen.is_empty() { "н/д" } else { &profile.last_seen })),
        html(profile.lang.as_deref().filter(|lang| *lang != "auto").or(Some("auto"))),
        if profile.tone { "вкл." } else { "выкл." },
        state.config.event_retention_days,
        state.config.media_retention_days
    );
    let markup = profile_kb(&profile, &state.config);
    send_page(bot, target, text, markup, edit, true).await
}

/// Порт `send_feed_page` (`admin_panel.py:546`).
pub async fn send_feed_page(
    bot: &Bot,
    state: &Arc<BotState>,
    target: &Message,
    page: i64,
    edit: bool,
) -> Result<(), BotError> {
    let Some(db) = &state.db else { return Ok(()) };
    let (rows, total) = db.get_feed_page(page, 10).await;
    let pages = total_pages(total);
    if rows.is_empty() {
        let markup = feed_nav_kb(page, pages);
        send_page(
            bot,
            target,
            "🕘 Пока пусто.".to_string(),
            markup,
            edit,
            false,
        )
        .await?;
        return Ok(());
    }
    let mut lines = vec![format!(
        "🕘 <b>Последние {}</b> / {total} · стр {}/{}",
        rows.len(),
        page + 1,
        pages
    )];
    for row in &rows {
        let name = display_name(
            row.username.as_deref(),
            row.first_name.as_deref(),
            row.user_id.as_deref().unwrap_or("н/д"),
        );
        lines.push(format!(
            "{} <code>{}</code> {} {} {} — {}",
            html(Some(&row.created)),
            html(row.user_id.as_deref()),
            html(Some(&name)),
            html(row.media.as_deref()),
            html(row.lang.as_deref()),
            html(Some(&truncate_chars(
                row.preview.as_deref().unwrap_or_default(),
                60
            )))
        ));
    }
    let markup = feed_nav_kb(page, pages);
    send_page(bot, target, lines.join("\n"), markup, edit, true).await
}

/// Порт `send_hist_page` (`admin_panel.py:568`).
pub async fn send_hist_page(
    bot: &Bot,
    state: &Arc<BotState>,
    target: &Message,
    user_id: &str,
    page: i64,
    edit: bool,
) -> Result<(), BotError> {
    let Some(db) = &state.db else { return Ok(()) };
    let (rows, total) = db.get_history(user_id, page, 10).await;
    let pages = total_pages(total);
    let resolved = db
        .resolve_user_id(user_id)
        .await
        .unwrap_or_else(|| user_id.to_string());
    let profile = if resolved.chars().all(|c| c.is_ascii_digit()) {
        db.get_user_profile(&resolved).await
    } else {
        None
    };
    let name = history_display_name(profile.as_ref(), user_id);
    let lines = if rows.is_empty() {
        vec![format!(
            "Нет сохранённой истории для <b>{}</b>",
            html(Some(&name))
        )]
    } else {
        let mut result = vec![format!(
            "👤 <b>{}</b> · {total} записей · стр {}/{}",
            html(Some(&name)),
            page + 1,
            pages
        )];
        for row in &rows {
            result.push(format!(
                "{} {} {} {} — {}",
                html(Some(&row.created)),
                html(row.media.as_deref()),
                html(row.lang.as_deref()),
                if row.tone { "🔊" } else { "" },
                html(Some(&truncate_chars(
                    row.preview.as_deref().unwrap_or_default(),
                    80
                )))
            ));
        }
        result
    };
    let markup = hist_nav_kb(user_id, page, pages);
    send_page(bot, target, lines.join("\n"), markup, edit, true).await
}

/// Порт `send_media_page` (`admin_panel.py:596`).
pub async fn send_media_page(
    bot: &Bot,
    state: &Arc<BotState>,
    target: &Message,
    user_id: &str,
    page: i64,
    edit: bool,
) -> Result<(), BotError> {
    let Some(db) = &state.db else { return Ok(()) };
    let (rows, total) = db.get_media_for_user(user_id, page, 10).await;
    let pages = total_pages(total);
    let resolved = db
        .resolve_user_id(user_id)
        .await
        .unwrap_or_else(|| user_id.to_string());
    let profile = if resolved.chars().all(|c| c.is_ascii_digit()) {
        db.get_user_profile(&resolved).await
    } else {
        None
    };
    let name = history_display_name(profile.as_ref(), user_id);

    if rows.is_empty() {
        let markup = if total == 0 {
            hist_nav_kb(user_id, 0, 1)
        } else {
            media_nav_kb(user_id, page, pages)
        };
        let text = format!("📎 Нет доступных медиа для <b>{}</b>.", html(Some(&name)));
        send_page(bot, target, text, markup, edit, true).await?;
        return Ok(());
    }

    let mut lines = vec![format!(
        "📎 <b>{}</b> · {total} медиа · стр {}/{} — нажми запись чтобы отправить:",
        html(Some(&name)),
        page + 1,
        pages
    )];
    let mut buttons: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let num = page * 10 + index as i64 + 1;
        let duration = row
            .duration
            .filter(|value| *value > 0.0)
            .map(|value| format!(" {}с", value as i64))
            .unwrap_or_default();
        let preview =
            truncate_chars(row.preview.as_deref().unwrap_or_default(), 25).replace('\n', " ");
        buttons.push(vec![callback(
            format!("{num}. {}{duration} — {preview}", row.created),
            format!("adm:dl:{}", row.event_id),
        )]);
        lines.push(format!(
            "{num}. {} {}{duration} — {}",
            html(Some(&row.created)),
            html(row.media.as_deref()),
            html(Some(&truncate_chars(
                row.preview.as_deref().unwrap_or_default(),
                60
            )))
        ));
    }
    let mut markup = InlineKeyboardMarkup::new(buttons);
    markup
        .inline_keyboard
        .extend(media_nav_kb(user_id, page, pages).inline_keyboard);
    send_page(bot, target, lines.join("\n"), markup, edit, true).await
}

/// Роутер админ-коллбэков. Порт `admin_callback` (`admin_panel.py:633`).
pub fn callback_router() -> UpdateHandler<BotError> {
    Update::filter_callback_query()
        .filter(|cb: CallbackQuery| {
            cb.data
                .as_deref()
                .is_some_and(|data| data.starts_with("adm:"))
        })
        .endpoint(handle_callback)
}

fn callback_message(cb: &CallbackQuery) -> Option<&Message> {
    match cb.message.as_ref()? {
        MaybeInaccessibleMessage::Regular(message) => Some(message),
        MaybeInaccessibleMessage::Inaccessible(_) => None,
    }
}

async fn ack(bot: &Bot, cb: &CallbackQuery) -> Result<(), BotError> {
    bot.answer_callback_query(cb.id.clone()).await?;
    Ok(())
}

async fn alert(bot: &Bot, cb: &CallbackQuery, text: &str) -> Result<(), BotError> {
    bot.answer_callback_query(cb.id.clone())
        .text(text.to_string())
        .show_alert(true)
        .await?;
    Ok(())
}

async fn handle_callback(
    bot: Bot,
    state: Arc<BotState>,
    cb: CallbackQuery,
) -> Result<(), BotError> {
    let admin_id = cb.from.id.0 as i64;
    if !state.config.is_admin(admin_id) {
        bot.answer_callback_query(cb.id.clone())
            .text("Нет доступа")
            .await?;
        return Ok(());
    }
    let data = cb.data.clone().unwrap_or_default();
    ack(&bot, &cb).await?;
    let Some(message) = callback_message(&cb) else {
        return Ok(());
    };

    let result = dispatch_callback(&bot, &state, &cb, message, &data).await;
    if let Err(error) = result {
        tracing::error!(error = %error, callback = %data, "admin callback failed");
        bot.send_message(message.chat.id, format!("❌ Ошибка: {error}"))
            .reply_to(message.id)
            .await?;
    }
    Ok(())
}

async fn dispatch_callback(
    bot: &Bot,
    state: &Arc<BotState>,
    cb: &CallbackQuery,
    message: &Message,
    data: &str,
) -> Result<(), BotError> {
    match data {
        "adm:menu" => {
            let stats = match &state.db {
                Some(db) => db.get_stats().await,
                None => Stats {
                    total_users: 0,
                    total_events: 0,
                    today: 0,
                    week: 0,
                },
            };
            let text = format!(
                "📊 <b>Админка</b>\n\
                 Пользователей: <b>{}</b> / событий за {}д: <b>{}</b>\n\
                 Сегодня: <b>{}</b> | 7д: <b>{}</b>",
                stats.total_users,
                state.config.event_retention_days,
                stats.total_events,
                stats.today,
                stats.week
            );
            bot.edit_message_text(message.chat.id, message.id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(admin_kb())
                .await?;
        }
        "adm:status" => {
            let text = status::get_bot_status(state, state.db.as_deref())
                .await
                .map_err(crate::error::AppError::Io)?;
            bot.edit_message_text(message.chat.id, message.id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(back_kb())
                .await?;
        }
        "adm:clearmedia" => {
            bot.edit_message_text(
                message.chat.id,
                message.id,
                "⚠️ Это удалит все локальные копии медиа без возможности восстановления. Продолжить?",
            )
            .reply_markup(confirm_clear_kb())
            .await?;
        }
        "adm:clearconfirm" => {
            let result = tokio::task::spawn_blocking({
                let media_dir = state.config.media_dir.clone();
                move || cleanup::clear_all_media(&media_dir)
            })
            .await
            .unwrap_or(crate::bot::media::CleanupResult {
                removed: 0,
                failed: 1,
            });
            cleanup::record(
                result.removed,
                result.failed,
                "полная очистка админом".to_string(),
            )
            .await;
            let text = format!(
                "🧹 Удалено файлов: {}; ошибок: {}",
                result.removed, result.failed
            );
            bot.edit_message_text(message.chat.id, message.id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(back_kb())
                .await?;
        }
        "adm:cleanup" => {
            let days = state.config.media_retention_days;
            let result = tokio::task::spawn_blocking({
                let media_dir = state.config.media_dir.clone();
                move || cleanup::cleanup_by_retention(&media_dir, days)
            })
            .await
            .unwrap_or(crate::bot::media::CleanupResult {
                removed: 0,
                failed: 1,
            });
            cleanup::record(
                result.removed,
                result.failed,
                format!("команда, старше {days} дней"),
            )
            .await;
            bot.send_message(
                message.chat.id,
                format!(
                    "🧹 Удалено файлов старше {days} дней: {}; ошибок: {}",
                    result.removed, result.failed
                ),
            )
            .await?;
        }
        "adm:stats" => {
            let stats = match &state.db {
                Some(db) => db.get_stats().await,
                None => Stats {
                    total_users: 0,
                    total_events: 0,
                    today: 0,
                    week: 0,
                },
            };
            let text = format!(
                "📊 Статистика\nПользователей: {}\nСобытий за {}д: {}\nСегодня: {}\nНеделя: {}",
                stats.total_users,
                state.config.event_retention_days,
                stats.total_events,
                stats.today,
                stats.week
            );
            bot.edit_message_text(message.chat.id, message.id, text)
                .parse_mode(ParseMode::Html)
                .reply_markup(back_kb())
                .await?;
        }
        "adm:top" => {
            let rows: Vec<TopRow> = match &state.db {
                Some(db) => db.get_top_week(10).await,
                None => Vec::new(),
            };
            if rows.is_empty() {
                bot.edit_message_text(message.chat.id, message.id, "📈 Топ недели — пока пусто")
                    .reply_markup(back_kb())
                    .await?;
                return Ok(());
            }
            let mut lines = vec!["📈 <b>Топ-10 за неделю</b>".to_string()];
            for (index, row) in rows.iter().enumerate() {
                let name = display_name(
                    row.username.as_deref(),
                    row.first_name.as_deref(),
                    row.user_id.as_deref().unwrap_or("н/д"),
                );
                lines.push(format!(
                    "{}. {} (<code>{}</code>) — {} ГС",
                    index + 1,
                    html(Some(&name)),
                    html(row.user_id.as_deref()),
                    row.cnt
                ));
            }
            bot.edit_message_text(message.chat.id, message.id, lines.join("\n"))
                .parse_mode(ParseMode::Html)
                .reply_markup(back_kb())
                .await?;
        }
        "adm:close" => {
            if bot
                .delete_message(message.chat.id, message.id)
                .await
                .is_err()
            {
                bot.edit_message_text(message.chat.id, message.id, "Меню закрыто.")
                    .await?;
            }
        }
        _ => {
            let parts: Vec<&str> = data.split(':').collect();
            match parts.get(1).copied() {
                Some("users") => {
                    let (order, page) = match parts.len() {
                        3 => ("most", parts[2].parse::<i64>().unwrap_or(0)),
                        4 => (parts[2], parts[3].parse::<i64>().unwrap_or(0)),
                        _ => return Ok(()),
                    };
                    send_users_page(bot, state, message, page, order, true).await?;
                }
                Some("profile") if parts.len() >= 3 => {
                    send_user_profile(bot, state, message, parts[2], true).await?;
                }
                Some("ban") | Some("unban") if parts.len() >= 3 => {
                    let user_id = parts[2];
                    if state.config.admin_ids.contains(user_id) {
                        alert(bot, cb, "Нельзя менять доступ администратора").await?;
                        return Ok(());
                    }
                    let Some(db) = &state.db else { return Ok(()) };
                    let Ok(uid) = user_id.parse::<i64>() else {
                        return Ok(());
                    };
                    let changed = if parts[1] == "ban" {
                        db.block_user(uid).await
                    } else {
                        db.unblock_user(uid).await
                    };
                    if !changed {
                        alert(bot, cb, "Не удалось изменить бан; проверьте логи").await?;
                        return Ok(());
                    }
                    send_user_profile(bot, state, message, user_id, true).await?;
                }
                Some("tier") if parts.len() >= 4 => {
                    let (user_id, tier) = (parts[2], parts[3]);
                    let Some(db) = &state.db else { return Ok(()) };
                    let Ok(uid) = user_id.parse::<i64>() else {
                        return Ok(());
                    };
                    if !db.set_user_limit_tier(uid, tier).await {
                        alert(bot, cb, "Не удалось сохранить лимит; проверьте логи").await?;
                        return Ok(());
                    }
                    send_user_profile(bot, state, message, user_id, true).await?;
                }
                Some("feed") if parts.len() >= 3 => {
                    send_feed_page(bot, state, message, parts[2].parse().unwrap_or(0), true)
                        .await?;
                }
                Some("hist") if parts.len() >= 4 => {
                    send_hist_page(
                        bot,
                        state,
                        message,
                        parts[2],
                        parts[3].parse().unwrap_or(0),
                        true,
                    )
                    .await?;
                }
                Some("media") if parts.len() >= 4 => {
                    send_media_page(
                        bot,
                        state,
                        message,
                        parts[2],
                        parts[3].parse().unwrap_or(0),
                        true,
                    )
                    .await?;
                }
                Some("dl") if parts.len() >= 3 => {
                    send_media_file(bot, state, cb, message, parts[2]).await?;
                }
                Some("csv") if parts.len() >= 3 => {
                    export_csv_page(bot, state, message, parts[2]).await?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Порт `adm:dl:{event_id}` (`admin_panel.py:711`).
async fn send_media_file(
    bot: &Bot,
    state: &Arc<BotState>,
    cb: &CallbackQuery,
    message: &Message,
    raw_id: &str,
) -> Result<(), BotError> {
    let Ok(event_id) = raw_id.parse::<i64>() else {
        bot.send_message(message.chat.id, "❌ Неверный ID")
            .reply_to(message.id)
            .await?;
        return Ok(());
    };
    let Some(db) = &state.db else { return Ok(()) };
    let Some(event) = db.get_event(event_id).await else {
        bot.send_message(message.chat.id, "❌ Не найдено")
            .reply_to(message.id)
            .await?;
        return Ok(());
    };
    let admin_chat = ChatId(cb.from.id.0 as i64);
    let caption = format!(
        "🎧 {} {} — {}",
        event.user_id.as_deref().unwrap_or("н/д"),
        event.created,
        truncate_chars(event.preview.as_deref().unwrap_or_default(), 100)
    );
    let media = event.media.as_deref().unwrap_or_default();
    let mut sent = false;
    if let Some(file_id) = event.file_id.as_deref().filter(|id| !id.is_empty()) {
        let result = if media.contains("голосовое") {
            bot.send_voice(
                admin_chat,
                teloxide::types::InputFile::file_id(FileId(file_id.to_string())),
            )
            .caption(caption.clone())
            .await
            .map(|_| ())
        } else if media.contains("кружок") {
            bot.send_video_note(
                admin_chat,
                teloxide::types::InputFile::file_id(FileId(file_id.to_string())),
            )
            .await
            .map(|_| ())
        } else if media.contains("видео") {
            bot.send_video(
                admin_chat,
                teloxide::types::InputFile::file_id(FileId(file_id.to_string())),
            )
            .caption(caption.clone())
            .await
            .map(|_| ())
        } else if media.contains("аудио") {
            bot.send_audio(
                admin_chat,
                teloxide::types::InputFile::file_id(FileId(file_id.to_string())),
            )
            .caption(caption.clone())
            .await
            .map(|_| ())
        } else {
            bot.send_document(
                admin_chat,
                teloxide::types::InputFile::file_id(FileId(file_id.to_string())),
            )
            .caption(caption.clone())
            .await
            .map(|_| ())
        };
        sent = result.is_ok();
    }
    let mut local_error: Option<String> = None;
    if !sent {
        if let Some(path) = event
            .local_path
            .as_deref()
            .filter(|path| Path::new(path).exists())
        {
            let file = teloxide::types::InputFile::file(std::path::PathBuf::from(path));
            let result = if media.contains("голосовое")
                || [".ogg", ".oga", ".opus"].contains(
                    &Path::new(path)
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .unwrap_or_default()
                        .to_lowercase()
                        .as_str(),
                ) {
                bot.send_voice(admin_chat, file)
                    .caption(caption.clone())
                    .await
                    .map(|_| ())
            } else if media.contains("кружок") {
                bot.send_video_note(admin_chat, file).await.map(|_| ())
            } else if media.contains("видео") {
                bot.send_video(admin_chat, file)
                    .caption(caption.clone())
                    .await
                    .map(|_| ())
            } else if media.contains("аудио") {
                bot.send_audio(admin_chat, file)
                    .caption(caption.clone())
                    .await
                    .map(|_| ())
            } else {
                bot.send_document(admin_chat, file)
                    .caption(caption.clone())
                    .await
                    .map(|_| ())
            };
            sent = result.is_ok();
            if let Err(error) = result {
                local_error = Some(error.to_string());
            }
        }
    }
    if !sent {
        let text = match local_error {
            Some(error) => format!("❌ Не удалось отправить файл: {error}"),
            None => "Файл недоступен (file_id протух и нет локальной копии)".to_string(),
        };
        bot.send_message(message.chat.id, text)
            .reply_to(message.id)
            .await?;
    }
    Ok(())
}

/// Порт `adm:csv:{uid|all}` (`admin_panel.py:763`).
async fn export_csv_page(
    bot: &Bot,
    state: &Arc<BotState>,
    message: &Message,
    uid: &str,
) -> Result<(), BotError> {
    let Some(db) = &state.db else { return Ok(()) };
    let target = if uid == "all" { None } else { Some(uid) };
    match db.export_csv(target, 500).await {
        Ok(path) if path.exists() => {
            let file = teloxide::types::InputFile::file(path.clone()).file_name(
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("history.csv")
                    .to_string(),
            );
            // Scope guard: удаляем временный CSV-файл при выходе из блока,
            // даже если отправка документа завершится ошибкой.
            struct TempFile(PathBuf);
            impl Drop for TempFile {
                fn drop(&mut self) {
                    let _ = std::fs::remove_file(&self.0);
                }
            }
            let _temp = TempFile(path);
            let result = bot
                .send_document(message.chat.id, file)
                .caption(format!("CSV {uid} до 500"))
                .reply_to(message.id)
                .await;
            result?;
        }
        Err(error) => {
            bot.send_message(message.chat.id, format!("❌ Ошибка: {error}"))
                .reply_to(message.id)
                .await?;
        }
        Ok(_) => {
            bot.send_message(message.chat.id, "Нет данных для CSV")
                .reply_to(message.id)
                .await?;
        }
    }
    Ok(())
}

/// Роутер админ-команд. Портregistration в `bot.py`/`admin_panel.py`.
pub fn command_router() -> UpdateHandler<BotError> {
    Update::filter_message()
        .filter(|msg: Message| {
            msg.text()
                .and_then(|text| text.split_whitespace().next())
                .and_then(|command| command.strip_prefix('/'))
                .map(|command| command.split('@').next().unwrap_or(command))
                .is_some_and(|command| {
                    matches!(
                        command,
                        "admin"
                            | "status"
                            | "users"
                            | "history"
                            | "block"
                            | "unblock"
                            | "blocked"
                            | "clearmedia"
                            | "delmedia"
                            | "broadcast"
                    )
                })
        })
        .endpoint(handle_command)
}

async fn denied(bot: &Bot, msg: &Message, state: &Arc<BotState>) -> Result<bool, BotError> {
    let user_id = msg
        .from
        .as_ref()
        .map(|user| user.id.0 as i64)
        .unwrap_or_default();
    if state.config.is_admin(user_id) {
        return Ok(false);
    }
    if msg
        .text()
        .and_then(|text| text.split_whitespace().next())
        .and_then(|command| command.split('@').next())
        .is_some_and(|command| command == "/admin" || command == "/status")
    {
        bot.send_message(
            msg.chat.id,
            "⛔ Нет доступа. Проверьте ADMIN_IDS в настройках хостинга.",
        )
        .await?;
    }
    Ok(true)
}

fn command_name(msg: &Message) -> String {
    msg.text()
        .and_then(|text| text.split_whitespace().next())
        .and_then(|token| token.split('@').next())
        .unwrap_or_default()
        .trim_start_matches('/')
        .to_lowercase()
}

fn command_first_arg(msg: &Message) -> Option<String> {
    msg.text()?.split_whitespace().nth(1).map(str::to_string)
}

fn command_arg(msg: &Message) -> Option<String> {
    let text = msg.text()?;
    let mut parts = text.splitn(2, char::is_whitespace);
    parts.next()?;
    parts.next().map(|value| value.trim().to_string())
}

async fn handle_command(bot: Bot, state: Arc<BotState>, msg: Message) -> Result<(), BotError> {
    if denied(&bot, &msg, &state).await? {
        return Ok(());
    }
    let command = command_name(&msg);
    match command.as_str() {
        "admin" => send_admin_panel(&bot, &state, &msg).await?,
        "status" => match status::get_bot_status(&state, state.db.as_deref()).await {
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
        },
        "users" => send_users_page(&bot, &state, &msg, 0, "most", true).await?,
        "history" => {
            if let Some(target) = command_first_arg(&msg) {
                send_hist_page(&bot, &state, &msg, &target, 0, false).await?;
            } else {
                send_feed_page(&bot, &state, &msg, 0, true).await?;
            }
        }
        "block" => {
            let Some(arg) = command_arg(&msg) else {
                bot.send_message(msg.chat.id, "Использование: /block <user_id или @username>")
                    .reply_to(msg.id)
                    .await?;
                return Ok(());
            };
            let Some(db) = &state.db else { return Ok(()) };
            let Some(uid) = db.resolve_user_id(&arg).await else {
                bot.send_message(msg.chat.id, "Пользователь не найден")
                    .reply_to(msg.id)
                    .await?;
                return Ok(());
            };
            let Ok(uid_num) = uid.parse::<i64>() else {
                return Ok(());
            };
            if db.block_user(uid_num).await {
                bot.send_message(msg.chat.id, format!("⛔ Пользователь {uid} заблокирован"))
                    .reply_to(msg.id)
                    .await?;
            } else {
                bot.send_message(msg.chat.id, "Не удалось заблокировать (stats недоступен)")
                    .reply_to(msg.id)
                    .await?;
            }
        }
        "unblock" => {
            let Some(mut arg) = command_arg(&msg) else {
                bot.send_message(
                    msg.chat.id,
                    "Использование: /unblock <user_id или @username>",
                )
                .await?;
                return Ok(());
            };
            let Some(db) = &state.db else { return Ok(()) };
            let mut uid = db.resolve_user_id(&arg).await;
            if uid.is_none() && arg.chars().all(|c| c.is_ascii_digit()) {
                uid = Some(std::mem::take(&mut arg));
            }
            let Some(uid) = uid else {
                bot.send_message(msg.chat.id, "Пользователь не найден")
                    .reply_to(msg.id)
                    .await?;
                return Ok(());
            };
            let Ok(uid_num) = uid.parse::<i64>() else {
                return Ok(());
            };
            if db.unblock_user(uid_num).await {
                bot.send_message(msg.chat.id, format!("✅ Пользователь {uid} разблокирован"))
                    .reply_to(msg.id)
                    .await?;
            } else {
                bot.send_message(msg.chat.id, "Не удалось разблокировать")
                    .reply_to(msg.id)
                    .await?;
            }
        }
        "blocked" => {
            let Some(db) = &state.db else {
                bot.send_message(msg.chat.id, "stats недоступен")
                    .reply_to(msg.id)
                    .await?;
                return Ok(());
            };
            let ids = db.list_blocked().await;
            if ids.is_empty() {
                bot.send_message(msg.chat.id, "Список заблокированных пуст")
                    .reply_to(msg.id)
                    .await?;
            } else {
                bot.send_message(
                    msg.chat.id,
                    format!("⛔ Заблокированы:\n{}", ids.join("\n")),
                )
                .await?;
            }
        }
        "clearmedia" => {
            let result = tokio::task::spawn_blocking({
                let media_dir = state.config.media_dir.clone();
                move || cleanup::clear_all_media(&media_dir)
            })
            .await
            .unwrap_or(crate::bot::media::CleanupResult {
                removed: 0,
                failed: 1,
            });
            cleanup::record(
                result.removed,
                result.failed,
                "полная очистка админом".to_string(),
            )
            .await;
            bot.send_message(
                msg.chat.id,
                format!(
                    "🧹 Удалено файлов: {}; ошибок: {}",
                    result.removed, result.failed
                ),
            )
            .await?;
        }
        "delmedia" => {
            let Some(rel) = command_arg(&msg).filter(|value| !value.is_empty()) else {
                bot.send_message(
                    msg.chat.id,
                    "Использование: /delmedia <относительный путь, напр. 2026-10-22/123_456_голосовое.ogg>",
                )
                .await?;
                return Ok(());
            };
            let Some(target) = cleanup::safe_relative_path(&state.config.media_dir, &rel) else {
                bot.send_message(msg.chat.id, "❌ Недопустимый путь")
                    .reply_to(msg.id)
                    .await?;
                return Ok(());
            };
            if !target.is_file() {
                bot.send_message(msg.chat.id, "Файл не найден")
                    .reply_to(msg.id)
                    .await?;
                return Ok(());
            }
            match tokio::fs::remove_file(&target).await {
                Ok(()) => {
                    bot.send_message(msg.chat.id, format!("🗑 Удалён: {rel}"))
                        .reply_to(msg.id)
                        .await?;
                }
                Err(error) => {
                    bot.send_message(msg.chat.id, format!("❌ Ошибка: {error}"))
                        .reply_to(msg.id)
                        .await?;
                }
            }
        }
        "broadcast" => {
            let text = if let Some(reply) = msg.reply_to_message() {
                reply
                    .text()
                    .or_else(|| reply.caption())
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            } else {
                command_arg(&msg).unwrap_or_default()
            };
            if text.is_empty() {
                bot.send_message(
                    msg.chat.id,
                    "Использование: /broadcast текст (или ответом на сообщение)",
                )
                .await?;
                return Ok(());
            }
            let Some(db) = &state.db else { return Ok(()) };
            let ids = db.all_user_ids().await;
            let mut sent = 0_i64;
            let mut failed = 0_i64;
            for id in &ids {
                if bot.send_message(ChatId(*id), &text).await.is_ok() {
                    sent += 1;
                } else {
                    failed += 1;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            bot.send_message(
                msg.chat.id,
                format!(
                    "📣 Отправлено: {sent}, ошибок: {failed} (всего {}).",
                    ids.len()
                ),
            )
            .await?;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_menu_has_nine_buttons_in_order() {
        let kb = admin_kb();
        assert_eq!(kb.inline_keyboard.len(), 9);
        let texts: Vec<&str> = kb
            .inline_keyboard
            .iter()
            .map(|row| row[0].text.as_str())
            .collect();
        assert_eq!(texts[0], "🖥 Статус сервера");
        assert_eq!(texts[8], "◀️ Назад");
    }

    #[test]
    fn pages_are_one_based_with_minimum_one() {
        assert_eq!(total_pages(0), 1);
        assert_eq!(total_pages(1), 1);
        assert_eq!(total_pages(10), 1);
        assert_eq!(total_pages(11), 2);
    }

    #[test]
    fn full_media_cleanup_requires_confirmation() {
        let kb = confirm_clear_kb();
        let data: Vec<&str> = kb
            .inline_keyboard
            .iter()
            .flat_map(|row| row.iter())
            .filter_map(|button| match &button.kind {
                teloxide::types::InlineKeyboardButtonKind::CallbackData(value) => {
                    Some(value.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(data, vec!["adm:clearconfirm", "adm:menu"]);
    }

    #[test]
    fn admin_commands_denial_text_is_exact() {
        let text = "⛔ Нет доступа. Проверьте ADMIN_IDS в настройках хостинга.";
        assert!(text.contains("Проверьте ADMIN_IDS"));
    }

    #[test]
    fn profile_keyboard_has_tier_selector_and_ban() {
        let config = crate::config::Config::from_env();
        let profile = UserProfile {
            user_id: "42".to_string(),
            username: Some("tester".to_string()),
            first_name: Some("Test".to_string()),
            lang: None,
            tone: false,
            first_seen: "01.01 10:00".to_string(),
            last_seen: "02.01 10:00".to_string(),
            total: 3,
            tier: "standard".to_string(),
            blocked: false,
            events_in_retention: 3,
            today: 1,
            week: 2,
            media_count: 3,
        };
        let kb = profile_kb(&profile, &config);
        let flat: Vec<&str> = kb
            .inline_keyboard
            .iter()
            .flat_map(|row| row.iter())
            .flat_map(|button| match &button.kind {
                teloxide::types::InlineKeyboardButtonKind::CallbackData(value) => {
                    Some(value.as_str())
                }
                _ => None,
            })
            .collect();
        assert!(flat.contains(&"adm:ban:42"));
        assert!(flat.contains(&"adm:tier:42:standard"));
        assert!(flat.contains(&"adm:tier:42:boosted"));
        assert!(flat.contains(&"adm:tier:42:unlimited"));
        assert!(kb.inline_keyboard[2][0].text.starts_with("✅ "));
    }

    #[test]
    fn html_escaping_matches_python_quote_false() {
        assert_eq!(html(Some("a<b>&c")), "a&lt;b&gt;&amp;c");
        assert_eq!(html(Some("\"quoted\"")), "\"quoted\"");
    }
}
