use std::num::NonZeroUsize;
use std::sync::Mutex;

use lru::LruCache;

const MAX_CHAT_CACHE: usize = 500;
const MAX_MEDIA_TEXT_CACHE: usize = 1000;
const MAX_MSG_CACHE: usize = 1000;

/// Тип входящего медиа. Строковые значения совпадают с Python-версией —
/// они попадают в БД (`media_type`) и в имя файла на диске.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaType {
    Voice,
    VideoNote,
    Video,
    Audio,
    Document,
}

impl MediaType {
    /// Порт `bot.py:1339-1367` — описание типа для логов, БД и имён файлов.
    pub fn as_str(self) -> &'static str {
        match self {
            MediaType::Voice => "голосовое",
            MediaType::VideoNote => "кружок",
            MediaType::Video => "видео",
            MediaType::Audio => "аудио",
            MediaType::Document => "файл",
        }
    }

    /// Расширение сохраняемого файла. Порт `bot.py:263-269`.
    pub fn extension(self) -> &'static str {
        match self {
            MediaType::Voice => "ogg",
            MediaType::VideoNote => "mp4",
            MediaType::Video => "mp4",
            MediaType::Audio => "mp3",
            MediaType::Document => "ogg",
        }
    }
}

/// Ссылка на последнее медиа в чате. В Python в кэш клался весь объект
/// `Message`; здесь хранится только необходимое для повторной транскрибации.
#[derive(Debug, Clone)]
pub struct MediaRef {
    pub file_id: String,
    pub file_size: Option<i64>,
    pub file_name: String,
    pub media_type: MediaType,
    pub message_id: i64,
    pub chat_id: i64,
    pub user_id: i64,
}

/// Параметры обновления кэшей — зеркало `_cache_text` (`bot.py:217`).
#[derive(Debug, Clone)]
pub struct CacheUpdate<'a> {
    pub chat_id: i64,
    pub media_msg_id: Option<i64>,
    pub text: &'a str,
    pub msg_id: Option<i64>,
    pub file_id: Option<&'a str>,
    pub lang: Option<&'a str>,
    pub author_id: Option<i64>,
}

impl<'a> CacheUpdate<'a> {
    pub fn new(chat_id: i64, text: &'a str) -> Self {
        CacheUpdate {
            chat_id,
            media_msg_id: None,
            text,
            msg_id: None,
            file_id: None,
            lang: None,
            author_id: None,
        }
    }

    pub fn media_msg_id(mut self, value: i64) -> Self {
        self.media_msg_id = Some(value);
        self
    }

    pub fn msg_id(mut self, value: i64) -> Self {
        self.msg_id = Some(value);
        self
    }

    pub fn file_id(mut self, value: &'a str) -> Self {
        self.file_id = Some(value);
        self
    }

    pub fn lang(mut self, value: &'a str) -> Self {
        self.lang = Some(value);
        self
    }

    pub fn author_id(mut self, value: i64) -> Self {
        self.author_id = Some(value);
        self
    }
}

#[derive(Debug)]
struct Inner {
    media_by_chat: LruCache<i64, MediaRef>,
    text_by_chat: LruCache<i64, String>,
    text_by_media_id: LruCache<i64, String>,
    text_by_msg_id: LruCache<i64, String>,
    file_by_msg_id: LruCache<i64, String>,
    lang_by_msg_id: LruCache<i64, String>,
    author_by_msg_id: LruCache<i64, i64>,
}

impl Inner {
    fn new(chat: usize, media_text: usize, msg: usize) -> Self {
        let chat = NonZeroUsize::new(chat).expect("non-zero cache size");
        let media_text = NonZeroUsize::new(media_text).expect("non-zero cache size");
        let msg = NonZeroUsize::new(msg).expect("non-zero cache size");
        Inner {
            media_by_chat: LruCache::new(chat),
            text_by_chat: LruCache::new(chat),
            text_by_media_id: LruCache::new(media_text),
            text_by_msg_id: LruCache::new(msg),
            file_by_msg_id: LruCache::new(msg),
            lang_by_msg_id: LruCache::new(msg),
            author_by_msg_id: LruCache::new(msg),
        }
    }
}

/// Кэши последнего медиа/текста в чате и последнего результата бота.
/// Порт `bot.py:134-183` и `_cache_text` (`bot.py:217`).
#[derive(Debug)]
pub struct CacheStore {
    inner: Mutex<Inner>,
}

impl Default for CacheStore {
    fn default() -> Self {
        Self::new()
    }
}

impl CacheStore {
    pub fn new() -> Self {
        CacheStore::with_capacities(MAX_CHAT_CACHE, MAX_MEDIA_TEXT_CACHE, MAX_MSG_CACHE)
    }

