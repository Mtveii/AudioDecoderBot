use crate::config::Config;
use crate::prefs::Prefs;

/// Приветствие. Порт `START_TEXT` (`bot.py:49`).
pub const START_TEXT: &str = concat!(
    "👋 Привет! Я превращаю голосовые, кружки и видео в текст.\n\n",
    "Просто пришли:\n",
    "• 🎤 голосовое сообщение\n",
    "• 🔵 кружок (video_note)\n",
    "• 🎬 видео / аудио / файл (mp3, m4a, wav, ogg)\n\n",
    "Я сразу верну текст. Без команд.\n\n",
    "🌍 Язык: по умолчанию авто. Напиши /ru, /en, /de — сразу перерасшифрует последнее ГС.\n",
    "🎭 Интонация: /ton — перерасшифрует с интонацией на 1 сообщение.\n",
    "✅ Проверка: /check — перепроверит логичность, маты оставлю.\n",
    "📌 Пересказ: /summary — кратко 3-5 предл. для длинных.\n\n",
    "Подробнее: /help  •  /about — GitHub  •  /donate — поддержать любой суммой ⭐"
);

/// Текст донат-меню. Порт `DONATE_MENU_TEXT` (`bot.py:347`).
pub const DONATE_MENU_TEXT: &str = concat!(
    "⭐ <b>Поддержать бота</b>\n\n",
    "Бот бесплатный. Если он экономит тебе время — можешь отправить ",
    "<b>любую сумму</b> звёздами Telegram.\n\n",
    "Выбери сумму ниже или нажми «Своя сумма» — сколько хочешь, столько и отправь. ",
    "Спасибо! 🙏"
);

/// Текст rate limit. Порт `RATE_LIMIT_TEXT` (`bot.py:405`).
pub const RATE_LIMIT_TEXT: &str = concat!(
    "⏳ Слишком часто, подожди 1 мин (лимит {limit}/мин)\n\n",
    "Если бот полезен — можно поддержать любой суммой: /donate ⭐"
);

/// Текст суточной вехи. Порт `DAILY_LIMIT_TEXT` (`bot.py:410`).
pub const DAILY_LIMIT_TEXT: &str =
    "—\nЕсли бот полезен — можно поддержать любой суммой: /donate ⭐";

/// Ответ callback'а при превышении rate limit. Порт `bot.py:448`.
pub const RATE_LIMIT_CALLBACK_TEXT: &str = "⏳ Слишком часто, подожди 1 мин";

/// Ответ пользователю, если он заблокирован. Порт `bot.py:431`.
pub const BLOCKED_TEXT: &str = "⛔ Вы заблокированы";

/// Неизвестная команда. Порт `bot.py:1718`.
pub const UNKNOWN_COMMAND_TEXT: &str = "Неизвестная команда. Попробуй /help, /ru, /ton, /check";

/// Подсказка для обычного текста. Порт `bot.py:1721`.
pub const SEND_MEDIA_HINT_TEXT: &str =
    "Пришли голосовое, кружок или видео — я превращу его в текст 🎤";

/// Порт `get_help_text` (`bot.py:63`).
pub fn help_text(config: &Config, prefs: &Prefs, user_id: Option<i64>) -> String {
    let mode = config.effective_mode();
    let mode_name = match mode {
        "groq" => "Groq (быстро, бесплатно)",
        "api" => "OpenAI API",
        "local" => "локальная модель",
        other => other,
    };
    let lang_code = user_id.and_then(|id| prefs.get_user_lang(id));
    let lang_disp = crate::prefs::lang_display(lang_code.as_deref());

    format!(
        "ℹ️ Как пользоваться:\n\
         1. Пришли голосовое, кружок или видео как обычно\n\
         2. Подожди 2-5 сек — я пришлю текст\n\n\
         Лимиты: файл до 20МБ, длительность до ~10-15 мин оптимально.\n\
         Текущий STT режим: `{mode}` ({mode_name})\n\
         Твой язык: `{lang_disp}`\n\n\
         Команды:\n\
         • /start — приветствие\n\
         • /help — эта справка\n\
         • /about — о проекте, GitHub, донаты\n\
         • /ru /en /de /fr /es /ja /zh ... — любой язык (99 шт.), сразу перерасшифрует последнее ГС или то, на которое ответил\n\
         • /auto — сбросить в авто + перерасшифровать\n\
         • /ton — перерасшифрует с интонацией на 1 сообщение (ответь на ГС или просто /ton для последнего)\n\
         • /check — перепроверить логичность (маты сохраню, только после) — тот же принцип: ответом на своё ГС/ВС или на сообщение бота, иначе последнее\n\
         • /summary — краткий пересказ (от 1 мин)\n\
         • /donate — поддержать бота любой суммой ⭐\n\n\
         —\nБесплатно, открыто: /about — GitHub, /donate — если захочешь поддержать ⭐"
    )
}

/// Порт `cmd_about` (`bot.py:769`).
pub fn about_text(config: &Config) -> String {
    format!(
        "🤖 <b>AudioDecoderBot</b> — превращает голосовые, кружки и видео в текст.\n\n\
         🔧 <b>Технологии:</b>\n\
         • STT: Groq Whisper; локальный fallback можно включить отдельно\n\
         • Постобработка: Groq Chat; платные/внешние fallback-провайдеры выключены по умолчанию\n\
         • 99 языков Whisper, автоопределение\n\n\
         ✨ <b>Функции:</b>\n\
         • /ru /en /de... — язык на 1 сообщение (реплей или последнее)\n\
         • /ton — интонация [спокойный] [радостный] [сарказм]...\n\
         • /check — правка логики, маты оставляю\n\
         • /summary — краткий пересказ 3-5 предл. (от 1 мин)\n\
         • Кнопки под каждым результатом — без ввода команд\n\n\
         📁 Медиа хранятся до {} дней, история — до {} дней, кэш транскрипций — до {} дней.\n\
         Если проект полезен — можно поддержать разработку ⭐ (полностью добровольно, любая сумма)",
        config.media_retention_days, config.event_retention_days, config.cache_retention_days
    )
}

/// Сообщение о слишком большом файле. Порт `bot.py:1372`.
pub fn file_too_large(size_mb: f64, limit_mb: i64) -> String {
    format!("❌ Файл слишком большой ({size_mb:.1}MB). Лимит {limit_mb}MB")
}

/// Сообщение о слишком длинном аудио. Порт `bot.py:1420`.
pub fn audio_too_long(limit_mins: i64) -> String {
    format!("❌ Слишком длинное аудио (>{limit_mins} мин). Пришлите короче")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_text_contains_limit_placeholder() {
        let text = RATE_LIMIT_TEXT.replace("{limit}", "10");
        assert!(text.contains("лимит 10/мин"));
        assert!(text.contains("/donate ⭐"));
    }

    #[test]
    fn start_text_is_unchanged() {
        assert!(START_TEXT.starts_with("👋 Привет! Я превращаю голосовые"));
        assert!(START_TEXT.ends_with("поддержать любой суммой ⭐"));
    }

    #[test]
    fn donate_menu_text_contains_stars_mention() {
        assert!(DONATE_MENU_TEXT.contains("⭐ <b>Поддержать бота</b>"));
        assert!(DONATE_MENU_TEXT.contains("Спасибо! 🙏"));
    }
}
