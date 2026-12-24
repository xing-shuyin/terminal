//! The app's own text, translated with CPUI's Fluent catalog.
//!
//! Invariants: `en-US` is the source language, so a message missing from another
//! language falls back to English. Every language must carry the same message ids
//! and variables; `translations().check()` in the tests enforces it. The catalog is
//! process-global, so the current language is read from CPUI rather than stored here.

use cpui::i18n::Translations;

/// The languages offered in the View menu: tag, the language's own name, its messages.
pub const LANGUAGES: [(&str, &str, &str); 2] = [
    (
        "en-US",
        "English",
        include_str!("../assets/locales/en-US.ftl"),
    ),
    (
        "zh-CN",
        "简体中文",
        include_str!("../assets/locales/zh-CN.ftl"),
    ),
];

/// The translations to install at startup. The first language is the source one.
pub fn translations() -> Translations {
    LANGUAGES
        .iter()
        .fold(Translations::new(), |catalog, (tag, _, messages)| {
            catalog.add(tag, *messages)
        })
}

/// A language's own name, for the language menu: a reader looking for their
/// language finds it written the way they write it.
pub fn endonym(tag: &str) -> &str {
    LANGUAGES
        .iter()
        .find(|(known, _, _)| *known == tag)
        .map(|(_, name, _)| *name)
        .unwrap_or(tag)
}

/// Installs the translations once per test process: the catalog is global, and
/// installing it again would reset the language another test switched to.
#[cfg(test)]
pub(crate) fn install_for_tests() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| translations().install());
}

/// Serializes the tests that switch the process-wide language.
#[cfg(test)]
pub(crate) fn language_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use cpui::i18n::set_language;
    use cpui::t;

    use super::*;

    #[test]
    fn every_language_has_every_message() {
        assert_eq!(translations().check(), Vec::<String>::new());
    }

    #[test]
    fn switching_languages_translates_the_text() {
        install_for_tests();
        let _guard = language_guard();
        assert!(set_language("en-US"));
        assert_eq!(t!("menu-file").to_string(), "File");
        assert_eq!(
            t!("tab-failed", title = "app 1").to_string(),
            "app 1 · failed"
        );
        assert!(set_language("zh-CN"));
        assert_eq!(t!("menu-file").to_string(), "文件");
        assert_eq!(
            t!("tab-failed", title = "app 1").to_string(),
            "app 1 · 失败"
        );
    }

    #[test]
    fn a_language_names_itself() {
        assert_eq!(endonym("zh-CN"), "简体中文");
        assert_eq!(endonym("en-US"), "English");
        assert_eq!(endonym("fr-FR"), "fr-FR");
    }
}
