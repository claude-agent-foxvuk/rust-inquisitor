//! Helper module: everything that helps the inquisitor be installed,
//! configured, diagnosed and generally well-behaved — interface language,
//! project config (`strict`/`baseline`/`crab`/`github` resolution),
//! baseline fingerprints and file plumbing, the passive installer/uninstaller,
//! `doctor`, shell completions and the `baseline` command.
//! The aggressive core lives in [`crate::destroyer`].

use std::env;
use std::io;
use std::path::{Path, PathBuf};
#[allow(unused_imports)]
use std::process::Command;
use std::sync::OnceLock;

use crate::destroyer::*;
use crate::{EXIT_BLOCKED_WARNINGS, EXIT_FATAL};

// ---------- interface language (system locale) ----------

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

pub(crate) const HELP_EN: &str = r#"rust-inquisitor — an aggressive wrapper around cargo

Plain cargo:        warning              / error
rust-inquisitor:    error (blocks!)      / fatal error

Usage:
  rust-inquisitor <cargo-command> [args...]
  rust-inquisitor cargo <cargo-command> [args...]
  rust-inquisitor --allow-warnings <cargo-command> [...]   # forgive warnings (shameful)
  rust-inquisitor --strict <cargo-command> [...]          # strict audit (all targets, pedantic, forced lints)
  rust-inquisitor --github <cargo-command> [...]          # GitHub Actions annotations (::error/::warning)
  rust-inquisitor --sarif[=path] <cargo-command> [...]    # write a SARIF 2.1.0 report
  rust-inquisitor --profile mercy|normal|cruel <cargo-command> [...]  # how picky to be (cruel: strict + panic police + unsafe ban)
  rust-inquisitor --max-seconds 10 <cargo-command> [...]        # ⏱️ stopwatch: an audit slower than the limit blocks

Passive modes (nothing to launch):
  1) Globally, via cargo config (recommended):
       [build]
       rustc-wrapper = "/path/to/rust-inquisitor"
       rustc-workspace-wrapper = "/path/to/rust-inquisitor"
       rustdoc = "/path/to/rust-inquisitor"
     in $CARGO_HOME/config.toml — install-passive writes it for you.
     (cargo passes the rustc path as the first argument, so the mode is
      detected automatically; the workspace key also resets the cache when
      enabled, and the rustc key additionally covers clippy-driver.)
  2) Binary named `cargo`, first in PATH — every cargo call goes through the audit.

Examples:
  rust-inquisitor build --release
  rust-inquisitor check
  rust-inquisitor clippy -- -D clippy::all
  rust-inquisitor test
  rust-inquisitor run --bin app

Passive setup built into the binary (no scripts needed):
  rust-inquisitor install-passive               # wrapper keys in $CARGO_HOME/config.toml
  rust-inquisitor install-passive --mode shim   # cargo shim first in PATH
  rust-inquisitor install-passive --mode both   # both (usually redundant)
  rust-inquisitor uninstall-passive             # remove what was installed
  rust-inquisitor doctor                        # diagnose the passive setup
  rust-inquisitor completions bash|zsh|fish|powershell   # print shell completions
  rust-inquisitor baseline                        # record current warnings as known
  rust-inquisitor crab                            # list crab damage in this project
  rust-inquisitor crab --finish                   # accept the damage (delete crab backups)
  rust-inquisitor kraken                          # full sweep: all features + clippy + docs
  rust-inquisitor fix                             # 🪓 axe: apply autofixes (cargo fix + clippy --fix), then re-audit
  rust-inquisitor ratchet [--set|--clear]         # 🧊 warning ceiling that only tightens
  rust-inquisitor map                               # 🗺️ map of sins: warnings per file, worst first
  rust-inquisitor carpet                            # 📏 lift the carpet: every #[allow] hiding warnings
  rust-inquisitor file <path>                       # 🗡️ audit one file only
  rust-inquisitor sniff                           # 👃 radio intercept: escalate foreign cargo output from stdin
  rust-inquisitor grep <query> [--code LINT] [--file PATH] [--clippy]  # 🔍 loupe: only the findings you name
  rust-inquisitor customs                         # 📦 same package in several versions at once
  rust-inquisitor fix --dry-run                   # 🪚 axe blindfolded: count the fixes, change nothing
  rust-inquisitor baseline --prune                   # drop fingerprints of fixed warnings

Project config (.rust-inquisitor.toml, searched upward): strict, allow_warnings,
baseline, crab, github, panic_police, panic_patterns, no_unsafe. Precedence: flags > env > config > defaults.
Defaults are maximally strict: strict mode is ON unless you turn it off.

Exit codes:
  0    clean: no errors, no warnings
  2    there were warnings -> escalated to ERRORS, build blocked
  101  there were errors -> FATAL ERROR (same as cargo)

Environment variables:
  RUST_INQUISITOR_ALLOW_WARNINGS=1   do not block on warnings
  RUST_INQUISITOR_STRICT=1           strict audit (all targets, pedantic, force-warn)
  RUST_INQUISITOR_GITHUB=1           GitHub Actions annotations (auto-detects GITHUB_ACTIONS=true)
  RUST_INQUISITOR_SARIF=path         write SARIF report ("1" = rust-inquisitor.sarif)
  RUST_INQUISITOR_NO_CRAB=1          disable the crab 🦀
  RUST_INQUISITOR_NO_PANIC_POLICE=1  disable the panic police 🚨
  RUST_INQUISITOR_NO_TOUCH=1         do not touch .rs mtimes (audit may miss a warm cache)
  RUST_INQUISITOR_LANG=en|ru         message language (default: system locale)
  RUST_INQUISITOR_NO_BASELINE=1        ignore .rust-inquisitor-baseline if present
  RUST_INQUISITOR_NO_RATCHET=1         ignore the ratchet ceiling if present
  RUST_INQUISITOR_NO_UNSAFE=1        disable the default unsafe ban
  RUST_INQUISITOR_ON_FAIL=cmd        run a hook command when the verdict blocks
  RUST_INQUISITOR_BASELINE_EXPIRES=YYYY-MM-DD  baseline amnesty deadline (or <baseline>.expires file)
  RUST_INQUISITOR_MAX_SECONDS=10     stopwatch limit for the audit (same as --max-seconds)
  RUST_INQUISITOR_BASELINE=path        baseline file (default: <workspace-root>/.rust-inquisitor-baseline)

How it works: audit-first — `cargo check/clippy --message-format=json` runs first,
and the real command runs only with zero warnings and zero errors.
Non-compiler commands (fmt/doc/--version…) pass straight through to cargo.
In passive rustc-wrapper mode diagnostics are intercepted at rustc/clippy itself."#;

pub(crate) const HELP_RU: &str = r#"rust-inquisitor — агрессивная обёртка над cargo

Обычный cargo:      warning              / error
rust-inquisitor:    error (блокирует!)   / fatal error

Использование:
  rust-inquisitor <cargo-команда> [аргументы...]
  rust-inquisitor cargo <cargo-команда> [аргументы...]
  rust-inquisitor --allow-warnings <cargo-команда> [...]   # прощение ворнингов (стыд)
  rust-inquisitor --strict <cargo-команда> [...]          # строгий аудит (все цели, pedantic, force-warn)
  rust-inquisitor --github <cargo-команда> [...]          # аннотации GitHub Actions (::error/::warning)
  rust-inquisitor --sarif[=path] <cargo-команда> [...]    # писать SARIF 2.1.0 отчёт
  rust-inquisitor --profile mercy|normal|cruel <cargo-команда> [...]  # насколько придираться (cruel: strict + полиция паники + запрет unsafe)
  rust-inquisitor --max-seconds 10 <cargo-команда> [...]        # ⏱️ секундомер: аудит дольше лимита блокирует

Пассивные режимы (ничего запускать не надо):
  1) Глобально, через конфиг cargo (рекомендуется):
       [build]
       rustc-wrapper = "/path/to/rust-inquisitor"
       rustc-workspace-wrapper = "/path/to/rust-inquisitor"
       rustdoc = "/path/to/rust-inquisitor"
     в $CARGO_HOME/config.toml — install-passive прописывает сам.
     (cargo сам передаёт путь к rustc первым аргументом — режим определится;
      workspace-ключ заодно сбрасывает кэш при включении, а rustc-ключ
      накрывает clippy-driver.)
  2) Бинарь назван `cargo` и первым в PATH — каждый cargo-вызов идёт через аудит.

Примеры:
  rust-inquisitor build --release
  rust-inquisitor check
  rust-inquisitor clippy -- -D clippy::all
  rust-inquisitor test
  rust-inquisitor run --bin app

Пассивная установка, встроенная в бинарь (скрипты не нужны):
  rust-inquisitor install-passive               # ключи в config.toml
  rust-inquisitor install-passive --mode shim   # шим cargo в PATH
  rust-inquisitor install-passive --mode both   # и то и другое (обычно избыточно)
  rust-inquisitor uninstall-passive             # снять установленное
  rust-inquisitor doctor                        # диагностика пассивной установки
  rust-inquisitor completions bash|zsh|fish|powershell   # автодополнение шелла
  rust-inquisitor baseline                        # записать текущие варнинги как известные
  rust-inquisitor crab                            # показать повреждения от краба в проекте
  rust-inquisitor crab --finish                   # принять повреждения (удалить копии краба)
  rust-inquisitor kraken                          # полная проверка: все опции + clippy + документация
  rust-inquisitor fix                             # 🪓 секира: автофиксы (cargo fix + clippy --fix), потом переаудит
  rust-inquisitor ratchet [--set|--clear]         # 🧊 потолок предупреждений, который только ужесточается
  rust-inquisitor map                               # 🗺️ карта грехов: предупреждения по файлам, худшие сверху
  rust-inquisitor carpet                            # 📏 под ковёр: все #[allow], прячущие предупреждения
  rust-inquisitor file <path>                       # 🗡️ аудит только одного файла
  rust-inquisitor sniff                           # 👃 радиоперехват: эскалация чужого вывода cargo из stdin
  rust-inquisitor grep <запрос> [--code LINT] [--file PATH] [--clippy]  # 🔍 лупа: только названные находки
  rust-inquisitor customs                         # 📦 один пакет сразу в нескольких версиях
  rust-inquisitor fix --dry-run                   # 🪚 секира вслепую: посчитать фиксы, ничего не менять
  rust-inquisitor baseline --prune                   # убрать отпечатки исправленных варнингов

Конфиг проекта (.rust-inquisitor.toml, поиск вверх): strict, allow_warnings,
baseline, crab, github, panic_police, panic_patterns, no_unsafe. Приоритет: флаги > env > конфиг > дефолты.
Дефолты максимально строгие: strict включён, пока явно не выключишь.

Коды выхода:
  0    чисто: ни ошибок, ни предупреждений
  2    были предупреждения -> повышены до ОШИБКИ, сборка заблокирована
  101  были ошибки -> ФАТАЛЬНАЯ ОШИБКА (как у cargo)

Переменные окружения:
  RUST_INQUISITOR_ALLOW_WARNINGS=1   не блокировать на предупреждениях
  RUST_INQUISITOR_STRICT=1           строгий аудит (все цели, pedantic, force-warn)
  RUST_INQUISITOR_GITHUB=1           аннотации GitHub Actions (авто-детект GITHUB_ACTIONS=true)
  RUST_INQUISITOR_SARIF=path         писать SARIF отчёт ("1" = rust-inquisitor.sarif)
  RUST_INQUISITOR_NO_CRAB=1          отключить краба 🦀
  RUST_INQUISITOR_NO_PANIC_POLICE=1  отключить полицию паники 🚨
  RUST_INQUISITOR_NO_TOUCH=1         не трогать mtime у .rs (аудит может пропустить кэш)
  RUST_INQUISITOR_LANG=en|ru         язык сообщений (по умолчанию — язык системы)
  RUST_INQUISITOR_NO_BASELINE=1        игнорировать .rust-inquisitor-baseline
  RUST_INQUISITOR_NO_RATCHET=1         игнорировать потолок храповика, если он есть
  RUST_INQUISITOR_NO_UNSAFE=1        отключить запрет unsafe (по умолчанию включён)
  RUST_INQUISITOR_ON_FAIL=cmd        выполнить команду-хук при блокирующем вердикте
  RUST_INQUISITOR_BASELINE_EXPIRES=YYYY-MM-DD  дедлайн амнистии baseline (или файл <baseline>.expires)
  RUST_INQUISITOR_MAX_SECONDS=10     лимит секундомера аудита (как --max-seconds)
  RUST_INQUISITOR_BASELINE=path        файл baseline (по умолчанию: <корень workspace>/.rust-inquisitor-baseline)

Работает аудитом: сперва `cargo check/clippy --message-format=json`,
и только если там ноль предупреждений и ноль ошибок — исходная команда.
Для fmt/doc/--version и прочих не-компиляторных команд — прямой проброс в cargo.
В пассивном rustc-wrapper режиме диагностики перехватываются у самого rustc/clippy."#;

pub(crate) fn print_help() {
    eprintln!("{}", pick(HELP_EN, HELP_RU));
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

pub(crate) fn base_name(raw: &str) -> Option<String> {
    let name = Path::new(raw)
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())?;
    Some(
        name.strip_suffix(".exe")
            .map_or(name.clone(), str::to_owned),
    )
}

pub(crate) fn is_compiler_name(raw: &str) -> bool {
    matches!(
        base_name(raw).as_deref(),
        Some("rustc" | "clippy-driver" | "cargo-clippy")
    )
}

/// Cargo calls the wrapper as `<wrapper> <rustc> <args…>`, and under clippy as
/// `<wrapper> <clippy-driver> <rustc> <args…>`. Fallback: any path first,
/// rustc second (nested wrappers such as sccache).
pub(crate) fn is_compiler_wrapper_invocation(args: &[String]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    if is_compiler_name(first) {
        return true;
    }
    let first_is_path = first.contains('/') || first.contains('\\');
    if first_is_path
        && let Some(second) = args.get(1)
        && is_compiler_name(second)
    {
        return true;
    }
    false
}

/// Find the real cargo in PATH, skipping ourselves (the `cargo` shim).
pub(crate) fn resolve_real_cargo(argv0: &Path) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    let current_canon = env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let argv0_canon = {
        let p = if argv0.is_absolute() {
            argv0.to_path_buf()
        } else {
            env::current_dir().ok()?.join(argv0)
        };
        p.canonicalize().ok()
    };
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(exe_name);
        if !candidate.is_file() {
            continue;
        }
        if let Ok(canon) = candidate.canonicalize()
            && (Some(&canon) == current_canon.as_ref() || Some(&canon) == argv0_canon.as_ref())
        {
            continue; // that is us in PATH — next one
        }
        return Some(candidate);
    }
    None
}

