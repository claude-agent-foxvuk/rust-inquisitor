//! Interface language (system locale) and small environment helpers.
//! Everything user-facing funnels through `pick`/`is_russian` from here.

use std::env;
use std::sync::OnceLock;

/// Interface language for our own messages. Compiler diagnostics themselves
/// stay in cargo/rustc wording; only the inquisitor's framing is translated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lang {
    En,
    Ru,
}

pub(crate) static LANG: OnceLock<Lang> = OnceLock::new();

pub(crate) fn lang() -> Lang {
    *LANG.get_or_init(detect_lang)
}

pub(crate) fn is_russian() -> bool {
    lang() == Lang::Ru
}

/// Pick the English or Russian variant of a message.
pub(crate) fn pick<'a>(en: &'a str, ru: &'a str) -> &'a str {
    if is_russian() { ru } else { en }
}

/// Map a locale tag (`ru_RU.UTF-8`, `en-US`, `ru`…) to a supported language
/// via its primary subtag; anything else is `None`.
pub(crate) fn lang_from_tag(value: &str) -> Option<Lang> {
    let value = value.trim().to_ascii_lowercase();
    let value = value.split(['.', '@']).next()?;
    match value.split(['-', '_']).next()? {
        "ru" | "rus" => Some(Lang::Ru),
        "en" | "eng" => Some(Lang::En),
        _ => None,
    }
}

/// First recognized language in a colon-separated preference list (`LANGUAGE`).
pub(crate) fn lang_from_list(value: &str) -> Option<Lang> {
    value.split(':').find_map(lang_from_tag)
}

/// Detect the interface language from the environment:
/// `RUST_INQUISITOR_LANG` override (`en`/`ru`; `auto` or junk falls through),
/// then `LANGUAGE`, then `LC_ALL`/`LC_MESSAGES`/`LANG`, then — on Windows —
/// the user interface language of the system. Default: English.
pub(crate) fn detect_lang() -> Lang {
    if let Ok(v) = env::var("RUST_INQUISITOR_LANG")
        && let Some(l) = lang_from_tag(&v)
    {
        return l;
    }
    if let Ok(v) = env::var("LANGUAGE")
        && let Some(l) = lang_from_list(&v)
    {
        return l;
    }
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = env::var(key)
            && let Some(l) = lang_from_tag(&v)
        {
            return l;
        }
    }
    #[cfg(windows)]
    if windows_ui_is_russian() {
        return Lang::Ru;
    }
    Lang::En
}

/// On Windows `LANG` is usually unset even on a Russian system, so ask the OS:
/// primary language 0x19 is Russian.
#[cfg(windows)]
pub(crate) fn windows_ui_is_russian() -> bool {
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: a plain query with no pointers — the call cannot fail unsafely.
    let langid = unsafe { GetUserDefaultUILanguage() };
    langid & 0x03ff == 0x0019
}

/// Stopwatch limit from the environment (`RUST_INQUISITOR_MAX_SECONDS`).
pub(crate) fn env_max_seconds() -> Option<u64> {
    env::var("RUST_INQUISITOR_MAX_SECONDS")
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

pub(crate) fn env_flag(name: &str) -> bool {
    match env::var(name) {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes"
        }
        Err(_) => false,
    }
}

// ---------- passive mode detection ----------
