use teloxide::types::{InlineKeyboardButton, InlineKeyboardMarkup};

/// Разбирает URL для inline-кнопки. Некорректный URL → `None`.
fn parse_url(raw: &str) -> Option<reqwest::Url> {
    reqwest::Url::parse(raw).ok()
}

use crate::ai::prompts;

/// Клавиатура под результатом. Порт `_result_kb` (`bot.py:927`).
pub fn result_kb(msg_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new([
        vec![
            InlineKeyboardButton::callback("🎭 Тон", format!("act:ton:{msg_id}")),
            InlineKeyboardButton::callback("✅ Check", format!("act:check:{msg_id}")),
        ],
        vec![
            InlineKeyboardButton::callback("📝 Summary", format!("act:sum:{msg_id}")),
            InlineKeyboardButton::callback("💬 Подготовить ответ", format!("act:reply:{msg_id}")),
        ],
    ])
}

/// Клавиатура выбора стиля ответа. Порт `_reply_tone_kb` (`bot.py:1020`).
pub fn reply_tone_kb(msg_id: i64, selected: Option<&str>) -> InlineKeyboardMarkup {
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    let items = prompts::REPLY_TONE_LABELS;
    for chunk in items.chunks(2) {
        let row = chunk
            .iter()
            .map(|(slug, label)| {
                let prefix = if Some(*slug) == selected { "✓ " } else { "" };
                InlineKeyboardButton::callback(
                    format!("{prefix}{label}"),
                    format!("act:rtone:{msg_id}:{slug}"),
                )
            })
            .collect();
        rows.push(row);
    }
    InlineKeyboardMarkup::new(rows)
}

/// Клавиатура доната с кнопкой Stars. Порт `_build_donate_kb` (`bot.py:390`).
pub fn donate_kb(monobank_url: &str, card_number: &str) -> InlineKeyboardMarkup {
    let mut rows = vec![vec![InlineKeyboardButton::callback(
        "⭐ Поддержать (любая сумма)",
        "donate:menu",
    )]];
    if let Some(url) = parse_url(monobank_url) {
        rows.push(vec![InlineKeyboardButton::url("☕ Monobank", url)]);
    }
    if !card_number.is_empty() {
        rows.push(vec![InlineKeyboardButton::callback(
            "💳 Показать номер карты",
            "donate:show_card",
        )]);
    }
    InlineKeyboardMarkup::new(rows)
}

/// Клавиатура донат-меню. Порт `_build_donate_menu_kb` (`bot.py:355`).
pub fn donate_menu_kb(
    stars_presets: &[i64],
    monobank_url: &str,
    card_number: &str,
) -> InlineKeyboardMarkup {
    let mut rows: Vec<Vec<InlineKeyboardButton>> = Vec::new();
    let presets: Vec<i64> = stars_presets.iter().copied().take(6).collect();
    for chunk in presets.chunks(3) {
        rows.push(
            chunk
                .iter()
                .map(|stars| {
                    InlineKeyboardButton::callback(
                        format!("⭐ {stars}"),
                        format!("donate:stars:{stars}"),
                    )
                })
                .collect(),
        );
    }
    rows.push(vec![InlineKeyboardButton::callback(
        "✍️ Своя сумма",
        "donate:custom",
    )]);
    if let Some(url) = parse_url(monobank_url) {
        rows.push(vec![InlineKeyboardButton::url("☕ Monobank (карта)", url)]);
    }
    if !card_number.is_empty() {
        rows.push(vec![InlineKeyboardButton::callback(
            "💳 Номер карты",
            "donate:show_card",
        )]);
    }
    rows.push(vec![InlineKeyboardButton::callback(
        "⬅️ Закрыть",
        "donate:close",
    )]);
    InlineKeyboardMarkup::new(rows)
}

/// Клавиатура со ссылкой на соседнего бота. Порт `_sibling_kb` (`bot.py:710`).
pub fn sibling_kb(username: &str, label: &str) -> Option<InlineKeyboardMarkup> {
    if username.is_empty() {
        return None;
    }
    let text = if label.is_empty() { username } else { label };
    let url = reqwest::Url::parse(&format!("https://t.me/{username}"))
        .unwrap_or_else(|_| reqwest::Url::parse("https://t.me/").expect("static URL"));
    Some(InlineKeyboardMarkup::new([vec![
        InlineKeyboardButton::url(format!("🔗 {text}"), url),
    ]]))
}

/// Клавиатура команды `/about`. Порт `cmd_about` (`bot.py:769`).
pub fn about_kb(monobank_url: &str, sibling: Option<InlineKeyboardMarkup>) -> InlineKeyboardMarkup {
    let mut first_row = vec![InlineKeyboardButton::url(
        "📦 GitHub",
        reqwest::Url::parse("https://github.com/Mtveii/AudioDecoderBot")
            .expect("static GitHub URL"),
    )];
    first_row.push(InlineKeyboardButton::callback(
        "⭐ Поддержать",
        "donate:menu",
    ));
    if let Some(url) = parse_url(monobank_url) {
        first_row.push(InlineKeyboardButton::url("☕ Monobank", url));
    }

    let mut rows = vec![first_row];
    if let Some(sibling) = sibling {
        if let Some(row) = sibling.inline_keyboard.into_iter().next() {
            rows.push(row);
        }
    }
    InlineKeyboardMarkup::new(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn callback_data(kb: &InlineKeyboardMarkup) -> Vec<String> {
        kb.inline_keyboard
            .iter()
            .flat_map(|row| row.iter())
            .filter_map(|button| match &button.kind {
                teloxide::types::InlineKeyboardButtonKind::CallbackData(data) => Some(data.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn result_keyboard_matches_python_callback_data() {
        let kb = result_kb(789);
        assert_eq!(
            callback_data(&kb),
            vec![
                "act:ton:789",
                "act:check:789",
                "act:sum:789",
                "act:reply:789"
            ]
        );
    }

    #[test]
    fn reply_tone_keyboard_has_four_styles() {
        let kb = reply_tone_kb(1, Some("friendly"));
        let data = callback_data(&kb);
        assert_eq!(
            data,
            vec![
                "act:rtone:1:business",
                "act:rtone:1:friendly",
                "act:rtone:1:humorous",
                "act:rtone:1:neutral"
            ]
        );
        let texts: Vec<&str> = kb
            .inline_keyboard
            .iter()
            .flat_map(|row| row.iter())
            .map(|button| button.text.as_str())
            .collect();
        assert!(texts.iter().any(|text| text.starts_with("✓ ")));
    }

    #[test]
    fn donate_keyboard_hides_missing_card() {
        let kb = donate_kb("", "");
        assert_eq!(callback_data(&kb), vec!["donate:menu"]);
    }

    #[test]
    fn donate_menu_keyboard_has_presets_and_close() {
        let kb = donate_menu_kb(&[25, 50, 100], "https://mono", "1234");
        let data = callback_data(&kb);
        assert!(data.contains(&"donate:stars:25".to_string()));
        assert!(data.contains(&"donate:custom".to_string()));
        assert!(data.contains(&"donate:show_card".to_string()));
        assert!(data.contains(&"donate:close".to_string()));
    }

    #[test]
    fn sibling_keyboard_is_absent_without_username() {
        assert!(sibling_kb("", "label").is_none());
        assert!(sibling_kb("TextFixerBot", "TextFixerBot — исправление текста").is_some());
    }
}