pub(crate) fn fnv1a64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The `"code"` of a diagnostic (`"code":{"code":"unused_variables",…}`), or "".
pub(crate) fn diagnostic_code(line: &str) -> String {
    let marker = "\"code\":{\"code\":\"";
    let Some(idx) = line.find(marker) else {
        return String::new();
    };
    parse_json_string_at(line, idx + marker.len() - 1)
        .map(|(v, _)| v)
        .unwrap_or_default()
}

/// Stable fingerprint of a warning: level + code + file + normalized first
/// message line. Line numbers are deliberately ignored so unrelated edits
/// do not churn the baseline.
pub(crate) fn diagnostic_fingerprint(level: &str, code: &str, file: &str, message: &str) -> String {
    let first = message.lines().next().unwrap_or("");
    let norm: String = first.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{:016x}", fnv1a64(&format!("{level}|{code}|{file}|{norm}")))
}

/// Bare rustc JSON ends with a summary diagnostic ("1 warning emitted", no
/// code and no spans) — not a real warning; never count or escalate it.
pub(crate) fn is_rustc_summary_diagnostic(line: &str) -> bool {
    let msg = json_string_field(line, "message").unwrap_or_default();
    let msg = msg.trim();
    diagnostic_code(line).is_empty()
        && json_string_field(line, "file_name").is_none()
        && (msg.ends_with("warning emitted") || msg.ends_with("warnings emitted"))
}

#[derive(Default)]
pub(crate) struct ProjectConfig {
    pub(crate) strict: Option<bool>,
    pub(crate) allow_warnings: Option<bool>,
    pub(crate) baseline: Option<PathBuf>,
    pub(crate) crab: Option<bool>,
    pub(crate) github: Option<bool>,
    pub(crate) panic_police: Option<bool>,
    pub(crate) panic_patterns: Option<Vec<String>>,
    pub(crate) no_unsafe: Option<bool>,
}

pub(crate) fn parse_config_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub(crate) fn env_bool_opt(name: &str) -> Option<bool> {
    env::var(name).ok().and_then(|v| parse_config_bool(&v))
}

pub(crate) fn find_project_config(start: &Path) -> Option<PathBuf> {
    let mut dir = if start.is_file() {
        start.parent()?.to_path_buf()
    } else {
        start.to_path_buf()
    };
    loop {
        let candidate = dir.join(".rust-inquisitor.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

pub(crate) fn parse_project_config_text(text: &str, base_dir: &Path) -> ProjectConfig {
    let mut cfg = ProjectConfig::default();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        let value: &str = if let Some(rest) = value.strip_prefix('"') {
            match rest.find('"') {
                Some(end) => &rest[..end],
                None => rest,
            }
        } else {
            match value.find(" #") {
                Some(idx) => value[..idx].trim(),
                None => value,
            }
        };
        match key {
            "strict" => cfg.strict = parse_config_bool(value),
            "allow_warnings" | "allow-warnings" => {
                cfg.allow_warnings = parse_config_bool(value);
            }
            "crab" => cfg.crab = parse_config_bool(value),
            "github" => cfg.github = parse_config_bool(value),
            "panic_police" | "panic-police" => cfg.panic_police = parse_config_bool(value),
            "no_unsafe" | "no-unsafe" => cfg.no_unsafe = parse_config_bool(value),
            "panic_patterns" | "panic-patterns" => {
                cfg.panic_patterns = Some(
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect(),
                );
            }
            "baseline" if !value.is_empty() => {
                let p = PathBuf::from(value);
                cfg.baseline = Some(if p.is_absolute() { p } else { base_dir.join(p) });
            }
            _ => {}
        }
    }
    cfg
}

pub(crate) fn load_project_config(start: &Path) -> (Option<PathBuf>, ProjectConfig) {
    let Some(path) = find_project_config(start) else {
        return (None, ProjectConfig::default());
    };
    let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let cfg = match std::fs::read_to_string(&path) {
        Ok(text) => parse_project_config_text(&text, &base),
        Err(_) => ProjectConfig::default(),
    };
    (Some(path), cfg)
}

/// Strictness resolution: CLI flag > env var > project config > default.
/// The default is maximal strictness — strict mode is ON unless something
/// explicitly turns it off (`strict = false` or RUST_INQUISITOR_STRICT=0).
pub(crate) fn strict_from(cli_override: bool, env: Option<bool>, cfg: &ProjectConfig) -> bool {
    if cli_override {
        return true;
    }
    if let Some(v) = env {
        return v;
    }
    cfg.strict.unwrap_or(true)
}

pub(crate) fn resolve_strict(cli_override: bool, cfg: &ProjectConfig) -> bool {
    strict_from(cli_override, env_bool_opt("RUST_INQUISITOR_STRICT"), cfg)
}

pub(crate) fn resolve_allow_warnings(cli_or_env: bool, cfg: &ProjectConfig) -> bool {
    cli_or_env || cfg.allow_warnings.unwrap_or(false)
}

pub(crate) fn resolve_github(cli_override: bool, cfg: &ProjectConfig) -> bool {
    cli_override
        || env_flag("RUST_INQUISITOR_GITHUB")
        || cfg.github.unwrap_or(false)
        || env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true")
}

pub(crate) fn load_baseline(path: &Path) -> Option<std::collections::HashSet<String>> {
    if baseline_expired(path) {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] ⏳ baseline amnesty expired — known warnings are no longer forgiven. Re-record with `rust-inquisitor baseline` if still intended.",
                "[rust-inquisitor] ⏳ срок амнистии baseline истёк — известные предупреждения больше не прощаются. Перезапиши `rust-inquisitor baseline`, если так задумано.",
            )
        );
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    Some(
        text.lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect(),
    )
}

pub(crate) fn baseline_path_for(manifest_dir: &Path) -> PathBuf {
    if let Some(v) = env::var_os("RUST_INQUISITOR_BASELINE").filter(|v| !v.is_empty()) {
        return PathBuf::from(v);
    }
    let (_, cfg) = load_project_config(manifest_dir);
    cfg.baseline.unwrap_or_else(|| {
        // One baseline per workspace tree: always at the workspace root.
        find_workspace_root(manifest_dir).join(".rust-inquisitor-baseline")
    })
}

/// Ratchet ceiling file: next to the baseline (same workspace root).
pub(crate) fn ratchet_path_for(manifest_dir: &Path) -> PathBuf {
    if let Some(v) = env::var_os("RUST_INQUISITOR_RATCHET").filter(|v| !v.is_empty()) {
        return PathBuf::from(v);
    }
    find_workspace_root(manifest_dir).join(".rust-inquisitor-ratchet")
}

/// Parse a ratchet file body: just the ceiling number.
pub(crate) fn parse_ratchet(content: &str) -> Option<usize> {
    content.trim().parse::<usize>().ok()
}

pub(crate) fn load_ratchet(path: &Path) -> Option<usize> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_ratchet(&text)
}

/// Workspace root for `start` (the manifest directory in use): the nearest
/// ancestor whose `Cargo.toml` declares a `[workspace]` table, else `start`
/// itself. The baseline always lives at the root so member-directory runs
/// and root runs share one file.
pub(crate) fn find_workspace_root(start: &Path) -> PathBuf {
    let mut dir = Some(start);
    while let Some(d) = dir {
        if let Ok(text) = std::fs::read_to_string(d.join("Cargo.toml"))
            && text.lines().any(|l| l.trim().starts_with("[workspace]"))
        {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    start.to_path_buf()
}

pub(crate) fn find_manifest_dir(args: &[String]) -> PathBuf {
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--manifest-path"
            && let Some(v) = args.get(i + 1)
        {
            let p = PathBuf::from(v);
            return if p.is_dir() {
                p
            } else {
                p.parent().map_or(p.clone(), Path::to_path_buf)
            };
        }
        if let Some(v) = a.strip_prefix("--manifest-path=")
            && let Some(parent) = Path::new(v).parent()
        {
            return parent.to_path_buf();
        }
        i += 1;
    }
    // Walk up from the current directory to Cargo.toml
    let mut dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if dir.join("Cargo.toml").exists() {
            return dir;
        }
        if !dir.pop() {
            return env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        }
    }
}

// ---------- built-in passive installer ----------

pub(crate) const WRAPPER_MARKER: &str = "# >>> rust-inquisitor passive";
#[allow(dead_code)] // rc-file code below is Unix-only
pub(crate) const SHIM_MARKER: &str = "# >>> rust-inquisitor cargo shim";
#[allow(dead_code)]
pub(crate) const SHIM_END: &str = "# <<< rust-inquisitor cargo shim";

/// Pre-0.2.0 marker spellings (they mentioned the since-removed shell
/// scripts); still recognised on removal so 0.1.x installs uninstall cleanly.
#[allow(dead_code)]
pub(crate) const LEGACY_WRAPPER_MARKER: &str =
    "# >>> rust-inquisitor passive (managed by install-passive.sh)";
#[allow(dead_code)]
pub(crate) const LEGACY_SHIM_MARKER: &str =
    "# >>> rust-inquisitor cargo shim (managed by install-passive.sh)";
pub(crate) const WRAPPER_KEYS: [&str; 2] = ["rustc-wrapper", "rustc-workspace-wrapper"];

/// The `build.rustdoc` hook key, managed by the installer since 0.2.0:
/// without it, `cargo doc` diagnostics bypass the inquisitor entirely.
pub(crate) const RUSTDOC_KEY: &str = "rustdoc";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PassiveMode {
    Wrapper,
    Shim,
    Both,
}

pub(crate) fn next_value(
    inline: Option<String>,
    args: &[String],
    i: &mut usize,
    flag: &str,
) -> Result<String, String> {
    match inline {
        Some(v) => Ok(v),
        None => {
            *i += 1;
            args.get(*i).cloned().ok_or_else(|| flag.to_string())
        }
    }
}

/// Parse `install-passive`/`uninstall-passive` arguments:
/// `--mode wrapper|shim|both`, `--binary PATH`.
/// Returns Err(offending token) on anything unknown or missing a value.
pub(crate) fn parse_passive_args(
    args: &[String],
    default: PassiveMode,
) -> Result<(PassiveMode, Option<String>), String> {
    let mut mode = default;
    let mut binary: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].clone();
        let (flag, inline): (String, Option<String>) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        match flag.as_str() {
            "--mode" => {
                let v = next_value(inline, args, &mut i, "--mode")?;
                mode = match v.as_str() {
                    "wrapper" => PassiveMode::Wrapper,
                    "shim" => PassiveMode::Shim,
                    "both" => PassiveMode::Both,
                    _ => return Err(v),
                };
            }
            "--binary" => {
                binary = Some(next_value(inline, args, &mut i, "--binary")?);
            }
            _ => return Err(a),
        }
        i += 1;
    }
    Ok((mode, binary))
}

