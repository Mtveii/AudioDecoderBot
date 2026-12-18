use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Языки, поддерживаемые Whisper (100 кодов; в Python это `set` из 100 элементов).
/// Порт `prefs.py:17-27`. Порядок отсортирован для детерминизма.
pub const WHISPER_LANGS: [&str; 100] = [
    "af", "am", "ar", "as", "az", "ba", "be", "bg", "bn", "bo", "br", "bs", "ca", "cs", "cy", "da",
    "de", "el", "en", "es", "et", "eu", "fa", "fi", "fo", "fr", "gl", "gu", "ha", "haw", "he",
    "hi", "hr", "ht", "hu", "hy", "id", "is", "it", "ja", "jw", "ka", "kk", "km", "kn", "ko", "la",
    "lb", "ln", "lo", "lt", "lv", "mg", "mi", "mk", "ml", "mn", "mr", "ms", "mt", "my", "ne", "nl",
    "nn", "no", "oc", "pa", "pl", "ps", "pt", "ro", "ru", "sa", "sd", "si", "sk", "sl", "sn", "so",
    "sq", "sr", "su", "sv", "sw", "ta", "te", "tg", "th", "tk", "tl", "tr", "tt", "uk", "ur", "uz",
    "vi", "yi", "yo", "yue", "zh",
];

