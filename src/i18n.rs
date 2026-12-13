//! Two languages: Russian when the system's first preferred language is Russian,
//! English otherwise.

use std::sync::OnceLock;

pub struct Strings {
    pub header: &'static str,
    pub none: &'static str,
    pub launch_at_login: &'static str,
    pub quit: &'static str,
    pub display: &'static str,
    pub last_display: &'static str,
    pub unsupported: &'static str,
    pub failed: &'static str,
    pub gone: &'static str,
    pub login_failed: &'static str,
}

const EN: Strings = Strings {
    header: "External Displays",
    none: "No external displays",
    launch_at_login: "Launch at Login",
    quit: "Quit",
    display: "Display",
    last_display: "Can't turn off the last active display",
    unsupported: "Turning displays off isn't supported on this macOS",
    failed: "Couldn't switch the display, error",
    gone: "The display is no longer connected",
    login_failed: "Couldn't change the login item",
};

const RU: Strings = Strings {
    header: "Внешние мониторы",
    none: "Нет внешних мониторов",
    launch_at_login: "Запускать при входе",
    quit: "Выйти",
    display: "Монитор",
    last_display: "Нельзя отключить последний активный дисплей",
    unsupported: "Эта версия macOS не позволяет отключать мониторы",
    failed: "Не удалось переключить монитор, ошибка",
    gone: "Монитор уже отсоединён",
    login_failed: "Не удалось изменить автозапуск",
};

pub fn is_russian(lang: &str) -> bool {
    lang.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("ru"))
}

pub fn t() -> &'static Strings {
    static S: OnceLock<&'static Strings> = OnceLock::new();
    S.get_or_init(|| {
        let langs = objc2_foundation::NSLocale::preferredLanguages();
        let first = langs.iter().next().map(|s| s.to_string()).unwrap_or_default();
        if is_russian(&first) { &RU } else { &EN }
    })
}

pub fn footer() -> String {
    format!("v{}.{} developed by alffcpu", env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_choice() {
        for l in ["ru", "ru-RU", "RU-ua", "ru_KZ"] {
            assert!(is_russian(l), "{l}");
        }
        for l in ["en", "en-US", "uk-UA", "be", "de", "", "r"] {
            assert!(!is_russian(l), "{l}");
        }
    }

    #[test]
    fn footer_format() {
        let v = format!("v{}.{} ", env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR"));
        assert_eq!(footer(), format!("{v}developed by alffcpu"));
    }
}