pub(crate) fn toml_basic_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Value of one assignment `key = ...` (plain or dotted `build.key`) on a line.
pub(crate) fn assignment_value(line: &str, key: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.starts_with('#') {
        return None;
    }
    let dotted = format!("build.{key}");
    for lhs in [key, dotted.as_str()] {
        let Some(rest) = trimmed.strip_prefix(lhs) else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim();
        if let Some(quoted) = rest.strip_prefix('"') {
            let end = quoted.find('"')?;
            return Some(quoted[..end].replace("\\\"", "\"").replace("\\\\", "\\"));
        }
        let value = rest.split('#').next()?.trim();
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

/// Value of `key` anywhere in a config text (first assignment wins).
pub(crate) fn config_value(config: &str, key: &str) -> Option<String> {
    config.lines().find_map(|line| assignment_value(line, key))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum KeyState {
    Free,
    Ours,
    Other(String),
}

pub(crate) fn key_state(config: &str, key: &str, exe: &str) -> KeyState {
    match config_value(config, key) {
        None => KeyState::Free,
        Some(v) if v == exe => KeyState::Ours,
        Some(v) => KeyState::Other(v),
    }
}

pub(crate) struct WrapperInstallPlan {
    pub(crate) text: String,
    pub(crate) todo: Vec<&'static str>,
    pub(crate) foreign: Vec<(&'static str, String)>,
    pub(crate) already: Vec<&'static str>,
}

/// Plan inserting our wrapper keys into a cargo config text.
/// Foreign keys are never touched; existing `[build]` section is reused,
/// otherwise one is appended at the end (with the shared marker comment,
/// so the shell uninstaller recognizes these lines too).
pub(crate) fn plan_wrapper_install(config: &str, exe: &str) -> WrapperInstallPlan {
    let mut todo = Vec::new();
    let mut foreign = Vec::new();
    let mut already = Vec::new();
    for key in WRAPPER_KEYS {
        match key_state(config, key, exe) {
            KeyState::Free => todo.push(key),
            KeyState::Ours => already.push(key),
            KeyState::Other(v) => foreign.push((key, v)),
        }
    }
    // Since 0.2.0 the installer also manages `build.rustdoc`.
    match key_state(config, RUSTDOC_KEY, exe) {
        KeyState::Free => todo.push(RUSTDOC_KEY),
        KeyState::Ours => already.push(RUSTDOC_KEY),
        KeyState::Other(v) => foreign.push((RUSTDOC_KEY, v)),
    }
    if todo.is_empty() {
        return WrapperInstallPlan {
            text: config.to_string(),
            todo,
            foreign,
            already,
        };
    }
    let mut block: Vec<String> = vec![WRAPPER_MARKER.to_string()];
    for key in &todo {
        block.push(format!("{key} = {}", toml_basic_string(exe)));
    }
    let mut lines: Vec<String> = config.lines().map(str::to_string).collect();
    match lines.iter().position(|l| l.trim() == "[build]") {
        Some(idx) => {
            for (off, bline) in block.iter().enumerate() {
                lines.insert(idx + 1 + off, bline.clone());
            }
        }
        None => {
            lines.push("[build]".to_string());
            lines.extend(block);
        }
    }
    let mut text = lines.join("\n");
    text.push('\n');
    WrapperInstallPlan {
        text,
        todo,
        foreign,
        already,
    }
}

/// Drop our marker lines and wrapper assignments whose value contains `needle`.
/// Unchanged input is returned byte-for-byte.
pub(crate) fn remove_wrapper_lines(config: &str, needle: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut changed = false;
    for line in config.lines() {
        if line.trim() == WRAPPER_MARKER || line.trim() == LEGACY_WRAPPER_MARKER {
            changed = true;
            continue;
        }
        let ours = WRAPPER_KEYS
            .iter()
            .copied()
            .chain(std::iter::once(RUSTDOC_KEY))
            .any(|key| assignment_value(line, key).is_some_and(|v| v.contains(needle)));
        if ours {
            changed = true;
        } else {
            out.push(line);
        }
    }
    if !changed {
        return config.to_string();
    }
    let mut text = out.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

#[allow(dead_code)] // Unix rc files only
pub(crate) fn append_shim_block(rc: &str, shim_dir: &str) -> String {
    if rc
        .lines()
        .any(|l| l == SHIM_MARKER || l == LEGACY_SHIM_MARKER)
    {
        return rc.to_string();
    }
    let mut out = rc.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');
    out.push_str(SHIM_MARKER);
    out.push('\n');
    out.push_str(&format!("export PATH=\"{shim_dir}:$PATH\""));
    out.push('\n');
    out.push_str(SHIM_END);
    out.push('\n');
    out
}

#[allow(dead_code)]
pub(crate) fn remove_shim_block(rc: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut skip = false;
    let mut changed = false;
    for line in rc.lines() {
        if line == SHIM_MARKER || line == LEGACY_SHIM_MARKER {
            skip = true;
            changed = true;
            continue;
        }
        if line == SHIM_END {
            skip = false;
            continue;
        }
        if !skip {
            out.push(line);
        }
    }
    if !changed {
        return rc.to_string();
    }
    let mut text = out.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    for var in ["HOME", "USERPROFILE"] {
        if let Some(v) = env::var_os(var).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(v));
        }
    }
    None
}

pub(crate) fn cargo_home_dir() -> Option<PathBuf> {
    match env::var_os("CARGO_HOME").filter(|v| !v.is_empty()) {
        Some(v) => Some(PathBuf::from(v)),
        None => home_dir().map(|h| h.join(".cargo")),
    }
}

pub(crate) fn exe_path_string() -> String {
    env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "rust-inquisitor".to_string())
}

/// Copy `path` to `<name>.rust-inquisitor.bak.<unix-seconds>.<pid>` next to it.
pub(crate) fn backup_file(path: &Path) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let name = format!(
        "{}.rust-inquisitor.bak.{secs}.{}",
        path.file_name()?.to_string_lossy(),
        std::process::id()
    );
    let backup = path.with_file_name(name);
    std::fs::copy(path, &backup).ok()?;
    Some(backup)
}

pub(crate) fn do_install_wrapper(exe: &str) -> bool {
    let Some(cargo_home) = cargo_home_dir() else {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] 💀 FATAL: cannot determine CARGO_HOME (set HOME or CARGO_HOME)",
                "[rust-inquisitor] 💀 FATAL: не могу определить CARGO_HOME (задай HOME или CARGO_HOME)"
            )
        );
        return false;
    };
    let cfg = cargo_home.join("config.toml");
    if let Some(parent) = cfg.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL: не смог создать {}: {e}",
                parent.display()
            );
        } else {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL: failed to create {}: {e}",
                parent.display()
            );
        }
        return false;
    }
    let config = std::fs::read_to_string(&cfg).unwrap_or_default();
    let plan = plan_wrapper_install(&config, exe);

    if plan.foreign.len() == WRAPPER_KEYS.len() {
        if is_russian() {
            eprintln!(
                "error: оба слота (rustc-wrapper и rustc-workspace-wrapper) уже заняты чужими врапперами:"
            );
            for (k, v) in &plan.foreign {
                eprintln!("       {k} = {v}");
            }
            eprintln!(
                "       Освободи один вручную или встрой инквизитора в цепочку врапперов сам."
            );
        } else {
            eprintln!(
                "error: both slots (rustc-wrapper and rustc-workspace-wrapper) are already taken by other wrappers:"
            );
            for (k, v) in &plan.foreign {
                eprintln!("       {k} = {v}");
            }
            eprintln!(
                "       Free one slot manually, or chain the inquisitor into the wrapper chain yourself."
            );
        }
        return false;
    }
    for (key, val) in &plan.foreign {
        if *key == "rustc-wrapper" {
            if is_russian() {
                eprintln!(
                    "warning: rustc-wrapper уже занят ({val}) — ставлю только workspace-wrapper."
                );
                eprintln!(
                    "         Учти: cargo clippy в этом случае инквизитора не унаследует (clippy-driver перезаписывает workspace-слот)."
                );
            } else {
                eprintln!(
                    "warning: rustc-wrapper is already taken ({val}) — installing only rustc-workspace-wrapper."
                );
                eprintln!(
                    "         Note: cargo clippy will not inherit the inquisitor in this mode (clippy-driver overwrites the workspace slot)."
                );
            }
        } else if is_russian() {
            eprintln!(
                "warning: rustc-workspace-wrapper уже занят ({val}) — ставлю только rustc-wrapper."
            );
            eprintln!(
                "         Учти: при включении разово сделай `cargo clean` в проектах — иначе уже собранные артефакты с варнингами не пересоберутся сами."
            );
        } else {
            eprintln!(
                "warning: rustc-workspace-wrapper is already taken ({val}) — installing only rustc-wrapper."
            );
            eprintln!(
                "         Note: run `cargo clean` once per project when enabling — already-built artifacts with warnings will not rebuild on their own."
            );
        }
    }
    if !plan.already.is_empty() && !plan.todo.is_empty() {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] уже прописано: {}",
                plan.already.join(", ")
            );
        } else {
            eprintln!(
                "[rust-inquisitor] already configured: {}",
                plan.already.join(", ")
            );
        }
    }
    if plan.todo.is_empty() {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] wrapper keys already present — nothing to change.",
                "[rust-inquisitor] ключи уже прописаны — ничего не меняю."
            )
        );
        return true;
    }
    if let Some(b) = backup_file(&cfg) {
        if is_russian() {
            eprintln!("[rust-inquisitor] бэкап: {}", b.display());
        } else {
            eprintln!("[rust-inquisitor] backup: {}", b.display());
        }
    }
    if let Err(e) = std::fs::write(&cfg, &plan.text) {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL: не смог записать {}: {e}",
                cfg.display()
            );
        } else {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL: failed to write {}: {e}",
                cfg.display()
            );
        }
        return false;
    }
    if is_russian() {
        eprintln!(
            "[rust-inquisitor] в {} прописано: {}",
            cfg.display(),
            plan.todo.join(", ")
        );
    } else {
        eprintln!(
            "[rust-inquisitor] written to {}: {}",
            cfg.display(),
            plan.todo.join(", ")
        );
    }
    true
}

#[cfg(windows)]
pub(crate) fn make_shim_link(target: &Path, link: &Path) -> io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

#[cfg(not(windows))]
pub(crate) fn make_shim_link(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

pub(crate) fn shim_dir() -> Option<PathBuf> {
    match env::var_os("RUST_INQUISITOR_SHIM_DIR").filter(|v| !v.is_empty()) {
        Some(v) => Some(PathBuf::from(v)),
        None => home_dir().map(|h| h.join(".local/bin/rust-inquisitor-shim")),
    }
}

pub(crate) fn do_install_shim(exe: &str) -> bool {
    let Some(dir) = shim_dir() else {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] 💀 FATAL: cannot determine the home directory (set HOME)",
                "[rust-inquisitor] 💀 FATAL: не могу определить домашнюю папку (задай HOME)"
            )
        );
        return false;
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL: не смог создать {}: {e}",
                dir.display()
            );
        } else {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL: failed to create {}: {e}",
                dir.display()
            );
        }
        return false;
    }
    let link = dir.join("cargo");
    if let Ok(md) = std::fs::symlink_metadata(&link) {
        if md.is_dir() {
            if is_russian() {
                eprintln!(
                    "[rust-inquisitor] 💀 FATAL: {} существует и является папкой",
                    link.display()
                );
            } else {
                eprintln!(
                    "[rust-inquisitor] 💀 FATAL: {} exists and is a directory",
                    link.display()
                );
            }
            return false;
        }
        if let Err(e) = std::fs::remove_file(&link) {
            if is_russian() {
                eprintln!(
                    "[rust-inquisitor] 💀 FATAL: не смог убрать старый {}: {e}",
                    link.display()
                );
            } else {
                eprintln!(
                    "[rust-inquisitor] 💀 FATAL: failed to remove the old {}: {e}",
                    link.display()
                );
            }
            return false;
        }
    }
    match make_shim_link(Path::new(exe), &link) {
        Ok(()) => {
            if is_russian() {
                eprintln!("[rust-inquisitor] шим: {} -> {}", link.display(), exe);
            } else {
                eprintln!("[rust-inquisitor] shim: {} -> {}", link.display(), exe);
            }
        }
        Err(e) => {
            // Symlinks need privileges on some platforms (Windows) — copy instead.
            match std::fs::copy(exe, &link) {
                Ok(_) => {
                    if is_russian() {
                        eprintln!(
                            "[rust-inquisitor] шим: {} — бинарь скопирован (симлинк не удался: {e})",
                            link.display()
                        );
                    } else {
                        eprintln!(
                            "[rust-inquisitor] shim: {} — binary copied (symlink failed: {e})",
                            link.display()
                        );
                    }
                }
                Err(copy_err) => {
                    if is_russian() {
                        eprintln!(
                            "[rust-inquisitor] 💀 FATAL: не смог создать шим {}: симлинк: {e}, копия: {copy_err}",
                            link.display()
                        );
                    } else {
                        eprintln!(
                            "[rust-inquisitor] 💀 FATAL: failed to create the {} shim: symlink: {e}, copy: {copy_err}",
                            link.display()
                        );
                    }
                    return false;
                }
            }
        }
    }

    #[cfg(windows)]
    {
        if is_russian() {
            eprintln!(
                "         Добавь {} первым в PATH вручную и открой новый терминал.",
                dir.display()
            );
        } else {
            eprintln!(
                "         Add {} first in PATH manually and open a new terminal.",
                dir.display()
            );
        }
        true
    }
    #[cfg(not(windows))]
    {
        let Some(home) = home_dir() else {
            return false;
        };
        let dir_str = dir.to_string_lossy();
        let mut touched = false;
        for name in [".bashrc", ".zshrc"] {
            let rc = home.join(name);
            if !rc.is_file() {
                continue;
            }
            let text = std::fs::read_to_string(&rc).unwrap_or_default();
            if text
                .lines()
                .any(|l| l == SHIM_MARKER || l == LEGACY_SHIM_MARKER)
            {
                if is_russian() {
                    eprintln!("[rust-inquisitor] {} уже содержит блок шима.", rc.display());
                } else {
                    eprintln!(
                        "[rust-inquisitor] {} already contains the shim block.",
                        rc.display()
                    );
                }
                touched = true;
                continue;
            }
            if std::fs::write(&rc, append_shim_block(&text, &dir_str)).is_ok() {
                if is_russian() {
                    eprintln!("[rust-inquisitor] блок PATH добавлен в {}", rc.display());
                } else {
                    eprintln!("[rust-inquisitor] PATH block added to {}", rc.display());
                }
                touched = true;
            }
        }
        if !touched {
            let rc = home.join(".profile");
            let text = std::fs::read_to_string(&rc).unwrap_or_default();
            if std::fs::write(&rc, append_shim_block(&text, &dir_str)).is_ok() {
                if is_russian() {
                    eprintln!(
                        "[rust-inquisitor] блок PATH добавлен в {} (ни .bashrc, ни .zshrc не нашлось)",
                        rc.display()
                    );
                } else {
                    eprintln!(
                        "[rust-inquisitor] PATH block added to {} (no .bashrc or .zshrc found)",
                        rc.display()
                    );
                }
            }
        }
        eprintln!(
            "{}",
            pick(
                "warning: restart your shell (or source the rc file) so the shim lands first in PATH.",
                "warning: перезапусти шелл (или source rc-файл), чтобы шим встал первым в PATH."
            )
        );
        true
    }
}

pub(crate) fn do_uninstall_wrapper(binary: &Option<String>) -> bool {
    let Some(cargo_home) = cargo_home_dir() else {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] 💀 FATAL: cannot determine CARGO_HOME (set HOME or CARGO_HOME)",
                "[rust-inquisitor] 💀 FATAL: не могу определить CARGO_HOME (задай HOME или CARGO_HOME)"
            )
        );
        return false;
    };
    let cfg = cargo_home.join("config.toml");
    if !cfg.is_file() {
        if is_russian() {
            eprintln!("[rust-inquisitor] {} нет — пропускаю.", cfg.display());
        } else {
            eprintln!(
                "[rust-inquisitor] {} does not exist — skipping.",
                cfg.display()
            );
        }
        return true;
    }
    let config = std::fs::read_to_string(&cfg).unwrap_or_default();
    let needle = binary.as_deref().unwrap_or("rust-inquisitor");
    let new_text = remove_wrapper_lines(&config, needle);
    if new_text == config {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] в {} наших строк не нашлось — без изменений.",
                cfg.display()
            );
        } else {
            eprintln!(
                "[rust-inquisitor] no inquisitor lines found in {} — unchanged.",
                cfg.display()
            );
        }
        return true;
    }
    if let Some(b) = backup_file(&cfg) {
        if is_russian() {
            eprintln!("[rust-inquisitor] бэкап: {}", b.display());
        } else {
            eprintln!("[rust-inquisitor] backup: {}", b.display());
        }
    }
    if let Err(e) = std::fs::write(&cfg, &new_text) {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL: не смог записать {}: {e}",
                cfg.display()
            );
        } else {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL: failed to write {}: {e}",
                cfg.display()
            );
        }
        return false;
    }
    if is_russian() {
        eprintln!("[rust-inquisitor] строки в {} убраны.", cfg.display());
        eprintln!(
            "warning: в проектах артефакты пересоберутся при следующем изменении враппера; при желании — cargo clean."
        );
    } else {
        eprintln!("[rust-inquisitor] lines removed from {}.", cfg.display());
        eprintln!(
            "warning: project artifacts will rebuild on the next wrapper change; run `cargo clean` if you want it now."
        );
    }
    true
}

pub(crate) fn do_uninstall_shim() -> bool {
    let Some(dir) = shim_dir() else {
        return false;
    };
    let link = dir.join("cargo");
    if std::fs::symlink_metadata(&link).is_ok_and(|md| !md.is_dir()) {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {
                if is_russian() {
                    eprintln!("[rust-inquisitor] шим удалён: {}", dir.display());
                } else {
                    eprintln!("[rust-inquisitor] shim removed: {}", dir.display());
                }
            }
            Err(e) => {
                if is_russian() {
                    eprintln!(
                        "[rust-inquisitor] 💀 FATAL: не смог удалить шим {}: {e}",
                        dir.display()
                    );
                } else {
                    eprintln!(
                        "[rust-inquisitor] 💀 FATAL: failed to remove the shim {}: {e}",
                        dir.display()
                    );
                }
                return false;
            }
        }
    }
    #[cfg(not(windows))]
    if let Some(home) = home_dir() {
        for name in [".bashrc", ".zshrc", ".profile"] {
            let rc = home.join(name);
            if !rc.is_file() {
                continue;
            }
            let text = std::fs::read_to_string(&rc).unwrap_or_default();
            if !text
                .lines()
                .any(|l| l == SHIM_MARKER || l == LEGACY_SHIM_MARKER)
            {
                continue;
            }
            if std::fs::write(&rc, remove_shim_block(&text)).is_ok() {
                if is_russian() {
                    eprintln!("[rust-inquisitor] блок шима убран из {}", rc.display());
                } else {
                    eprintln!("[rust-inquisitor] shim block removed from {}", rc.display());
                }
            }
        }
    }
    true
}