/// Человекочитаемые названия языков для `/help`.
/// Порт `prefs.py:30-36`.
pub const LANG_NAMES: [(&str, &str); 40] = [
    ("ru", "русский"),
    ("en", "английский"),
    ("uk", "українська"),
    ("be", "беларуская"),
    ("kk", "қазақша"),
    ("uz", "oʻzbek"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("es", "Español"),
    ("it", "Italiano"),
    ("pl", "Polski"),
    ("tr", "Türkçe"),
    ("ar", "العربية"),
    ("he", "עברית"),
    ("hi", "हिन्दी"),
    ("ja", "日本語"),
    ("zh", "中文"),
    ("ko", "한국어"),
    ("pt", "Português"),
    ("nl", "Nederlands"),
    ("sv", "Svenska"),
    ("no", "Norsk"),
    ("fi", "Suomi"),
    ("cs", "Čeština"),
    ("sk", "Slovenčina"),
    ("ro", "Română"),
    ("bg", "Български"),
    ("sr", "Српски"),
    ("hr", "Hrvatski"),
    ("hu", "Magyar"),
    ("el", "Ελληνικά"),
    ("th", "ไทย"),
    ("vi", "Tiếng Việt"),
    ("id", "Indonesia"),
    ("ms", "Melayu"),
    ("fa", "فارسی"),
    ("ka", "ქართული"),
    ("hy", "Հայերեն"),
    ("az", "Azərbaycan"),
    ("yue", "粵語"),
];

/// Зарезервированные команды, которые не должны трактоваться как код языка.
/// Порт `prefs.py:56`.
pub const RESERVED_CODES: [&str; 7] = ["ton", "check", "auto", "start", "help", "lang", "about"];

#[derive(Debug, Error)]
pub enum PrefsError {
    #[error("Неизвестный язык '{0}'")]
    UnknownLanguage(String),
    #[error("не удалось прочитать/сохранить настройки: {0}")]
    Io(#[from] std::io::Error),
    #[error("не удалось разобрать настройки: {0}")]
    Parse(#[from] serde_json::Error),
}

/// Содержимое файла `user_prefs.json`. Формат совпадает с Python-версией,
/// поэтому файл переносится без конвертации.
#[derive(Debug, Default, Serialize, Deserialize)]
struct PrefsFile {
    #[serde(default)]
    langs: HashMap<String, String>,
    #[serde(default)]
    tones: HashMap<String, bool>,
}

/// Per-user настройки: язык и переключатель интонации.
/// Порт `prefs.py`.
#[derive(Debug)]
pub struct Prefs {
    path: PathBuf,
    user_lang: RwLock<HashMap<String, String>>,
    user_tone: RwLock<HashMap<String, bool>>,
}

impl Prefs {
    pub fn new(path: PathBuf) -> Self {
        Prefs {
            path,
            user_lang: RwLock::new(HashMap::new()),
            user_tone: RwLock::new(HashMap::new()),
        }
    }

    /// Загружает настройки из файла. Повреждённый файл не роняет бота —
    /// как в Python (`prefs.py:68-76` ловит исключение и логирует warning).
    pub fn load(&self) -> Result<usize, PrefsError> {
        if !self.path.exists() {
            return Ok(0);
        }
        let raw = fs::read_to_string(&self.path)?;
        let data: PrefsFile = match serde_json::from_str(&raw) {
            Ok(data) => data,
            Err(err) => {
                tracing::warn!(error = %err, "prefs load failed");
                return Ok(0);
            }
        };

        let mut langs = self.user_lang.write().expect("prefs lock poisoned");
        let mut tones = self.user_tone.write().expect("prefs lock poisoned");
        for (key, value) in data.langs {
            let normalized = value.to_lowercase();
            if is_valid_lang(&normalized) {
                langs.insert(key, normalized);
            }
        }
        for (key, value) in data.tones {
            tones.insert(key, value);
        }
        let loaded = (langs.len(), tones.len());
        tracing::info!(
            langs = loaded.0,
            tones = loaded.1,
            path = %self.path.display(),
            "prefs loaded"
        );
        Ok(loaded.0)
    }

    fn save(&self) -> Result<(), PrefsError> {
        let langs = self.user_lang.read().expect("prefs lock poisoned");
        let tones = self.user_tone.read().expect("prefs lock poisoned");
        let data = PrefsFile {
            langs: langs.clone(),
            tones: tones.clone(),
        };
        let serialized = serde_json::to_string_pretty(&data)?;

        // Атомарная запись: .tmp + rename — порт `prefs.py:79-88`.
        let tmp_path = self.path.with_extension("tmp");
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(&tmp_path, serialized)?;
        fs::rename(&tmp_path, &self.path)?;
        Ok(())
    }

    pub fn get_user_lang(&self, user_id: i64) -> Option<String> {
        self.user_lang
            .read()
            .expect("prefs lock poisoned")
            .get(&user_id.to_string())
            .cloned()
    }

    /// `None` или `"auto"` — сбрасывает язык в автоопределение.
    pub fn set_user_lang(&self, user_id: i64, lang: Option<&str>) -> Result<(), PrefsError> {
        {
            let mut langs = self.user_lang.write().expect("prefs lock poisoned");
            let key = user_id.to_string();
            match lang {
                None => {
                    langs.remove(&key);
                }
                Some(code) => {
                    let normalized = code.trim().to_lowercase();
                    if normalized == "auto" {
                        langs.remove(&key);
                    } else if !is_valid_lang(&normalized) {
                        return Err(PrefsError::UnknownLanguage(code.to_string()));
                    } else {
                        langs.insert(key, normalized);
                    }
                }
            }
        }
        self.save()
    }

    pub fn get_tone_enabled(&self, user_id: i64) -> bool {
        self.user_tone
            .read()
            .expect("prefs lock poisoned")
            .get(&user_id.to_string())
            .copied()
            .unwrap_or(false)
    }

    pub fn set_tone_enabled(&self, user_id: i64, enabled: bool) -> Result<(), PrefsError> {
        self.user_tone
            .write()
            .expect("prefs lock poisoned")
            .insert(user_id.to_string(), enabled);
        self.save()
    }

    pub fn toggle_tone(&self, user_id: i64) -> Result<bool, PrefsError> {
        let new_value = {
            let mut tones = self.user_tone.write().expect("prefs lock poisoned");
            let key = user_id.to_string();
            let new_value = !tones.get(&key).copied().unwrap_or(false);
            tones.insert(key, new_value);
            new_value
        };
        self.save()?;
        Ok(new_value)
    }

    pub fn langs_count(&self) -> usize {
        self.user_lang.read().expect("prefs lock poisoned").len()
    }

    pub fn tones_count(&self) -> usize {
        self.user_tone
            .read()
            .expect("prefs lock poisoned")
            .values()
            .filter(|enabled| **enabled)
            .count()
    }
}

/// Порт `prefs.py:120`.
pub fn is_valid_lang(code: &str) -> bool {
    let normalized = code.to_lowercase();
    WHISPER_LANGS.contains(&normalized.as_str())
}

/// Порт `prefs.py:123`.
pub fn lang_display(code: Option<&str>) -> String {
    match code {
        None => "авто (автоопределение)".to_string(),
        Some(code) => match LANG_NAMES.iter().find(|(lang, _)| *lang == code) {
            Some((_, name)) => format!("{name} ({code})"),
            None => format!("{code} ({code})"),
        },
    }
}

/// Множество поддерживаемых языков для быстрых проверок.
pub fn supported_langs() -> HashSet<&'static str> {
    WHISPER_LANGS.iter().copied().collect()
}

/// Утилита для тестов и миграций: путь к файлу настроек по умолчанию.
pub fn default_path(base: &Path) -> PathBuf {
    base.join("user_prefs.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn prefs(dir: &TempDir) -> Prefs {
        Prefs::new(dir.path().join("user_prefs.json"))
    }

    #[test]
    fn whisper_langs_has_100_unique_entries() {
        assert_eq!(WHISPER_LANGS.len(), 100);
        let unique: HashSet<&str> = WHISPER_LANGS.iter().copied().collect();
        assert_eq!(unique.len(), 100);
        assert!(is_valid_lang("RU"));
        assert!(is_valid_lang("ru"));
        assert!(!is_valid_lang("xx"));
    }

    #[test]
    fn reserved_codes_contain_known_commands() {
        for code in ["ton", "check", "auto", "start", "help", "lang", "about"] {
            assert!(RESERVED_CODES.contains(&code));
        }
    }

    #[test]
    fn set_and_get_user_lang() {
        let dir = TempDir::new().unwrap();
        let prefs = prefs(&dir);
        assert_eq!(prefs.get_user_lang(42), None);

        prefs.set_user_lang(42, Some("ru")).unwrap();
        assert_eq!(prefs.get_user_lang(42).as_deref(), Some("ru"));

        prefs.set_user_lang(42, Some("auto")).unwrap();
        assert_eq!(prefs.get_user_lang(42), None);
    }

    #[test]
    fn unknown_language_is_rejected() {
        let dir = TempDir::new().unwrap();
        let prefs = prefs(&dir);
        let err = prefs.set_user_lang(42, Some("zz")).unwrap_err();
        assert!(matches!(err, PrefsError::UnknownLanguage(code) if code == "zz"));
    }

    #[test]
    fn prefs_survive_reload() {
        let dir = TempDir::new().unwrap();
        {
            let prefs = prefs(&dir);
            prefs.set_user_lang(7, Some("de")).unwrap();
            prefs.set_tone_enabled(7, true).unwrap();
        }
        let prefs = prefs(&dir);
        prefs.load().unwrap();
        assert_eq!(prefs.get_user_lang(7).as_deref(), Some("de"));
        assert!(prefs.get_tone_enabled(7));
    }

    #[test]
    fn prefs_file_format_matches_python() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("user_prefs.json");
        fs::write(&path, r#"{"langs": {"42": "ru"}, "tones": {"42": true}}"#).unwrap();

        let prefs = Prefs::new(path);
        prefs.load().unwrap();
        assert_eq!(prefs.get_user_lang(42).as_deref(), Some("ru"));
        assert!(prefs.get_tone_enabled(42));
    }

    #[test]
    fn broken_prefs_file_does_not_panic() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("user_prefs.json");
        fs::write(&path, "{ not json").unwrap();

        let prefs = Prefs::new(path);
        assert_eq!(prefs.load().unwrap(), 0);
    }

    #[test]
    fn toggle_tone_flips_value() {
        let dir = TempDir::new().unwrap();
        let prefs = prefs(&dir);
        assert!(prefs.toggle_tone(5).unwrap());
        assert!(!prefs.toggle_tone(5).unwrap());
    }

    #[test]
    fn lang_display_formats_names() {
        assert_eq!(lang_display(None), "авто (автоопределение)");
        assert_eq!(lang_display(Some("ru")), "русский (ru)");
        assert_eq!(lang_display(Some("zz")), "zz (zz)");
    }
}