    /// Конструктор с явными ёмкостями — используется в тестах.
    pub fn with_capacities(chat: usize, media_text: usize, msg: usize) -> Self {
        CacheStore {
            inner: Mutex::new(Inner::new(chat, media_text, msg)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("cache lock poisoned")
    }

    /// Порт `bot.py:217` — `_cache_text`.
    pub fn cache_text(&self, update: CacheUpdate<'_>) {
        let clean = update.text.trim().to_string();
        let mut inner = self.lock();

        inner.text_by_chat.put(update.chat_id, clean.clone());

        if let Some(media_msg_id) = update.media_msg_id {
            inner.text_by_media_id.put(media_msg_id, clean.clone());
        }

        if let Some(msg_id) = update.msg_id {
            inner.text_by_msg_id.put(msg_id, clean.clone());
            if let Some(file_id) = update.file_id {
                inner.file_by_msg_id.put(msg_id, file_id.to_string());
            }
            if let Some(lang) = update.lang {
                inner.lang_by_msg_id.put(msg_id, lang.to_string());
            }
            if let Some(author_id) = update.author_id {
                inner.author_by_msg_id.put(msg_id, author_id);
            }
        }
    }

    pub fn set_last_media(&self, chat_id: i64, media: MediaRef) {
        self.lock().media_by_chat.put(chat_id, media);
    }

    pub fn last_media(&self, chat_id: i64) -> Option<MediaRef> {
        self.lock().media_by_chat.get(&chat_id).cloned()
    }

    pub fn text_by_chat(&self, chat_id: i64) -> Option<String> {
        self.lock().text_by_chat.get(&chat_id).cloned()
    }

    pub fn text_by_media_id(&self, media_msg_id: i64) -> Option<String> {
        self.lock().text_by_media_id.get(&media_msg_id).cloned()
    }

    pub fn text_by_msg_id(&self, msg_id: i64) -> Option<String> {
        self.lock().text_by_msg_id.get(&msg_id).cloned()
    }

    pub fn file_by_msg_id(&self, msg_id: i64) -> Option<String> {
        self.lock().file_by_msg_id.get(&msg_id).cloned()
    }

    pub fn lang_by_msg_id(&self, msg_id: i64) -> Option<String> {
        self.lock().lang_by_msg_id.get(&msg_id).cloned()
    }

    /// Автор сообщения бота — используется для защиты `act:*` кнопок от IDOR.
    pub fn author_by_msg_id(&self, msg_id: i64) -> Option<i64> {
        self.lock().author_by_msg_id.get(&msg_id).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_evicts_least_recently_used() {
        let store = CacheStore::with_capacities(2, 2, 2);
        store.cache_text(CacheUpdate::new(1, "a").msg_id(1));
        store.cache_text(CacheUpdate::new(2, "b").msg_id(2));

        // touch 1 — он становится самым свежим
        assert_eq!(store.text_by_msg_id(1).as_deref(), Some("a"));

        store.cache_text(CacheUpdate::new(3, "c").msg_id(3));

        assert!(store.text_by_msg_id(2).is_none());
        assert!(store.text_by_msg_id(1).is_some());
        assert!(store.text_by_msg_id(3).is_some());
    }

    #[test]
    fn cache_text_stores_all_indexes() {
        let store = CacheStore::new();
        store.cache_text(
            CacheUpdate::new(10, "  transcript  ")
                .media_msg_id(100)
                .msg_id(500)
                .file_id("file-id")
                .lang("ru")
                .author_id(777),
        );

        assert_eq!(store.text_by_chat(10).as_deref(), Some("transcript"));
        assert_eq!(store.text_by_media_id(100).as_deref(), Some("transcript"));
        assert_eq!(store.text_by_msg_id(500).as_deref(), Some("transcript"));
        assert_eq!(store.file_by_msg_id(500).as_deref(), Some("file-id"));
        assert_eq!(store.lang_by_msg_id(500).as_deref(), Some("ru"));
        assert_eq!(store.author_by_msg_id(500), Some(777));
    }

    #[test]
    fn cache_text_skips_none_fields() {
        let store = CacheStore::new();
        store.cache_text(CacheUpdate::new(1, "text").msg_id(2));
        assert!(store.file_by_msg_id(2).is_none());
        assert!(store.lang_by_msg_id(2).is_none());
        assert!(store.author_by_msg_id(2).is_none());
    }

    #[test]
    fn last_media_is_stored_per_chat() {
        let store = CacheStore::new();
        let media = MediaRef {
            file_id: "abc".to_string(),
            file_size: Some(123),
            file_name: "voice.ogg".to_string(),
            media_type: MediaType::Voice,
            message_id: 9,
            chat_id: 4,
            user_id: 4,
        };
        store.set_last_media(4, media);
        assert_eq!(store.last_media(4).unwrap().file_id, "abc");
        assert!(store.last_media(5).is_none());
    }

    #[test]
    fn media_type_strings_match_python() {
        assert_eq!(MediaType::Voice.as_str(), "голосовое");
        assert_eq!(MediaType::VideoNote.as_str(), "кружок");
        assert_eq!(MediaType::Video.as_str(), "видео");
        assert_eq!(MediaType::Audio.as_str(), "аудио");
        assert_eq!(MediaType::Document.as_str(), "файл");

        assert_eq!(MediaType::Voice.extension(), "ogg");
        assert_eq!(MediaType::VideoNote.extension(), "mp4");
        assert_eq!(MediaType::Video.extension(), "mp4");
        assert_eq!(MediaType::Audio.extension(), "mp3");
        assert_eq!(MediaType::Document.extension(), "ogg");
    }
}