pub(crate) fn passive_usage_error(bad: &str, command: &str) -> i32 {
    if is_russian() {
        eprintln!("error: неизвестная опция или режим: {bad}");
        eprintln!(
            "Использование: rust-inquisitor {command} [--mode wrapper|shim|both] [--binary PATH]"
        );
    } else {
        eprintln!("error: unknown option or mode: {bad}");
        eprintln!("Usage: rust-inquisitor {command} [--mode wrapper|shim|both] [--binary PATH]");
    }
    2
}

pub(crate) fn install_passive(args: &[String]) -> i32 {
    let (mode, _) = match parse_passive_args(args, PassiveMode::Wrapper) {
        Ok(v) => v,
        Err(bad) => return passive_usage_error(&bad, "install-passive"),
    };
    let exe = exe_path_string();
    if is_russian() {
        eprintln!("[rust-inquisitor] бинарь: {exe}");
    } else {
        eprintln!("[rust-inquisitor] binary: {exe}");
    }
    let mut ok = true;
    if mode == PassiveMode::Both {
        eprintln!(
            "{}",
            pick(
                "warning: mode both — shim audit plus wrapper: duplicated work, one mode is usually enough.",
                "warning: режим both — аудит шима плюс враппер: двойная работа, обычно достаточно одного."
            )
        );
    }
    if matches!(mode, PassiveMode::Wrapper | PassiveMode::Both) {
        ok = do_install_wrapper(&exe) && ok;
    }
    if matches!(mode, PassiveMode::Shim | PassiveMode::Both) {
        ok = do_install_shim(&exe) && ok;
    }
    if !ok {
        return 1;
    }
    eprintln!(
        "{}",
        pick(
            "[rust-inquisitor] ✅ passive mode enabled. Undo: rust-inquisitor uninstall-passive",
            "[rust-inquisitor] ✅ пассивный режим включён. Откат: rust-inquisitor uninstall-passive"
        )
    );
    0
}

pub(crate) fn uninstall_passive(args: &[String]) -> i32 {
    let (mode, binary) = match parse_passive_args(args, PassiveMode::Both) {
        Ok(v) => v,
        Err(bad) => return passive_usage_error(&bad, "uninstall-passive"),
    };
    let mut ok = true;
    if matches!(mode, PassiveMode::Wrapper | PassiveMode::Both) {
        ok = do_uninstall_wrapper(&binary) && ok;
    }
    if matches!(mode, PassiveMode::Shim | PassiveMode::Both) {
        ok = do_uninstall_shim() && ok;
    }
    if !ok {
        return 1;
    }
    eprintln!(
        "{}",
        pick(
            "[rust-inquisitor] ✅ passive mode removed. Restart your shell (shim mode).",
            "[rust-inquisitor] ✅ пассивный режим снят. Перезапусти шелл (для режима shim)."
        )
    );
    0
}

// ---------- doctor / completions / baseline ----------

pub(crate) fn find_on_path(exe: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    env::split_paths(&path_var)
        .map(|d| d.join(exe))
        .find(|c| c.is_file())
}

/// Original path a crab backup belongs to: strip the backup suffix.
pub(crate) fn crab_original_path(bak: &Path) -> PathBuf {
    let name = bak
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let orig = name
        .strip_suffix(".rust-inquisitor-crab.bak")
        .unwrap_or(&name);
    bak.with_file_name(orig)
}

/// Recursively collect crab backups under `dir`, skipping target/ and .git/.
pub(crate) fn collect_crab_backups(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name != "target" && name != ".git" {
                collect_crab_backups(&path, out);
            }
        } else if path
            .file_name()
            .map(|n| n.to_string_lossy().ends_with(".rust-inquisitor-crab.bak"))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

/// `rust-inquisitor crab [--finish]` — show the crab's damage in this
/// project (eaten files and their byte-exact backups). Restoring is
/// deliberately manual, one `mv` at a time (the commands are printed);
/// `--finish` accepts the damage by deleting the backups for good.
pub(crate) fn crab_command(args: &[String]) -> i32 {
    if args.iter().any(|a| a != "--finish") {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] usage: rust-inquisitor crab [--finish]",
                "[rust-inquisitor] использование: rust-inquisitor crab [--finish]"
            )
        );
        return EXIT_BLOCKED_WARNINGS;
    }
    let finish = args.iter().any(|a| a == "--finish");
    let manifest_dir = find_manifest_dir(&[]);
    let mut baks: Vec<PathBuf> = Vec::new();
    collect_crab_backups(&manifest_dir, &mut baks);
    baks.sort();
    let rel = |p: &Path| {
        p.strip_prefix(&manifest_dir)
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    };
    if baks.is_empty() {
        println!(
            "{}",
            pick(
                "[rust-inquisitor] 🦀 no crab damage found in this project — the crab is hungry.",
                "[rust-inquisitor] 🦀 повреждений от краба не нашлось — краб голоден."
            )
        );
        return 0;
    }
    if finish {
        let mut done = 0usize;
        for bak in &baks {
            if std::fs::remove_file(bak).is_ok() {
                done += 1;
                println!(
                    "{}",
                    pick(
                        &format!("🦀 finished off: {}", rel(bak)),
                        &format!("🦀 добито: {}", rel(bak))
                    )
                );
            }
        }
        println!(
            "{}",
            pick(
                &format!(
                    "🦀 done: {done} backup(s) deleted — the damage stays. The crab salutes you."
                ),
                &format!("🦀 готово: удалено копий: {done} — повреждения остаются. Краб салютует.")
            )
        );
        return 0;
    }
    for bak in &baks {
        let orig = crab_original_path(bak);
        println!(
            "{}",
            pick(
                &format!(
                    "🦀 {} (backup: {}) — restore: mv {} {}",
                    rel(&orig),
                    rel(bak),
                    bak.display(),
                    orig.display()
                ),
                &format!(
                    "🦀 {} (копия: {}) — вернуть: mv {} {}",
                    rel(&orig),
                    rel(bak),
                    bak.display(),
                    orig.display()
                )
            )
        );
    }
    println!(
        "{}",
        pick(
            &format!(
                "🦀 {} damaged file(s). Restore each by hand, or accept the damage: rust-inquisitor crab --finish",
                baks.len()
            ),
            &format!(
                "🦀 повреждённых файлов: {}. Верни каждый вручную или прими повреждения: rust-inquisitor crab --finish",
                baks.len()
            )
        )
    );
    0
}

/// `rust-inquisitor kraken` — pre-flight full sweep: all-features/
/// all-targets check, strict clippy and docs, aggregated into one verdict.
/// Kraken only inspects: it never runs the user's command, never bites
/// (no crab) and writes no baseline. Findings from every phase are
/// deduplicated by fingerprint before counting.
pub(crate) fn kraken_command(
    rest: &[String],
    cargo_cmd: &Path,
    allow_cli: bool,
    github_cli: bool,
    sarif: Option<PathBuf>,
) -> i32 {
    let manifest_dir = find_manifest_dir(rest);
    let (_, pcfg) = load_project_config(&manifest_dir);
    let allow_warnings = resolve_allow_warnings(allow_cli, &pcfg);
    let github = resolve_github(github_cli, &pcfg);
    let baseline = if env_flag("RUST_INQUISITOR_NO_BASELINE") {
        None
    } else {
        load_baseline(&baseline_path_for(&manifest_dir))
    };
    // Forward `--manifest-path` to every phase (the manifest directory is
    // re-derived from each phase's own args inside run_audit).
    let mut forward: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < rest.len() {
        if rest[i] == "--manifest-path" && i + 1 < rest.len() {
            forward.push(rest[i].clone());
            forward.push(rest[i + 1].clone());
            i += 2;
            continue;
        }
        if rest[i].starts_with("--manifest-path=") {
            forward.push(rest[i].clone());
        }
        i += 1;
    }
    let mut phases: Vec<(&str, Vec<String>)> = vec![
        ("check", vec!["--all-features".to_string()]),
        ("clippy", Vec::new()),
        ("doc", vec!["--no-deps".to_string()]),
    ];
    for (_, phase_rest) in &mut phases {
        phase_rest.extend(forward.iter().cloned());
    }
    let mut total_errors = 0usize;
    let mut all_fps: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (idx, (sub, phase_rest)) in phases.iter().enumerate() {
        let phase_opts = AuditOptions {
            allow_warnings,
            quiet: false,
            strict: true,
            github,
            sarif: if idx == 0 { sarif.clone() } else { None },
            no_unsafe: true,
            panic_override: None,
            max_seconds: None,
        };
        let (label_en, label_ru) = match *sub {
            "check" => (
                "check (all features, all targets)",
                "check (все опции, все цели)",
            ),
            "clippy" => ("clippy (strict)", "clippy (строгий)"),
            _ => ("doc (no deps)", "doc (без зависимостей)"),
        };
        eprintln!(
            "{}",
            pick(
                &format!("🐙 kraken {}/3: {} — running…", idx + 1, label_en),
                &format!("🐙 кракен {}/3: {} — запускаю…", idx + 1, label_ru)
            )
        );
        let r = run_audit(sub, phase_rest, &phase_opts, cargo_cmd, baseline.as_ref());
        total_errors += r.errors;
        all_fps.extend(r.fingerprints);
        eprintln!(
            "{}",
            pick(
                &format!(
                    "   -> errors: {}, warnings: {}, known: {}",
                    r.errors, r.warnings, r.known_warnings
                ),
                &format!(
                    "   -> ошибок: {}, предупреждений: {}, известных: {}",
                    r.errors, r.warnings, r.known_warnings
                )
            )
        );
    }
    let known = all_fps
        .iter()
        .filter(|fp| {
            baseline
                .as_ref()
                .is_some_and(|set| set.contains(fp.as_str()))
        })
        .count();
    let blocking = all_fps.len() - known;
    if total_errors > 0 {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🐙 kraken: errors found ({total_errors} phase hit(s)) — the beast is displeased. Build blocked."
                ),
                &format!(
                    "[rust-inquisitor] 🐙 кракен: найдены ошибки (задетых фаз: {total_errors}) — зверь недоволен. Сборка заблокирована."
                )
            )
        );
        return EXIT_FATAL;
    }
    if blocking > 0 && !allow_warnings {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🐙 kraken: warnings: {blocking} (known: {known}) — blocked."
                ),
                &format!(
                    "[rust-inquisitor] 🐙 кракен: предупреждений: {blocking} (известных: {known}) — заблокировано."
                )
            )
        );
        return EXIT_BLOCKED_WARNINGS;
    }
    eprintln!(
        "{}",
        pick(
            &format!(
                "[rust-inquisitor] 🐙 kraken: all clear (known warnings: {known}) — the beast nods approvingly."
            ),
            &format!(
                "[rust-inquisitor] 🐙 кракен: чисто (известных предупреждений: {known}) — зверь одобрительно кивает."
            )
        )
    );
    0
}

/// Parse a cargo/clippy `--fix` report: lines like
/// `Fixed src/main.rs (2 fixes)`. Returns (unique files, total fixes).
pub(crate) fn parse_fixed_report(text: &str) -> (Vec<String>, usize) {
    let mut files: Vec<String> = Vec::new();
    let mut fixes = 0usize;
    for line in text.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("Fixed ") else {
            continue;
        };
        let name = rest.split_whitespace().next().unwrap_or("");
        if !name.is_empty() && !files.iter().any(|f| f == name) {
            files.push(name.to_string());
        }
        if let Some(open) = rest.rfind('(')
            && let Some(close) = rest.rfind(')')
            && close > open
            && let Some(n) = rest[open + 1..close].split_whitespace().next()
            && let Ok(v) = n.parse::<usize>()
        {
            fixes += v;
        }
    }
    (files, fixes)
}

/// Run one axe pass (`cargo fix` or `cargo clippy --fix`) and count what it cut.
fn axe_pass(cargo_cmd: &Path, sub: &str, forward: &[String]) -> (Vec<String>, usize) {
    let mut cmd = Command::new(cargo_cmd);
    cmd.arg(sub);
    if sub == "clippy" {
        cmd.arg("--fix");
    }
    cmd.args([
        "--allow-dirty",
        "--allow-no-vcs",
        "--all-targets",
        "--all-features",
    ]);
    cmd.args(forward);
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    match cmd.output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stderr).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stdout));
            parse_fixed_report(&text)
        }
        Err(_) => (Vec::new(), 0),
    }
}

/// Byte-exact snapshot of every `.rs` file under `root` (`target/` and
/// `.git/` skipped) — the blindfold for the axe's dry-run.
fn snapshot_rs_tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if name != "target" && name != ".git" {
                    dirs.push(path);
                }
            } else if path.extension().is_some_and(|e| e == "rs")
                && let Ok(bytes) = std::fs::read(&path)
            {
                out.push((path, bytes));
            }
        }
    }
    out
}

/// Put a dry-run snapshot back, byte for byte.
fn restore_rs_snapshot(snapshot: &[(PathBuf, Vec<u8>)]) {
    for (path, bytes) in snapshot {
        let _ = std::fs::write(path, bytes);
    }
}

/// `rust-inquisitor fix` — 🪓 the axe: apply machine-applicable fixes
/// (`cargo fix` + `cargo clippy --fix`), then re-audit (strict clippy) and
/// report what was cut. Anything without a machine fix stays for hands.
pub(crate) fn fix_command(
    rest: &[String],
    cargo_cmd: &Path,
    allow_cli: bool,
    github_cli: bool,
    sarif: Option<PathBuf>,
) -> i32 {
    let manifest_dir = find_manifest_dir(rest);
    let (_, pcfg) = load_project_config(&manifest_dir);
    let allow_warnings = resolve_allow_warnings(allow_cli, &pcfg);
    let github = resolve_github(github_cli, &pcfg);
    let dry_run = rest.iter().any(|a| a == "--dry-run");
    // Forward `--manifest-path` to the axe passes and the final audit.
    let mut forward: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < rest.len() {
        if rest[i] == "--manifest-path" && i + 1 < rest.len() {
            forward.push(rest[i].clone());
            forward.push(rest[i + 1].clone());
            i += 2;
            continue;
        }
        if rest[i].starts_with("--manifest-path=") {
            forward.push(rest[i].clone());
        }
        i += 1;
    }
    eprintln!(
        "{}",
        pick(
            "🪓 axe: swinging (cargo fix + clippy --fix)…",
            "🪓 секира: замахиваюсь (cargo fix + clippy --fix)…"
        )
    );
    // 🪚 Dry-run: snapshot first — the swing below is real, and the restore
    // right after it puts every byte back. The count is the true one.
    let snapshot = if dry_run {
        snapshot_rs_tree(&manifest_dir)
    } else {
        Vec::new()
    };
    let (mut all_files, mut fixes) = axe_pass(cargo_cmd, "fix", &forward);
    let (files2, fixes2) = axe_pass(cargo_cmd, "clippy", &forward);
    fixes += fixes2;
    for f in files2 {
        if !all_files.contains(&f) {
            all_files.push(f);
        }
    }
    if dry_run {
        restore_rs_snapshot(&snapshot);
        eprintln!(
            "{}",
            pick(
                &format!(
                    "🪚 axe --dry-run: would apply {fixes} fix(es) in {} file(s) — nothing was changed. Run `rust-inquisitor fix` to swing for real.",
                    all_files.len()
                ),
                &format!(
                    "🪚 секира вслепую: применилось бы исправлений: {fixes} в файлах: {} — ничего не изменено. Запусти `rust-inquisitor fix` для настоящего удара.",
                    all_files.len()
                )
            )
        );
        return 0;
    }
    eprintln!(
        "{}",
        pick(
            &format!(
                "🪓 axe: applied {fixes} fix(es) in {} file(s).",
                all_files.len()
            ),
            &format!(
                "🪓 секира: применено исправлений: {fixes} в файлах: {}.",
                all_files.len()
            )
        )
    );
    let baseline = if env_flag("RUST_INQUISITOR_NO_BASELINE") {
        None
    } else {
        load_baseline(&baseline_path_for(&manifest_dir))
    };
    let opts = AuditOptions {
        allow_warnings,
        quiet: false,
        strict: true,
        github,
        sarif,
        no_unsafe: true,
        panic_override: None,
        max_seconds: None,
    };
    let r = run_audit("clippy", &forward, &opts, cargo_cmd, baseline.as_ref());
    if r.errors > 0 {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🪓 axe: still bleeding — errors: {}.",
                    r.errors
                ),
                &format!(
                    "[rust-inquisitor] 🪓 секира: всё ещё кровоточит — ошибок: {}.",
                    r.errors
                )
            )
        );
        return EXIT_FATAL;
    }
    if r.warnings > 0 && !allow_warnings {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🪓 axe: warnings remain: {} (known: {}) — the rest needs hands, not the axe.",
                    r.warnings, r.known_warnings
                ),
                &format!(
                    "[rust-inquisitor] 🪓 секира: остались предупреждения: {} (известных: {}) — остальное чинится руками, не секирой.",
                    r.warnings, r.known_warnings
                )
            )
        );
        return EXIT_BLOCKED_WARNINGS;
    }
    eprintln!(
        "{}",
        pick(
            "[rust-inquisitor] 🪓 axe: clean cut — no errors, no blocking warnings.",
            "[rust-inquisitor] 🪓 секира: чистый срез — ошибок нет, блокирующих предупреждений нет."
        )
    );
    0
}

/// `rust-inquisitor ratchet` — 🧊 a ceiling on blocking warnings that only
/// tightens. `--set` records the current count (refusing to raise it without
/// `--force`); normal audits then pass at/under the ceiling and block above
/// it. Bare `ratchet` shows ceiling vs current; `--clear` removes the file.
pub(crate) fn ratchet_command(rest: &[String], cargo_cmd: &Path) -> i32 {
    let set = rest.iter().any(|a| a == "--set");
    let force = rest.iter().any(|a| a == "--force");
    let clear = rest.iter().any(|a| a == "--clear");
    // Audit args: everything that is not one of our own flags.
    let audit_args: Vec<String> = rest
        .iter()
        .filter(|a| !matches!(a.as_str(), "--set" | "--force" | "--clear"))
        .cloned()
        .collect();
    let manifest_dir = find_manifest_dir(&audit_args);
    let path = ratchet_path_for(&manifest_dir);
    if clear {
        let existed = path.exists();
        let _removed = existed && std::fs::remove_file(&path).is_ok();
        eprintln!(
            "{}",
            pick(
                if existed {
                    "🧊 ratchet removed — the ceiling is gone (by hand)."
                } else {
                    "🧊 no ratchet to remove."
                },
                if existed {
                    "🧊 храповик снят — потолка больше нет (вручную)."
                } else {
                    "🧊 храповика нет — снимать нечего."
                }
            )
        );
        return 0;
    }
    let (_, pcfg) = load_project_config(&manifest_dir);
    let strict = resolve_strict(false, &pcfg);
    let allow_warnings = resolve_allow_warnings(false, &pcfg);
    let baseline = if env_flag("RUST_INQUISITOR_NO_BASELINE") {
        None
    } else {
        load_baseline(&baseline_path_for(&manifest_dir))
    };
    let opts = AuditOptions {
        allow_warnings,
        quiet: false,
        strict,
        github: false,
        sarif: None,
        no_unsafe: true,
        panic_override: None,
        max_seconds: None,
    };
    let r = run_audit("check", &audit_args, &opts, cargo_cmd, baseline.as_ref());
    let ceiling = load_ratchet(&path);
    if r.errors > 0 {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🧊 ratchet: errors: {} — no ceiling while bleeding. Fix errors first.",
                    r.errors
                ),
                &format!(
                    "[rust-inquisitor] 🧊 храповик: ошибок: {} — с кровотечением потолок не ставят. Сначала ошибки.",
                    r.errors
                )
            )
        );
        return EXIT_FATAL;
    }
    if set {
        if let Some(c) = ceiling
            && r.warnings > c
            && !force
        {
            eprintln!(
                "{}",
                pick(
                    &format!(
                        "[rust-inquisitor] 🧊 ratchet: {} warning(s) is above the ceiling {} — refusing to raise it (use --force if you really mean it).",
                        r.warnings, c
                    ),
                    &format!(
                        "[rust-inquisitor] 🧊 храповик: {} предупреждений выше потолка {} — поднимать отказываюсь (нужен --force, если правда надо).",
                        r.warnings, c
                    )
                )
            );
            return EXIT_BLOCKED_WARNINGS;
        }
        return match std::fs::write(&path, format!("{}\n", r.warnings)) {
            Ok(()) => {
                eprintln!(
                    "{}",
                    pick(
                        &format!(
                            "[rust-inquisitor] 🧊 ratchet set: ceiling = {} blocking warning(s). It only tightens from here.",
                            r.warnings
                        ),
                        &format!(
                            "[rust-inquisitor] 🧊 храповик установлен: потолок = {} блокирующих предупреждений. Дальше — только вниз.",
                            r.warnings
                        )
                    )
                );
                0
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    pick(
                        &format!(
                            "[rust-inquisitor] 🧊 ratchet: cannot write {}: {e}",
                            path.display()
                        ),
                        &format!(
                            "[rust-inquisitor] 🧊 храповик: не могу записать {}: {e}",
                            path.display()
                        )
                    )
                );
                EXIT_BLOCKED_WARNINGS
            }
        };
    }
    match ceiling {
        Some(c) if r.warnings > c => {
            eprintln!(
                "{}",
                pick(
                    &format!(
                        "[rust-inquisitor] 🧊 ratchet: ceiling {c}, current {} — OVER. Blocked.",
                        r.warnings
                    ),
                    &format!(
                        "[rust-inquisitor] 🧊 храповик: потолок {c}, сейчас {} — ПРЕВЫШЕН. Заблокировано.",
                        r.warnings
                    )
                )
            );
            EXIT_BLOCKED_WARNINGS
        }
        Some(c) => {
            eprintln!(
                "{}",
                pick(
                    &format!(
                        "[rust-inquisitor] 🧊 ratchet: ceiling {c}, current {} — within limits. (ratchet --set to tighten, --clear to remove)",
                        r.warnings
                    ),
                    &format!(
                        "[rust-inquisitor] 🧊 храповик: потолок {c}, сейчас {} — в пределах. (ratchet --set — ужесточить, --clear — снять)",
                        r.warnings
                    )
                )
            );
            0
        }
        None => {
            eprintln!(
                "{}",
                pick(
                    &format!(
                        "[rust-inquisitor] 🧊 ratchet: not set (current blocking warnings: {}). Run `ratchet --set` to lock this ceiling.",
                        r.warnings
                    ),
                    &format!(
                        "[rust-inquisitor] 🧊 храповик: не установлен (сейчас блокирующих предупреждений: {}). Запусти `ratchet --set`, чтобы зафиксировать потолок.",
                        r.warnings
                    )
                )
            );
            0
        }
    }
}

/// Aggregate (file, known) warning sightings into per-file sin counts:
/// (file, blocking, known), worst first (total desc, blocking desc, name).
pub(crate) fn aggregate_sins(findings: &[(String, bool)]) -> Vec<(String, usize, usize)> {
    let mut rows: Vec<(String, usize, usize)> = Vec::new();
    for (file, known) in findings {
        if let Some(row) = rows.iter_mut().find(|r| &r.0 == file) {
            if *known {
                row.2 += 1;
            } else {
                row.1 += 1;
            }
        } else if *known {
            rows.push((file.clone(), 0, 1));
        } else {
            rows.push((file.clone(), 1, 0));
        }
    }
    rows.sort_by(|a, b| {
        (b.1 + b.2)
            .cmp(&(a.1 + a.2))
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.0.cmp(&b.0))
    });
    rows
}

/// Heat bar for the map of sins: `count` scaled to at most 24 blocks.
pub(crate) fn heat_bar(count: usize, max: usize) -> String {
    if count == 0 || max == 0 {
        return String::new();
    }
    let width = (count * 24).div_ceil(max).clamp(1, 24);
    "█".repeat(width)
}

/// `rust-inquisitor map` — 🗺️ the map of sins: one quiet audit rendered as
/// a per-file heat list (blocking warnings vs baseline-known marked).
/// Inspection only: it prints the map (errors are still reported fatal);
/// warnings on the map do not block by themselves.
pub(crate) fn map_command(
    rest: &[String],
    cargo_cmd: &Path,
    allow_cli: bool,
    github_cli: bool,
) -> i32 {
    let manifest_dir = find_manifest_dir(rest);
    let (_, pcfg) = load_project_config(&manifest_dir);
    let allow_warnings = resolve_allow_warnings(allow_cli, &pcfg);
    let github = resolve_github(github_cli, &pcfg);
    let baseline = if env_flag("RUST_INQUISITOR_NO_BASELINE") {
        None
    } else {
        load_baseline(&baseline_path_for(&manifest_dir))
    };
    let opts = AuditOptions {
        allow_warnings,
        quiet: true,
        strict: resolve_strict(false, &pcfg),
        github,
        sarif: None,
        no_unsafe: true,
        panic_override: None,
        max_seconds: None,
    };
    let r = run_audit("check", rest, &opts, cargo_cmd, baseline.as_ref());
    let rows = aggregate_sins(&r.warning_files);
    if rows.is_empty() && r.errors == 0 {
        eprintln!(
            "{}",
            pick(
                "🗺️ map of sins: spotless — no warnings in any file.",
                "🗺️ карта грехов: чисто — предупреждений нет ни в одном файле.",
            )
        );
        return 0;
    }
    let max = rows.iter().map(|row| row.1 + row.2).max().unwrap_or(0);
    eprintln!(
        "{}",
        pick(
            "🗺️ map of sins (worst first):",
            "🗺️ карта грехов (худшие сверху):",
        )
    );
    for (file, blocking, known) in &rows {
        let total = blocking + known;
        let shown = if file.is_empty() {
            "(cargo)"
        } else {
            file.as_str()
        };
        eprintln!(
            "  {} {:>3}  {} [blocking: {}, known: {}]",
            heat_bar(total, max),
            total,
            shown,
            blocking,
            known
        );
    }
    eprintln!(
        "{}",
        pick(
            &format!(
                "[rust-inquisitor] 🗺️ map: {} file(s) affected, {} blocking + {} known warning(s).",
                rows.len(),
                r.warnings,
                r.known_warnings
            ),
            &format!(
                "[rust-inquisitor] 🗺️ карта: пострадало файлов: {}, блокирующих предупреждений: {}, известных: {}.",
                rows.len(),
                r.warnings,
                r.known_warnings
            )
        )
    );
    if r.errors > 0 {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🗺️ map: errors: {} — the map is drawn over a crime scene.",
                    r.errors
                ),
                &format!(
                    "[rust-inquisitor] 🗺️ карта: ошибок: {} — карта нарисована поверх места преступления.",
                    r.errors
                )
            )
        );
        return EXIT_FATAL;
    }
    0
}

/// Does a finding pass the loupe's filters? The query matches code, file or
/// message (case-insensitive substring); the code filter and the file
/// filter must match on top of that.
pub(crate) fn grep_finding_matches(
    f: &AuditFinding,
    query: &str,
    codes: &[String],
    file_filter: &str,
) -> bool {
    if !file_filter.is_empty() && !path_matches(&f.file, file_filter) {
        return false;
    }
    if !codes.is_empty()
        && !codes.iter().any(|c| {
            f.code
                .to_ascii_lowercase()
                .contains(&c.to_ascii_lowercase())
        })
    {
        return false;
    }
    if query.is_empty() {
        return true;
    }
    let q = query.to_ascii_lowercase();
    f.code.to_ascii_lowercase().contains(&q)
        || f.file.to_ascii_lowercase().contains(&q)
        || f.message.to_ascii_lowercase().contains(&q)
}

/// `rust-inquisitor grep <query> [--code LINT]... [--file PATH] [--clippy]`
/// — 🔍 the loupe: one quiet audit, but only the findings you named are
/// shown (by lint code, by file, or by a word in the message). Matched
/// unknown warnings block (exit 2); baseline-known ones are marked;
/// project errors stay fatal (101) whatever the lens.
pub(crate) fn grep_command(
    rest: &[String],
    cargo_cmd: &Path,
    allow_cli: bool,
    github_cli: bool,
) -> i32 {
    let mut query = String::new();
    let mut codes: Vec<String> = Vec::new();
    let mut file_filter = String::new();
    let mut clippy = false;
    let mut audit_args: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < rest.len() {
        let a = &rest[i];
        if a == "--code" || a == "--file" {
            let Some(v) = rest.get(i + 1) else {
                eprintln!(
                    "{}",
                    pick(
                        "[rust-inquisitor] 🔍 usage: rust-inquisitor grep <query> [--code LINT] [--file PATH] [--clippy] [--manifest-path=P]",
                        "[rust-inquisitor] 🔍 использование: rust-inquisitor grep <запрос> [--code LINT] [--file PATH] [--clippy] [--manifest-path=P]",
                    )
                );
                return EXIT_BLOCKED_WARNINGS;
            };
            if a == "--code" {
                codes.push(v.clone());
            } else {
                file_filter = v.clone();
            }
            i += 2;
        } else if let Some(v) = a.strip_prefix("--code=") {
            codes.push(v.to_string());
            i += 1;
        } else if let Some(v) = a.strip_prefix("--file=") {
            file_filter = v.to_string();
            i += 1;
        } else if a == "--manifest-path" {
            audit_args.push(a.clone());
            if let Some(v) = rest.get(i + 1) {
                audit_args.push(v.clone());
                i += 2;
            } else {
                i += 1;
            }
        } else if a == "--clippy" {
            clippy = true;
            i += 1;
        } else if a.starts_with('-') {
            audit_args.push(a.clone());
            i += 1;
        } else if query.is_empty() {
            query = a.clone();
            i += 1;
        } else {
            query.push(' ');
            query.push_str(a);
            i += 1;
        }
    }
    if query.is_empty() && codes.is_empty() && file_filter.is_empty() {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] 🔍 usage: rust-inquisitor grep <query> [--code LINT] [--file PATH] [--clippy] [--manifest-path=P]",
                "[rust-inquisitor] 🔍 использование: rust-inquisitor grep <запрос> [--code LINT] [--file PATH] [--clippy] [--manifest-path=P]",
            )
        );
        return EXIT_BLOCKED_WARNINGS;
    }
    let manifest_dir = find_manifest_dir(&audit_args);
    let (_, pcfg) = load_project_config(&manifest_dir);
    let allow_warnings = resolve_allow_warnings(allow_cli, &pcfg);
    let github = resolve_github(github_cli, &pcfg);
    let baseline = if env_flag("RUST_INQUISITOR_NO_BASELINE") {
        None
    } else {
        load_baseline(&baseline_path_for(&manifest_dir))
    };
    let opts = AuditOptions {
        allow_warnings,
        quiet: true,
        strict: resolve_strict(false, &pcfg),
        github,
        sarif: None,
        no_unsafe: true,
        panic_override: None,
        max_seconds: None,
    };
    let r = run_audit(
        if clippy { "clippy" } else { "check" },
        &audit_args,
        &opts,
        cargo_cmd,
        baseline.as_ref(),
    );
    let matched: Vec<&AuditFinding> = r
        .findings
        .iter()
        .filter(|f| grep_finding_matches(f, &query, &codes, &file_filter))
        .collect();
    if matched.is_empty() {
        if r.errors > 0 {
            eprintln!(
                "{}",
                pick(
                    &format!(
                        "[rust-inquisitor] 🔍 loupe: no matches — but the project has {} error(s). Fatal regardless.",
                        r.errors
                    ),
                    &format!(
                        "[rust-inquisitor] 🔍 лупа: совпадений нет — но в проекте ошибок: {}. Фатально в любом случае.",
                        r.errors
                    )
                )
            );
            return EXIT_FATAL;
        }
        if r.exit_code != 0 {
            return r.exit_code;
        }
        eprintln!(
            "{}",
            pick(
                "🔍 loupe: nothing found — clean under the lens.",
                "🔍 лупа: ничего не найдено — под линзой чисто.",
            )
        );
        return 0;
    }
    let mut blocking = 0usize;
    for f in &matched {
        if !f.is_error && !f.known {
            blocking += 1;
        }
        let shown_file = if f.file.is_empty() {
            "(cargo)"
        } else {
            f.file.as_str()
        };
        let loc = match (f.line, f.col) {
            (Some(l), Some(c)) => format!("{shown_file}:{l}:{c}"),
            (Some(l), None) => format!("{shown_file}:{l}"),
            _ => shown_file.to_string(),
        };
        let code = if f.code.is_empty() {
            "-"
        } else {
            f.code.as_str()
        };
        let level = if f.is_error {
            "fatal error"
        } else if f.known || allow_warnings {
            "warning"
        } else {
            "error"
        };
        let tag = if f.known { " [known]" } else { "" };
        eprintln!("{level} [{code}] {loc} {}{tag}", f.message);
    }
    eprintln!(
        "{}",
        pick(
            &format!(
                "[rust-inquisitor] 🔍 loupe: {} matching finding(s), {} blocking.",
                matched.len(),
                blocking
            ),
            &format!(
                "[rust-inquisitor] 🔍 лупа: совпадений: {}, блокирующих: {}.",
                matched.len(),
                blocking
            )
        )
    );
    if r.errors > 0 {
        return EXIT_FATAL;
    }
    if blocking > 0 && !allow_warnings {
        return EXIT_BLOCKED_WARNINGS;
    }
    0
}

/// Parse `cargo metadata` JSON into (name, version) package pairs, scanning
/// the top-level objects of the "packages" array (zero dependencies, so no
/// JSON parser — just brace counting outside strings).
pub(crate) fn parse_metadata_packages(json: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(start) = json.find("\"packages\":[") else {
        return out;
    };
    let bytes = json.as_bytes();
    let mut i = start + "\"packages\":[".len();
    let mut depth = 0usize;
    let mut obj_start: Option<usize> = None;
    let mut in_str = false;
    let mut esc = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => {
                if depth == 0 {
                    obj_start = Some(i);
                }
                depth += 1;
            }
            b'}' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
                if depth == 0
                    && let Some(s) = obj_start.take()
                {
                    let obj = &json[s..=i];
                    if let (Some(n), Some(v)) = (
                        json_string_field(obj, "name"),
                        json_string_field(obj, "version"),
                    ) {
                        out.push((n, v));
                    }
                }
            }
            b']' if depth == 0 => break,
            _ => {}
        }
        i += 1;
    }
    out
}

/// Packages present in more than one distinct version: (name, versions),
/// sorted by name, versions sorted.
pub(crate) fn duplicate_packages(packages: &[(String, String)]) -> Vec<(String, Vec<String>)> {
    let mut by_name: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for (name, version) in packages {
        let versions = by_name.entry(name.clone()).or_default();
        if !versions.contains(version) {
            versions.push(version.clone());
        }
    }
    let mut out = Vec::new();
    for (name, mut versions) in by_name {
        if versions.len() > 1 {
            versions.sort();
            out.push((name, versions));
        }
    }
    out
}

/// `rust-inquisitor customs` — 📦 the border post: `cargo metadata` is
/// scanned for packages living in several versions at once. Any duplicate
/// is a sin: listed, and the build blocks (exit 2).
pub(crate) fn customs_command(rest: &[String], cargo_cmd: &Path) -> i32 {
    let mut cmd = Command::new(cargo_cmd);
    cmd.arg("metadata")
        .arg("--format-version")
        .arg("1")
        .args(rest)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let out = match cmd.output() {
        Ok(o) => o,
        Err(e) => {
            eprintln!(
                "{}",
                pick(
                    &format!("[rust-inquisitor] 📦 customs: failed to launch cargo metadata: {e}"),
                    &format!("[rust-inquisitor] 📦 таможня: не смог запустить cargo metadata: {e}")
                )
            );
            return EXIT_FATAL;
        }
    };
    if !out.status.success() {
        eprint!("{}", String::from_utf8_lossy(&out.stderr));
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] 📦 customs: cargo metadata failed.",
                "[rust-inquisitor] 📦 таможня: cargo metadata завершился с ошибкой.",
            )
        );
        return EXIT_FATAL;
    }
    let json = String::from_utf8_lossy(&out.stdout).into_owned();
    let packages = parse_metadata_packages(&json);
    if packages.is_empty() {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] 📦 customs: no packages found in metadata.",
                "[rust-inquisitor] 📦 таможня: в metadata пакетов не найдено.",
            )
        );
        return EXIT_FATAL;
    }
    let dups = duplicate_packages(&packages);
    if dups.is_empty() {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 📦 customs: {} package(s), no duplicate versions. The border is clean.",
                    packages.len()
                ),
                &format!(
                    "[rust-inquisitor] 📦 таможня: пакетов: {}, дублей версий нет. Граница чиста.",
                    packages.len()
                )
            )
        );
        return 0;
    }
    eprintln!(
        "{}",
        pick(
            "📦 customs: the same package in several versions at once:",
            "📦 таможня: один и тот же пакет сразу в нескольких версиях:",
        )
    );
    for (name, versions) in &dups {
        eprintln!("  {name}: {}", versions.join(", "));
    }
    eprintln!(
        "{}",
        pick(
            &format!(
                "[rust-inquisitor] 📦 customs: {} package(s) duplicated — blocked. Pin one version.",
                dups.len()
            ),
            &format!(
                "[rust-inquisitor] 📦 таможня: пакетов-дублей: {} — заблокировано. Оставь одну версию.",
                dups.len()
            )
        )
    );
    EXIT_BLOCKED_WARNINGS
}

/// Parse a `YYYY-MM-DD` date.
pub(crate) fn parse_ymd(s: &str) -> Option<(i32, u32, u32)> {
    let mut parts = s.trim().split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, d))
}

/// True when `today` is strictly past `expires` (amnesty dies after its date).
pub(crate) fn ymd_expired(expires: (i32, u32, u32), today: (i32, u32, u32)) -> bool {
    today > expires
}

/// Civil date (y, m, d) from days since 1970-01-01 (Hinnant's algorithm).
pub(crate) fn civil_from_days(z_in: i64) -> (i32, u32, u32) {
    let z = z_in + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = if m <= 2 { y + 1 } else { y };
    (year as i32, m, d)
}

pub(crate) fn today_ymd() -> (i32, u32, u32) {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    civil_from_days(days)
}

/// Baseline amnesty expiry: env `RUST_INQUISITOR_BASELINE_EXPIRES=YYYY-MM-DD`
/// wins, else the sidecar `<baseline>.expires` file holding the date.
pub(crate) fn baseline_expired(path: &Path) -> bool {
    let raw = env::var("RUST_INQUISITOR_BASELINE_EXPIRES")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| std::fs::read_to_string(format!("{}.expires", path.display())).ok());
    let Some(raw) = raw else {
        return false;
    };
    let Some(expires) = parse_ymd(&raw) else {
        return false;
    };
    ymd_expired(expires, today_ymd())
}

/// If the line carries an `#[allow(...)]` attribute, return its inner text.
pub(crate) fn allow_attr_of(line: &str) -> Option<String> {
    let idx = line.find("allow(")?;
    let before = &line[..idx];
    if !before.contains("#[") && !before.contains("#![") {
        return None;
    }
    let after = &line[idx + "allow(".len()..];
    Some(after.split(')').next().unwrap_or("").trim().to_string())
}

/// A blanket allow hides everything (`#[allow(warnings)]`).
pub(crate) fn is_blanket_allow(inner: &str) -> bool {
    inner.split(',').any(|p| p.trim() == "warnings")
}

/// Count allow attributes in one source text: (total, blanket).
pub(crate) fn carpet_counts(text: &str) -> (usize, usize) {
    let mut total = 0usize;
    let mut blanket = 0usize;
    for line in text.lines() {
        if line.trim_start().starts_with("//") {
            continue;
        }
        if let Some(inner) = allow_attr_of(line) {
            total += 1;
            if is_blanket_allow(&inner) {
                blanket += 1;
            }
        }
    }
    (total, blanket)
}

/// `rust-inquisitor carpet` — 📏 lift the carpet: list every `#[allow(...)]`
/// hiding warnings in this package's own sources (blanket allows flagged).
pub(crate) fn carpet_command(rest: &[String]) -> i32 {
    let manifest_dir = find_manifest_dir(rest);
    let mut files: Vec<PathBuf> = Vec::new();
    for sub in ["src", "tests", "examples", "benches"] {
        collect_rs_files(&manifest_dir.join(sub), &mut files);
    }
    let build_rs = manifest_dir.join("build.rs");
    if build_rs.is_file() {
        files.push(build_rs);
    }
    files.sort();
    files.dedup();
    let mut rows: Vec<(String, usize, usize)> = Vec::new();
    let mut tot = 0usize;
    let mut tot_blanket = 0usize;
    for path in files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let (total, blanket) = carpet_counts(&text);
        if total > 0 {
            let rel = path
                .strip_prefix(&manifest_dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            rows.push((rel, total, blanket));
            tot += total;
            tot_blanket += blanket;
        }
    }
    if rows.is_empty() {
        eprintln!(
            "{}",
            pick(
                "📏 carpet: nothing hidden — no #[allow] anywhere.",
                "📏 под ковёр: ничего не спрятано — #[allow] нигде нет.",
            )
        );
        return 0;
    }
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    eprintln!(
        "{}",
        pick(
            "📏 under the carpet (worst first):",
            "📏 под ковёр (худшие сверху):",
        )
    );
    for (file, total, blanket) in &rows {
        eprintln!("  {:>3}  {} [blanket: {}]", total, file, blanket);
    }
    eprintln!(
        "{}",
        pick(
            &format!(
                "[rust-inquisitor] 📏 carpet: {tot} allow(s) in {} file(s), {tot_blanket} blanket. Inspection only.",
                rows.len()
            ),
            &format!(
                "[rust-inquisitor] 📏 под ковёр: всего allow: {tot} в файлах: {}, из них blanket: {tot_blanket}. Только осмотр.",
                rows.len()
            )
        )
    );
    0
}

/// Does a diagnostic file path match the user's target path? Either side
/// may be relative or absolute; a suffix match on a path boundary counts.
pub(crate) fn path_matches(entry: &str, target: &str) -> bool {
    let e = entry.replace('\\', "/");
    let t = target.replace('\\', "/");
    if e == t {
        return true;
    }
    let ends = |hay: &str, needle: &str| {
        hay.len() > needle.len()
            && hay.ends_with(needle)
            && hay.as_bytes()[hay.len() - needle.len() - 1] == b'/'
    };
    ends(&e, &t) || ends(&t, &e)
}

/// `rust-inquisitor file <path>` — 🗡️ audit one file only: findings whose
/// path matches, nothing else. Errors elsewhere are reported but cannot be
/// attributed to a file by the audit, so they still come out fatal.
pub(crate) fn file_command(
    rest: &[String],
    cargo_cmd: &Path,
    allow_cli: bool,
    github_cli: bool,
) -> i32 {
    let Some(pos) = rest.iter().position(|a| !a.starts_with('-')) else {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] 🗡️ usage: rust-inquisitor file <path> [--manifest-path=P]",
                "[rust-inquisitor] 🗡️ использование: rust-inquisitor file <path> [--manifest-path=P]",
            )
        );
        return EXIT_BLOCKED_WARNINGS;
    };
    let target = rest[pos].clone();
    let mut audit_args: Vec<String> = rest.to_vec();
    audit_args.remove(pos);
    audit_args.retain(|a| a != "--");
    let manifest_dir = find_manifest_dir(&audit_args);
    let (_, pcfg) = load_project_config(&manifest_dir);
    let allow_warnings = resolve_allow_warnings(allow_cli, &pcfg);
    let github = resolve_github(github_cli, &pcfg);
    let baseline = if env_flag("RUST_INQUISITOR_NO_BASELINE") {
        None
    } else {
        load_baseline(&baseline_path_for(&manifest_dir))
    };
    let opts = AuditOptions {
        allow_warnings,
        quiet: true,
        strict: resolve_strict(false, &pcfg),
        github,
        sarif: None,
        no_unsafe: true,
        panic_override: None,
        max_seconds: None,
    };
    let r = run_audit("check", &audit_args, &opts, cargo_cmd, baseline.as_ref());
    let mine: Vec<(String, bool)> = r
        .warning_files
        .iter()
        .filter(|(f, _)| path_matches(f, &target))
        .cloned()
        .collect();
    let rows = aggregate_sins(&mine);
    let blocking: usize = rows.iter().map(|row| row.1).sum();
    let known: usize = rows.iter().map(|row| row.2).sum();
    if rows.is_empty() && r.errors == 0 {
        eprintln!(
            "{}",
            pick(
                &format!("🗡️ file {target}: clean — no sins in this file."),
                &format!("🗡️ файл {target}: чисто — грехов в этом файле нет."),
            )
        );
        return 0;
    }
    for (file, b, k) in &rows {
        eprintln!("  {} [blocking: {}, known: {}]", file, b, k);
    }
    eprintln!(
        "{}",
        pick(
            &format!("[rust-inquisitor] 🗡️ file {target}: blocking: {blocking}, known: {known}."),
            &format!(
                "[rust-inquisitor] 🗡️ файл {target}: блокирующих: {blocking}, известных: {known}."
            )
        )
    );
    if r.errors > 0 {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🗡️ file: errors: {} somewhere in the project — fatal regardless of file.",
                    r.errors
                ),
                &format!(
                    "[rust-inquisitor] 🗡️ файл: ошибок: {} где-то в проекте — фатально вне зависимости от файла.",
                    r.errors
                )
            )
        );
        return EXIT_FATAL;
    }
    if blocking > 0 && !allow_warnings {
        return EXIT_BLOCKED_WARNINGS;
    }
    0
}

/// Classify one line of foreign cargo output: 0 = other, 1 = warning, 2 = error.
pub(crate) fn sniff_class(line: &str) -> u8 {
    let t = line.trim_start();
    if t.starts_with("error") {
        2
    } else if t.starts_with("warning") {
        1
    } else {
        0
    }
}

/// `rust-inquisitor sniff` — 👃 radio intercept: read foreign (cargo-style)
/// diagnostics from stdin, escalate them like our own (warning → error,
/// error → fatal error), print the stream through and exit 2/101 by findings.
pub(crate) fn sniff_command() -> i32 {
    use std::io::BufRead;
    let stdin = std::io::stdin();
    let mut warnings = 0usize;
    let mut errors = 0usize;
    for line in stdin.lock().lines().map_while(Result::ok) {
        match sniff_class(&line) {
            2 => errors += 1,
            1 => warnings += 1,
            _ => {}
        }
        println!("{}", escalate_line(&line, false));
    }
    eprintln!(
        "{}",
        pick(
            &format!(
                "[rust-inquisitor] 👃 sniff: intercepted {warnings} warning line(s), {errors} error line(s)."
            ),
            &format!(
                "[rust-inquisitor] 👃 радиоперехват: перехвачено строк-предупреждений: {warnings}, строк-ошибок: {errors}."
            )
        )
    );
    if errors > 0 {
        EXIT_FATAL
    } else if warnings > 0 {
        EXIT_BLOCKED_WARNINGS
    } else {
        0
    }
}

/// One next-step hint for the verdict, or None when there is nothing to add.
pub(crate) fn compass_hint(
    errors: usize,
    warnings: usize,
    known: usize,
    ratchet_set: bool,
    crab_backups: usize,
) -> Option<(&'static str, &'static str)> {
    if errors > 0 {
        return None;
    }
    if crab_backups > 0 {
        return Some((
            "🧭 compass: the crab left backups — `rust-inquisitor crab` shows the damage.",
            "🧭 компас: у краба лежат бэкапы — `rust-inquisitor crab` покажет повреждения.",
        ));
    }
    if warnings > 0 && !ratchet_set {
        return Some((
            "🧭 compass: lock the ceiling — `rust-inquisitor ratchet --set`.",
            "🧭 компас: зафиксируй потолок — `rust-inquisitor ratchet --set`.",
        ));
    }
    if warnings > 0 {
        return Some((
            "🧭 compass: try the axe — `rust-inquisitor fix`.",
            "🧭 компас: попробуй секиру — `rust-inquisitor fix`.",
        ));
    }
    if known > 0 {
        return Some((
            "🧭 compass: the baseline can be cleaned — `rust-inquisitor baseline --prune`.",
            "🧭 компас: baseline можно почистить — `rust-inquisitor baseline --prune`.",
        ));
    }
    if !ratchet_set {
        return Some((
            "🧭 compass: spotless — lock the zero with `rust-inquisitor ratchet --set`.",
            "🧭 компас: чисто — зафиксируй ноль: `rust-inquisitor ratchet --set`.",
        ));
    }
    None
}

pub(crate) fn print_compass(manifest_dir: &Path, errors: usize, warnings: usize, known: usize) {
    let ratchet_set = load_ratchet(&ratchet_path_for(manifest_dir)).is_some();
    let mut baks: Vec<PathBuf> = Vec::new();
    collect_crab_backups(&find_workspace_root(manifest_dir), &mut baks);
    if let Some((en, ru)) = compass_hint(errors, warnings, known, ratchet_set, baks.len()) {
        eprintln!("{}", pick(en, ru));
    }
}

/// 🔔 Siren: when the verdict blocks, run the user's hook command
/// (`RUST_INQUISITOR_ON_FAIL`), e.g. a messenger notification. Best-effort:
/// spawn failure or a nonzero hook exit never changes our verdict.
pub(crate) fn fire_on_fail_hook() {
    let Ok(cmd) = env::var("RUST_INQUISITOR_ON_FAIL") else {
        return;
    };
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return;
    }
    let spawned = if cfg!(windows) {
        Command::new("cmd").args(["/C", cmd]).spawn()
    } else {
        Command::new("sh").args(["-c", cmd]).spawn()
    };
    if let Ok(mut child) = spawned {
        let _ = child.wait();
    }
}

pub(crate) fn doctor(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--json") {
        return doctor_json();
    }
    let exe = exe_path_string();
    println!("rust-inquisitor {}", env!("CARGO_PKG_VERSION"));
    if is_russian() {
        println!("язык интерфейса: ru (русский)");
        println!("бинарь: {exe}");
    } else {
        println!("interface language: en (English)");
        println!("binary: {exe}");
    }
    let cargo_exe_name = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    match find_on_path(cargo_exe_name) {
        Some(p) => {
            if is_russian() {
                println!("cargo в PATH: {}", p.display());
            } else {
                println!("cargo on PATH: {}", p.display());
            }
        }
        None => {
            if is_russian() {
                println!("cargo в PATH: НЕ НАЙДЕН");
            } else {
                println!("cargo on PATH: NOT FOUND");
            }
        }
    }

    let mut ours_count = 0usize;
    let mut rustdoc_ours = false;
    match cargo_home_dir() {
        Some(home) => {
            let cfg = home.join("config.toml");
            if is_russian() {
                println!("конфиг cargo: {}", cfg.display());
            } else {
                println!("cargo config: {}", cfg.display());
            }
            let config = std::fs::read_to_string(&cfg).unwrap_or_default();
            for key in WRAPPER_KEYS {
                let (label, is_ours) = match key_state(&config, key, &exe) {
                    KeyState::Free => (
                        if is_russian() {
                            "не задан".to_string()
                        } else {
                            "not set".to_string()
                        },
                        false,
                    ),
                    KeyState::Ours => (
                        if is_russian() {
                            "наш (этот бинарь)".to_string()
                        } else {
                            "ours (this binary)".to_string()
                        },
                        true,
                    ),
                    KeyState::Other(v) => (
                        if is_russian() {
                            format!("чужой: {v}")
                        } else {
                            format!("foreign: {v}")
                        },
                        false,
                    ),
                };
                if is_ours {
                    ours_count += 1;
                }
                println!("  {key}: {label}");
            }
            rustdoc_ours = matches!(key_state(&config, "rustdoc", &exe), KeyState::Ours);
            let rustdoc_label = match key_state(&config, "rustdoc", &exe) {
                KeyState::Free => {
                    if is_russian() {
                        "не задан".to_string()
                    } else {
                        "not set".to_string()
                    }
                }
                KeyState::Ours => {
                    if is_russian() {
                        "наш (этот бинарь)".to_string()
                    } else {
                        "ours (this binary)".to_string()
                    }
                }
                KeyState::Other(v) => {
                    if is_russian() {
                        format!("чужой: {v}")
                    } else {
                        format!("foreign: {v}")
                    }
                }
            };
            println!("  rustdoc: {rustdoc_label}");
        }
        None => {
            if is_russian() {
                println!("конфиг cargo: неизвестен (задай HOME или CARGO_HOME)");
            } else {
                println!("cargo config: unknown (set HOME or CARGO_HOME)");
            }
        }
    }

    match shim_dir() {
        Some(dir) => {
            let link = dir.join("cargo");
            let first_in_path = env::var_os("PATH")
                .and_then(|pv| env::split_paths(&pv).next())
                .is_some_and(|first| first == dir);
            if is_russian() {
                println!(
                    "шим: {} ({})",
                    dir.display(),
                    if first_in_path {
                        "первый в PATH"
                    } else {
                        "не первый в PATH"
                    }
                );
            } else {
                println!(
                    "shim: {} ({})",
                    dir.display(),
                    if first_in_path {
                        "first in PATH"
                    } else {
                        "not first in PATH"
                    }
                );
            }
            match std::fs::read_link(&link) {
                Ok(target) => println!("  {} -> {}", link.display(), target.display()),
                Err(_) => {
                    if link.exists() {
                        if is_russian() {
                            println!("  {} (скопированный бинарь)", link.display());
                        } else {
                            println!("  {} (copied binary)", link.display());
                        }
                    } else if is_russian() {
                        println!("  {} (шима нет)", link.display());
                    } else {
                        println!("  {} (no shim link)", link.display());
                    }
                }
            }
        }
        None => {
            if is_russian() {
                println!("шим: неизвестен (задай HOME)");
            } else {
                println!("shim: unknown (set HOME)");
            }
        }
    }

    let bp = baseline_path_for(&find_manifest_dir(&[]));
    match load_baseline(&bp) {
        Some(set) => {
            if is_russian() {
                println!("baseline: {} ({} отпечатков)", bp.display(), set.len());
            } else {
                println!("baseline: {} ({} fingerprints)", bp.display(), set.len());
            }
        }
        None => {
            if is_russian() {
                println!("baseline: нет ({})", bp.display());
            } else {
                println!("baseline: none ({})", bp.display());
            }
        }
    }

    let (config_path, project_cfg) = load_project_config(&find_manifest_dir(&[]));
    let yes_no = |on: bool| -> &'static str {
        match (is_russian(), on) {
            (true, true) => "да",
            (true, false) => "нет",
            (false, true) => "yes",
            (false, false) => "no",
        }
    };
    if is_russian() {
        println!(
            "окружение: allow-warnings={}, no-touch={}, no-baseline={}, strict={}, github={}, panic-police={}",
            yes_no(env_flag("RUST_INQUISITOR_ALLOW_WARNINGS")),
            yes_no(env_flag("RUST_INQUISITOR_NO_TOUCH")),
            yes_no(env_flag("RUST_INQUISITOR_NO_BASELINE")),
            yes_no(resolve_strict(false, &project_cfg)),
            yes_no(resolve_github(false, &project_cfg)),
            yes_no(
                !env_flag("RUST_INQUISITOR_NO_PANIC_POLICE")
                    && project_cfg.panic_police.unwrap_or(true)
            )
        );
    } else {
        println!(
            "environment: allow-warnings={}, no-touch={}, no-baseline={}, strict={}, github={}, panic-police={}",
            yes_no(env_flag("RUST_INQUISITOR_ALLOW_WARNINGS")),
            yes_no(env_flag("RUST_INQUISITOR_NO_TOUCH")),
            yes_no(env_flag("RUST_INQUISITOR_NO_BASELINE")),
            yes_no(resolve_strict(false, &project_cfg)),
            yes_no(resolve_github(false, &project_cfg)),
            yes_no(
                !env_flag("RUST_INQUISITOR_NO_PANIC_POLICE")
                    && project_cfg.panic_police.unwrap_or(true)
            )
        );
    }

    match &config_path {
        Some(p) => {
            if is_russian() {
                println!("конфиг проекта: {}", p.display());
            } else {
                println!("project config: {}", p.display());
            }
        }
        None => {
            if is_russian() {
                println!("конфиг проекта: нет (дефолт: максимальная строгость)");
            } else {
                println!("project config: none (default: maximum strictness)");
            }
        }
    }

    let rustc_name = if cfg!(windows) { "rustc.exe" } else { "rustc" };
    match find_on_path(rustc_name) {
        Some(p) => println!(
            "rustc --version: {}",
            capture_first_line(&p, &["--version"]).unwrap_or_else(|| "?".to_string())
        ),
        None => println!(
            "rustc --version: {}",
            pick("NOT FOUND on PATH", "не найден в PATH")
        ),
    }
    println!(
        "crab: {}",
        if matches!(crab_mode(&project_cfg), CrabMode::Off) {
            pick("disabled (NO_CRAB / config)", "отключён (NO_CRAB / конфиг)")
        } else {
            pick("armed (~1% per audit)", "взведён (~1% на аудит)")
        }
    );

    println!(
        "rust-analyzer (settings.json): \"rust-analyzer.check.command\": \"rust-inquisitor\", \"rust-analyzer.check.args\": [\"check\"]"
    );

    match ours_count {
        2 if rustdoc_ours => {
            if is_russian() {
                println!(
                    "passive wrapper: АКТИВЕН — оба враппер-ключа и rustdoc указывают на этот бинарь"
                );
            } else {
                println!(
                    "passive wrapper: ACTIVE — both wrapper keys and rustdoc point at this binary"
                );
            }
        }
        2 => {
            if is_russian() {
                println!(
                    "passive wrapper: АКТИВЕН — оба враппер-ключа указывают на этот бинарь (ключ rustdoc не прописан — перезапусти install-passive)"
                );
            } else {
                println!(
                    "passive wrapper: ACTIVE — both wrapper keys point at this binary (rustdoc key not set — rerun install-passive)"
                );
            }
        }
        1 => {
            if is_russian() {
                println!(
                    "passive wrapper: настроен частично (1 из 2 ключей) — добей: rust-inquisitor install-passive"
                );
            } else {
                println!(
                    "passive wrapper: partially configured (1 of 2 keys) — complete it: rust-inquisitor install-passive"
                );
            }
        }
        _ => {
            if is_russian() {
                println!(
                    "passive wrapper: не настроен — включить: rust-inquisitor install-passive"
                );
            } else {
                println!(
                    "passive wrapper: not configured — enable: rust-inquisitor install-passive"
                );
            }
        }
    }
    0
}

/// First line of `prog args...` stdout, when the program runs.
pub(crate) fn capture_first_line(prog: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new(prog).args(args).output().ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(str::to_string)
}

/// Machine-readable `doctor --json` snapshot: version, binary, cargo/rustc
/// paths and versions, wrapper + rustdoc + shim state, effective env.
pub(crate) fn doctor_json() -> i32 {
    fn opt_str(v: &Option<String>) -> String {
        match v {
            Some(s) => format!("\"{}\"", json_escape(s)),
            None => "null".to_string(),
        }
    }
    let exe = exe_path_string();
    let cargo_name = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    let rustc_name = if cfg!(windows) { "rustc.exe" } else { "rustc" };
    let cargo_path = find_on_path(cargo_name).map(|p| p.display().to_string());
    let rustc_path = find_on_path(rustc_name);
    let rustc_version = rustc_path
        .as_ref()
        .and_then(|p| capture_first_line(p, &["--version"]));
    let rustc_path = rustc_path.map(|p| p.display().to_string());
    let (_, project_cfg) = load_project_config(&find_manifest_dir(&[]));
    let (config_dir, config_text) = match cargo_home_dir() {
        Some(home) => {
            let text = std::fs::read_to_string(home.join("config.toml")).unwrap_or_default();
            (Some(home.display().to_string()), text)
        }
        None => (None, String::new()),
    };
    let mut ours = 0usize;
    let mut foreign = 0usize;
    let mut free = 0usize;
    let mut keys_json = String::new();
    for key in WRAPPER_KEYS
        .iter()
        .copied()
        .chain(std::iter::once(RUSTDOC_KEY))
    {
        let (state, value_json) = match key_state(&config_text, key, &exe) {
            KeyState::Ours => {
                ours += 1;
                ("ours", "null".to_string())
            }
            KeyState::Free => {
                free += 1;
                ("free", "null".to_string())
            }
            KeyState::Other(v) => {
                foreign += 1;
                ("foreign", format!("\"{}\"", json_escape(&v)))
            }
        };
        if !keys_json.is_empty() {
            keys_json.push(',');
        }
        keys_json.push_str(&format!(
            "{{\"key\":\"{key}\",\"state\":\"{state}\",\"value\":{value_json}}}"
        ));
    }
    let (shim_present, shim_dir_json) = match shim_dir() {
        Some(d) => (
            d.join("cargo").exists() || d.join("cargo.exe").exists(),
            format!("\"{}\"", json_escape(&d.display().to_string())),
        ),
        None => (false, "null".to_string()),
    };
    let status = if foreign > 0 {
        "foreign-wrapper"
    } else if ours > 0 {
        "passive"
    } else {
        "explicit"
    };
    let mut out = String::new();
    out.push_str(&format!(
        "{{\"version\":\"{}\",\"binary\":\"{}\",\"language\":\"{}\"",
        env!("CARGO_PKG_VERSION"),
        json_escape(&exe),
        if is_russian() { "ru" } else { "en" }
    ));
    out.push_str(&format!(
        ",\"cargo\":{},\"rustc\":{},\"rustc_version\":{}",
        opt_str(&cargo_path),
        opt_str(&rustc_path),
        opt_str(&rustc_version)
    ));
    out.push_str(&format!(
        ",\"wrapper\":{{\"ours\":{ours},\"foreign\":{foreign},\"free\":{free},\"config_dir\":{},\"keys\":[{keys_json}]}}",
        opt_str(&config_dir)
    ));
    out.push_str(&format!(
        ",\"shim\":{{\"present\":{shim_present},\"dir\":{shim_dir_json}}}"
    ));
    let panic_police_on =
        !env_flag("RUST_INQUISITOR_NO_PANIC_POLICE") && project_cfg.panic_police.unwrap_or(true);
    out.push_str(&format!(
        ",\"strict\":{},\"panic_police\":{},\"github\":{},\"status\":\"{status}\"}}",
        resolve_strict(false, &project_cfg),
        panic_police_on,
        resolve_github(false, &project_cfg)
    ));
    println!("{out}");
    0
}

pub(crate) const COMP_BASH: &str = r##"_rust_inquisitor() {
    local cur prev
    cur="${COMP_WORDS[COMP_CWORD]}"
    prev="${COMP_WORDS[COMP_CWORD-1]}"
    local subs="build check clippy test run bench nextest doc fmt install-passive uninstall-passive doctor completions baseline crab kraken fix ratchet map carpet file sniff grep customs --allow-warnings --strict --github --sarif --max-seconds --help --version"
    if [ "$COMP_CWORD" -eq 1 ]; then
        COMPREPLY=( $(compgen -W "$subs" -- "$cur") )
        return
    fi
    case "$prev" in
        --mode) COMPREPLY=( $(compgen -W "wrapper shim both" -- "$cur") ); return ;;
        completions) COMPREPLY=( $(compgen -W "bash zsh fish powershell" -- "$cur") ); return ;;
        --manifest-path|--binary) COMPREPLY=( $(compgen -f -- "$cur") ); return ;;
    esac
    COMPREPLY=( $(compgen -f -- "$cur") )
}
complete -F _rust_inquisitor rust-inquisitor
"##;

pub(crate) const COMP_ZSH: &str = r##"#compdef rust-inquisitor
_rust_inquisitor() {
  local -a subs
  subs=(
    'build:build the project'
    'check:check without building'
    'clippy:run clippy'
    'test:run tests'
    'run:build and run'
    'bench:run benchmarks'
    'nextest:run tests with nextest'
    'doc:build documentation'
    'install-passive:set up passive mode'
    'uninstall-passive:remove passive mode'
    'doctor:diagnose the passive setup'
    'completions:print shell completions'
    'baseline:record current warnings as known'
    'crab:show crab damage in this project'
    'kraken:full sweep (features, clippy, docs)'
    'fix:apply autofixes, then re-audit'
    'ratchet:warning ceiling that only tightens'
    'map:map of sins (warnings per file)'
    'carpet:list #[allow] hiding places'
    'file:audit one file only'
    'sniff:escalate foreign cargo output from stdin'
    'grep:show only the findings you name'
    'customs:duplicate dependency versions'
    '--allow-warnings:forgive warnings'
    '--strict:strict audit (all targets, pedantic, force-warn)'
    '--github:GitHub Actions annotations'
    '--sarif:write SARIF report'
    '--max-seconds:audit stopwatch limit (seconds)'
    '--help:show help'
    '--version:show version'
  )
  _arguments -C '1:subcommand:_values "subcommand" $subs' '*::arg:_files'
}
_rust_inquisitor "$@"
"##;

pub(crate) const COMP_FISH: &str = r##"complete -c rust-inquisitor -n "__fish_use_subcommand" -f -a "build check clippy test run bench nextest doc install-passive uninstall-passive doctor completions baseline crab kraken fix ratchet map carpet file sniff grep customs"
complete -c rust-inquisitor -n "__fish_seen_subcommand_from install-passive uninstall-passive" -l mode -r -f -a "wrapper shim both"
complete -c rust-inquisitor -n "__fish_seen_subcommand_from completions" -f -a "bash zsh fish powershell"
complete -c rust-inquisitor -l allow-warnings -f -d "Do not block on warnings"
complete -c rust-inquisitor -l strict -f -d "Strict audit (all targets, pedantic, force-warn)"
complete -c rust-inquisitor -l github -f -d "GitHub Actions annotations"
complete -c rust-inquisitor -l sarif -f -d "Write SARIF report"
complete -c rust-inquisitor -l max-seconds -r -d "Audit stopwatch limit (seconds)"
complete -c rust-inquisitor -l manifest-path -rF -d "Path to Cargo.toml"
complete -c rust-inquisitor -l binary -rF -d "Path to the rust-inquisitor binary"
"##;

pub(crate) const COMP_POWERSHELL: &str = r##"Register-ArgumentCompleter -CommandName rust-inquisitor -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
    $subs = @('build','check','clippy','test','run','bench','nextest','doc','install-passive','uninstall-passive','doctor','completions','baseline','crab','kraken','fix','ratchet','map','carpet','file','sniff','grep','customs','--allow-warnings','--strict','--github','--sarif','--max-seconds','--help','--version')
    $subs -like "$wordToComplete*" | ForEach-Object {
        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
    }
}
"##;

pub(crate) fn completion_script(shell: &str) -> Option<&'static str> {
    match shell {
        "bash" => Some(COMP_BASH),
        "zsh" => Some(COMP_ZSH),
        "fish" => Some(COMP_FISH),
        "powershell" | "pwsh" => Some(COMP_POWERSHELL),
        _ => None,
    }
}

pub(crate) fn completions(args: &[String]) -> i32 {
    let shell = args.first().map(String::as_str).unwrap_or("");
    match completion_script(shell) {
        Some(script) => {
            print!("{script}");
            0
        }
        None => {
            if is_russian() {
                eprintln!("error: неизвестная оболочка: {shell}");
                eprintln!("Использование: rust-inquisitor completions bash|zsh|fish|powershell");
            } else {
                eprintln!("error: unknown shell: {shell}");
                eprintln!("Usage: rust-inquisitor completions bash|zsh|fish|powershell");
            }
            2
        }
    }
}

pub(crate) fn baseline_command(args: &[String], cargo_cmd: &Path) -> i32 {
    let strict_token = args.iter().any(|a| a == "--strict");
    let prune = args.iter().any(|a| a == "--prune");
    let mut sarif: Option<PathBuf> = None;
    for a in args {
        if a == "--sarif" {
            sarif = Some(PathBuf::from("rust-inquisitor.sarif"));
        } else if let Some(v) = a.strip_prefix("--sarif=") {
            sarif = Some(PathBuf::from(v));
        }
    }
    let own_args: Vec<String> = args
        .iter()
        .filter(|a| {
            !matches!(a.as_str(), "--strict" | "--prune" | "--sarif") && !a.starts_with("--sarif=")
        })
        .cloned()
        .collect();
    let (sub, rest): (&str, Vec<String>) = match own_args.first().map(String::as_str) {
        Some("clippy") => ("clippy", own_args[1..].to_vec()),
        Some("doc") => ("doc", own_args[1..].to_vec()),
        _ => ("build", own_args),
    };
    let dir = find_manifest_dir(&rest);
    let (_, project_cfg) = load_project_config(&dir);
    let strict = resolve_strict(strict_token, &project_cfg);
    let audit = run_audit(
        sub,
        &rest,
        &AuditOptions {
            allow_warnings: true,
            quiet: true,
            strict,
            github: false,
            sarif,
            no_unsafe: true,
            panic_override: None,
            max_seconds: None,
        },
        cargo_cmd,
        None,
    );

    if audit.errors > 0 {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL ERROR: ошибок: {} — baseline не записываю, сначала почини ошибки.",
                audit.errors
            );
        } else {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL ERROR: errors: {} — not writing a baseline, fix the errors first.",
                audit.errors
            );
        }
        return EXIT_FATAL;
    }
    if audit.exit_code != 0 {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL ERROR: cargo-аудит завершился с кодом {}.",
                audit.exit_code
            );
        } else {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL ERROR: cargo audit exited with code {}.",
                audit.exit_code
            );
        }
        return audit.exit_code;
    }

    let mut fps = audit.fingerprints.clone();
    fps.sort();
    fps.dedup();
    let path = baseline_path_for(&dir);
    let mut pruned_count = 0usize;
    if prune {
        match load_baseline(&path) {
            Some(existing) => {
                let before = existing.len();
                fps.retain(|fp| existing.contains(fp));
                pruned_count = before.saturating_sub(fps.len());
            }
            None => {
                if is_russian() {
                    eprintln!(
                        "[rust-inquisitor] 💀 FATAL: baseline не найден ({}) — prune нечего.",
                        path.display()
                    );
                } else {
                    eprintln!(
                        "[rust-inquisitor] 💀 FATAL: no baseline found ({}) — nothing to prune.",
                        path.display()
                    );
                }
                return EXIT_BLOCKED_WARNINGS;
            }
        }
    }
    let mut text = String::from(
        "# rust-inquisitor baseline v1: warning fingerprints (level|code|file|message).\n\
         # Regenerate with: rust-inquisitor baseline\n",
    );
    for fp in &fps {
        text.push_str(fp);
        text.push('\n');
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::write(&path, text) {
        Ok(()) => {
            if is_russian() {
                eprintln!(
                    "[rust-inquisitor] ✅ baseline записан: {} известных предупреждений -> {}",
                    fps.len(),
                    path.display()
                );
            } else {
                eprintln!(
                    "[rust-inquisitor] ✅ baseline written: {} known warning(s) -> {}",
                    fps.len(),
                    path.display()
                );
            }
            if prune {
                if is_russian() {
                    eprintln!(
                        "[rust-inquisitor] ✂️ prune: убрано устаревших отпечатков: {}, осталось: {}",
                        pruned_count,
                        fps.len()
                    );
                } else {
                    eprintln!(
                        "[rust-inquisitor] ✂️ prune: removed {} obsolete fingerprint(s), kept {}",
                        pruned_count,
                        fps.len()
                    );
                }
            }
            0
        }
        Err(e) => {
            if is_russian() {
                eprintln!(
                    "[rust-inquisitor] 💀 FATAL: не смог записать {}: {e}",
                    path.display()
                );
            } else {
                eprintln!(
                    "[rust-inquisitor] 💀 FATAL: failed to write {}: {e}",
                    path.display()
                );
            }
            EXIT_FATAL
        }
    }
}
