//! rust-inquisitor — an aggressive wrapper around cargo (Rust 2024 edition, MSRV 1.88).
//!
//! Severity mapping:
//!   plain cargo:      warning  /  error
//!   rust-inquisitor:  error (BLOCKS, exit 2) / fatal error (exit 101)
//!
//! Run modes:
//!   1. Explicit: `rust-inquisitor build|check|clippy|test|run …` — audit first, then the command.
//!   2. Passive rustc-wrapper: cargo calls us as `rust-inquisitor <rustc> …`
//!      (or with the explicit `--rustc-wrapper-mode` flag). rustc/clippy
//!      diagnostics are re-labelled on the fly and warnings fail the build.
//!      Enabled via $CARGO_HOME/config.toml (`build.rustc-wrapper`) — see install-passive.sh.
//!   3. Passive cargo shim: the binary is named `cargo` and sits first in PATH —
//!      every `cargo build|…` audits itself, no prefix needed.
//!
//! Interface messages follow the system locale: English by default, Russian when
//! the system locale is Russian (see `detect_lang` below).

// NOTE: no `#![forbid(unsafe_code)]` — exactly one unsafe call exists:
// a Windows locale query (`windows_ui_is_russian` near `detect_lang`).

use std::env;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;

/// Warnings only, escalated to errors — blocked.
const EXIT_BLOCKED_WARNINGS: i32 = 2;
/// Fatal cargo/rustc failure (matches cargo's own exit code).
const EXIT_FATAL: i32 = 101;
/// Compiler-failure code in rustc-wrapper mode (like rustc itself on errors).
const EXIT_COMPILER_FAILURE: i32 = 1;

const COMPILE_SUBCOMMANDS: &[&str] = &[
    "build", "check", "clippy", "test", "run", "bench", "nextest", "doc",
];

// ---------- interface language (system locale) ----------

/// Interface language for our own messages. Compiler diagnostics themselves
/// stay in cargo/rustc wording; only the inquisitor's framing is translated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lang {
    En,
    Ru,
}

static LANG: OnceLock<Lang> = OnceLock::new();

fn lang() -> Lang {
    *LANG.get_or_init(detect_lang)
}

fn is_russian() -> bool {
    lang() == Lang::Ru
}

/// Pick the English or Russian variant of a message.
fn pick<'a>(en: &'a str, ru: &'a str) -> &'a str {
    if is_russian() { ru } else { en }
}

/// Map a locale tag (`ru_RU.UTF-8`, `en-US`, `ru`…) to a supported language
/// via its primary subtag; anything else is `None`.
fn lang_from_tag(value: &str) -> Option<Lang> {
    let value = value.trim().to_ascii_lowercase();
    let value = value.split(['.', '@']).next()?;
    match value.split(['-', '_']).next()? {
        "ru" | "rus" => Some(Lang::Ru),
        "en" | "eng" => Some(Lang::En),
        _ => None,
    }
}

/// First recognized language in a colon-separated preference list (`LANGUAGE`).
fn lang_from_list(value: &str) -> Option<Lang> {
    value.split(':').find_map(lang_from_tag)
}

/// Detect the interface language from the environment:
/// `RUST_INQUISITOR_LANG` override (`en`/`ru`; `auto` or junk falls through),
/// then `LANGUAGE`, then `LC_ALL`/`LC_MESSAGES`/`LANG`, then — on Windows —
/// the user interface language of the system. Default: English.
fn detect_lang() -> Lang {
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
fn windows_ui_is_russian() -> bool {
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: a plain query with no pointers — the call cannot fail unsafely.
    let langid = unsafe { GetUserDefaultUILanguage() };
    langid & 0x03ff == 0x0019
}

const HELP_EN: &str = r#"rust-inquisitor — an aggressive wrapper around cargo

Plain cargo:        warning              / error
rust-inquisitor:    error (blocks!)      / fatal error

Usage:
  rust-inquisitor <cargo-command> [args...]
  rust-inquisitor cargo <cargo-command> [args...]
  rust-inquisitor --allow-warnings <cargo-command> [...]   # forgive warnings (shameful)
  rust-inquisitor --strict <cargo-command> [...]          # strict audit (all targets, pedantic, forced lints)
  rust-inquisitor --github <cargo-command> [...]          # GitHub Actions annotations (::error/::warning)
  rust-inquisitor --sarif[=path] <cargo-command> [...]    # write a SARIF 2.1.0 report

Passive modes (nothing to launch):
  1) Globally, via cargo config (recommended):
       [build]
       rustc-wrapper = "/path/to/rust-inquisitor"
       rustc-workspace-wrapper = "/path/to/rust-inquisitor"
     in $CARGO_HOME/config.toml — install-passive.sh writes it for you.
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
  rust-inquisitor baseline --prune                   # drop fingerprints of fixed warnings

Project config (.rust-inquisitor.toml, searched upward): strict, allow_warnings,
baseline, crab, github. Precedence: flags > env > config > defaults.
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
  RUST_INQUISITOR_NO_TOUCH=1         do not touch .rs mtimes (audit may miss a warm cache)
  RUST_INQUISITOR_LANG=en|ru         message language (default: system locale)
  RUST_INQUISITOR_NO_BASELINE=1        ignore .rust-inquisitor-baseline if present
  RUST_INQUISITOR_BASELINE=path        baseline file (default: <project>/.rust-inquisitor-baseline)

How it works: audit-first — `cargo check/clippy --message-format=json` runs first,
and the real command runs only with zero warnings and zero errors.
Non-compiler commands (fmt/doc/--version…) pass straight through to cargo.
In passive rustc-wrapper mode diagnostics are intercepted at rustc/clippy itself."#;

const HELP_RU: &str = r#"rust-inquisitor — агрессивная обёртка над cargo

Обычный cargo:      warning              / error
rust-inquisitor:    error (блокирует!)   / fatal error

Использование:
  rust-inquisitor <cargo-команда> [аргументы...]
  rust-inquisitor cargo <cargo-команда> [аргументы...]
  rust-inquisitor --allow-warnings <cargo-команда> [...]   # прощение ворнингов (стыд)
  rust-inquisitor --strict <cargo-команда> [...]          # строгий аудит (все цели, pedantic, force-warn)
  rust-inquisitor --github <cargo-команда> [...]          # аннотации GitHub Actions (::error/::warning)
  rust-inquisitor --sarif[=path] <cargo-команда> [...]    # писать SARIF 2.1.0 отчёт

Пассивные режимы (ничего запускать не надо):
  1) Глобально, через конфиг cargo (рекомендуется):
       [build]
       rustc-wrapper = "/path/to/rust-inquisitor"
       rustc-workspace-wrapper = "/path/to/rust-inquisitor"
     в $CARGO_HOME/config.toml — install-passive.sh прописывает сам.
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
  rust-inquisitor baseline --prune                   # убрать отпечатки исправленных варнингов

Конфиг проекта (.rust-inquisitor.toml, поиск вверх): strict, allow_warnings,
baseline, crab, github. Приоритет: флаги > env > конфиг > дефолты.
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
  RUST_INQUISITOR_NO_TOUCH=1         не трогать mtime у .rs (аудит может пропустить кэш)
  RUST_INQUISITOR_LANG=en|ru         язык сообщений (по умолчанию — язык системы)
  RUST_INQUISITOR_NO_BASELINE=1        игнорировать .rust-inquisitor-baseline
  RUST_INQUISITOR_BASELINE=path        файл baseline (по умолчанию: <проект>/.rust-inquisitor-baseline)

Работает аудитом: сперва `cargo check/clippy --message-format=json`,
и только если там ноль предупреждений и ноль ошибок — исходная команда.
Для fmt/doc/--version и прочих не-компиляторных команд — прямой проброс в cargo.
В пассивном rustc-wrapper режиме диагностики перехватываются у самого rustc/clippy."#;

fn print_help() {
    eprintln!("{}", pick(HELP_EN, HELP_RU));
}

fn env_flag(name: &str) -> bool {
    match env::var(name) {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes"
        }
        Err(_) => false,
    }
}

/// Escalate the first-line prefix: `warning:` -> `error:`, `error:`/`error[` -> `fatal error...`
fn escalate_line(line: &str, allow_warnings: bool) -> String {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (indent, rest) = line.split_at(indent_len);
    if let Some(tail) = rest.strip_prefix("warning")
        && (tail.starts_with(':') || tail.starts_with('['))
    {
        if allow_warnings {
            return line.to_string();
        }
        return format!("{indent}error{tail}");
    }
    if let Some(tail) = rest.strip_prefix("error")
        && (tail.starts_with(':') || tail.starts_with('['))
    {
        return format!("{indent}fatal error{tail}");
    }
    line.to_string()
}

/// Escalate only the first line of a multi-line rendered diagnostic.
fn escalate_rendered(rendered: &str, allow_warnings: bool) -> String {
    match rendered.find('\n') {
        Some(idx) => format!(
            "{}{}",
            escalate_line(&rendered[..idx], allow_warnings),
            &rendered[idx..]
        ),
        None => escalate_line(rendered, allow_warnings),
    }
}

// ---------- minimal JSON string parser (no external crates) ----------

fn parse_json_string_at(s: &str, open_quote: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    let mut out = String::new();
    let mut i = open_quote + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Some((out, i)),
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                match bytes[i] {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'u' => {
                        let hex = s.get(i + 1..i + 5)?;
                        let mut code = u32::from_str_radix(hex, 16).ok()?;
                        i += 4;
                        // surrogate pair \uD83D\uDE00
                        if (0xD800..0xDC00).contains(&code)
                            && s[i + 1..].starts_with("\\u")
                            && let Some(hex2) = s.get(i + 3..i + 7)
                            && let Ok(low) = u32::from_str_radix(hex2, 16)
                            && (0xDC00..0xE000).contains(&low)
                        {
                            code = 0x10000 + (((code - 0xD800) << 10) | (low - 0xDC00));
                            i += 6;
                        }
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    other => out.push(other as char),
                }
                i += 1;
            }
            _ => {
                let ch = s[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    None
}

fn json_string_field(line: &str, field: &str) -> Option<String> {
    let marker = format!("\"{field}\":\"");
    let idx = line.find(&marker)?;
    parse_json_string_at(line, idx + marker.len() - 1).map(|(v, _)| v)
}

/// In cargo JSON the main diagnostic comes AFTER its children: `rendered`
/// first, then children with `level=note/help`, and only then the main
/// `level`/`message`. So for cargo messages take the LAST occurrence.
/// (Bare rustc JSON is the opposite: message/level come first — there, the first.)
fn json_string_field_last(line: &str, field: &str) -> Option<String> {
    let marker = format!("\"{field}\":\"");
    let idx = line.rfind(&marker)?;
    parse_json_string_at(line, idx + marker.len() - 1).map(|(v, _)| v)
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Re-label one bare rustc diagnostic (one JSON line): rendered prefix
/// `warning:` -> `error:`, `error…` -> `fatal error…`; a warning's level
/// becomes "error"; an error's level is left alone (cargo expects valid
/// rustc levels).
fn transform_raw_diagnostic(line: &str, allow_warnings: bool) -> String {
    let mut out = line.to_string();
    let marker = "\"rendered\":\"";
    if let Some(idx) = out.find(marker) {
        let quote = idx + marker.len() - 1;
        if let Some((decoded, end)) = parse_json_string_at(&out, quote) {
            let new = escalate_rendered(&decoded, allow_warnings);
            if new != decoded {
                out = format!(
                    "{}\"{}\"{}",
                    &out[..quote],
                    json_escape(&new),
                    &out[end + 1..]
                );
            }
        }
    }
    let marker = "\"level\":\"";
    if let Some(idx) = out.find(marker) {
        let value_start = idx + marker.len();
        if let Some((value, end)) = parse_json_string_at(&out, value_start - 1)
            && value == "warning"
            && !allow_warnings
        {
            out.replace_range(value_start..end, "error");
        }
    }
    out
}

// ---------- passive mode detection ----------

fn base_name(raw: &str) -> Option<String> {
    let name = Path::new(raw)
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())?;
    Some(
        name.strip_suffix(".exe")
            .map_or(name.clone(), str::to_owned),
    )
}

fn is_compiler_name(raw: &str) -> bool {
    matches!(
        base_name(raw).as_deref(),
        Some("rustc" | "clippy-driver" | "cargo-clippy")
    )
}

/// Cargo calls the wrapper as `<wrapper> <rustc> <args…>`, and under clippy as
/// `<wrapper> <clippy-driver> <rustc> <args…>`. Fallback: any path first,
/// rustc second (nested wrappers such as sccache).
fn is_compiler_wrapper_invocation(args: &[String]) -> bool {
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
fn resolve_real_cargo(argv0: &Path) -> Option<PathBuf> {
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

// ---------- passive rustc-wrapper mode ----------

/// We nested into ourselves (both rustc-wrapper and rustc-workspace-wrapper
/// point at us): the outer layer passes through transparently, the inner transforms.
fn is_self_nesting(argv0_name: &str, compiler: &str) -> bool {
    !argv0_name.is_empty() && base_name(compiler).as_deref() == Some(argv0_name)
}

/// Passive rustdoc mode: cargo was told `build.rustdoc = "<this binary>"`
/// and invokes us directly with rustdoc arguments (no leading compiler
/// path, but --crate-name and a .rs input are present).
fn is_rustdoc_wrapper_invocation(args: &[String]) -> bool {
    args.first().is_some_and(|a| a.starts_with('-'))
        && args.iter().any(|a| a == "--crate-name")
        && args.iter().any(|a| a.ends_with(".rs"))
}

fn run_rustdoc_wrapper(args: &[String]) -> i32 {
    run_compiler_with("rustdoc", args, "")
}

fn run_compiler_wrapper(args: &[String], argv0_name: &str) -> i32 {
    let Some((compiler, compiler_args)) = args.split_first() else {
        eprintln!(
            "{}",
            pick(
                "error: rust-inquisitor: wrapper mode without a compiler",
                "error: rust-inquisitor: wrapper mode без компилятора"
            )
        );
        return EXIT_COMPILER_FAILURE;
    };
    run_compiler_with(compiler, compiler_args, argv0_name)
}

fn run_compiler_with(compiler: &str, compiler_args: &[String], argv0_name: &str) -> i32 {
    if is_self_nesting(argv0_name, compiler) {
        return match Command::new(compiler).args(compiler_args).status() {
            Ok(status) => status.code().unwrap_or(EXIT_COMPILER_FAILURE),
            Err(e) => {
                if is_russian() {
                    eprintln!("error: rust-inquisitor: не смог запустить {compiler}: {e}");
                } else {
                    eprintln!("error: rust-inquisitor: failed to launch {compiler}: {e}");
                }
                EXIT_COMPILER_FAILURE
            }
        };
    }
    let allow_warnings = env_flag("RUST_INQUISITOR_ALLOW_WARNINGS");
    let baseline = if env_flag("RUST_INQUISITOR_NO_BASELINE") {
        None
    } else {
        load_baseline(&baseline_path_for(&find_manifest_dir(&[])))
    };

    // Strict mode (env only here): inject the same --force-warn flags into
    // real compilations. Probes (-vV/--print) have no --crate-name and are
    // left alone; under clippy-driver the flags go after the rustc token.
    let (_, project_cfg) = load_project_config(&find_manifest_dir(&[]));
    let augmented_args: Vec<String> = if resolve_strict(false, &project_cfg)
        && compiler != "rustdoc"
        && compiler_args.iter().any(|a| a == "--crate-name")
    {
        let clippy = base_name(compiler).is_some_and(|b| b.contains("clippy"));
        let position = if clippy { 1 } else { 0 }.min(compiler_args.len());
        let mut v: Vec<String> = compiler_args[..position].to_vec();
        v.extend(strict_force_warn_flags(clippy));
        v.extend(compiler_args[position..].iter().cloned());
        v
    } else {
        Vec::new()
    };
    let effective_args: &[String] = if augmented_args.is_empty() {
        compiler_args
    } else {
        &augmented_args
    };

    let output = match Command::new(compiler).args(effective_args).output() {
        Ok(o) => o,
        Err(e) => {
            if is_russian() {
                eprintln!("error: rust-inquisitor: не смог запустить {compiler}: {e}");
            } else {
                eprintln!("error: rust-inquisitor: failed to launch {compiler}: {e}");
            }
            return EXIT_COMPILER_FAILURE;
        }
    };

    let _ = io::stdout().lock().write_all(&output.stdout);

    let stderr_text = String::from_utf8_lossy(&output.stderr);
    let mut warnings = 0usize;
    let mut errors = 0usize;
    for line in stderr_text.lines() {
        if line.contains("\"$message_type\":\"diagnostic\"") {
            // Bare rustc JSON: the main level/message are the first in the object.
            let level = json_string_field(line, "level").unwrap_or_default();
            if level == "warning" {
                if is_rustc_summary_diagnostic(line) {
                    eprintln!("{line}");
                    continue;
                }
                let fp = diagnostic_fingerprint(
                    "warning",
                    &diagnostic_code(line),
                    &json_string_field(line, "file_name").unwrap_or_default(),
                    &json_string_field(line, "message").unwrap_or_default(),
                );
                let known = baseline.as_ref().is_some_and(|set| set.contains(&fp));
                if !known {
                    warnings += 1;
                }
                eprintln!(
                    "{}",
                    transform_raw_diagnostic(line, allow_warnings || known)
                );
            } else if level.starts_with("error") {
                errors += 1;
                eprintln!("{}", transform_raw_diagnostic(line, allow_warnings));
            } else {
                eprintln!("{line}");
            }
        } else {
            // Non-JSON lines (linker, -vV probes…) are escalated honestly.
            let trimmed = line.trim_start();
            if trimmed.starts_with("warning:") {
                warnings += 1;
            } else if trimmed.starts_with("error:") || trimmed.starts_with("error[") {
                errors += 1;
            }
            eprintln!("{}", escalate_line(line, allow_warnings));
        }
    }

    let code = output.status.code().unwrap_or(EXIT_COMPILER_FAILURE);
    if code != 0 || errors > 0 {
        return if code == 0 {
            EXIT_COMPILER_FAILURE
        } else {
            code
        };
    }
    if warnings > 0 && !allow_warnings {
        return EXIT_COMPILER_FAILURE;
    }
    0
}

// ---------- building the audit command ----------

/// Per-subcommand flags that `cargo check` does not understand — dropped during the audit.
const AUDIT_DROP_EXACT: &[&str] = &[
    "--no-run",
    "--no-fail-fast",
    "--include-ignored",
    "--ignored",
    "--exact",
    "--keep-going",
    "--open",
];

fn build_audit_args(sub: &str, rest: &[String], strict: bool) -> (String, Vec<String>) {
    let mut out: Vec<String> = Vec::new();
    // `cargo nextest run …` audits as a plain `check`; skip its "run" token.
    let mut i = if sub == "nextest" && rest.first().map(String::as_str) == Some("run") {
        1
    } else {
        0
    };
    while i < rest.len() {
        let a = &rest[i];
        if a == "--" {
            break; // program/test-harness args are not needed for the audit
        }
        if a == "--message-format" {
            i += 2;
            continue;
        }
        if a.starts_with("--message-format=")
            || a.starts_with("--color=")
            || AUDIT_DROP_EXACT.contains(&a.as_str())
        {
            i += 1;
            continue;
        }
        if a == "--color" {
            i += 2;
            continue;
        }
        if a == "-q" || a == "--quiet" {
            i += 1;
            continue;
        }
        // `--test-threads N` and other test flags after the subcommand are not for check
        if (sub == "test" || sub == "nextest") && a.starts_with("--test-threads") {
            i += if a.contains('=') { 1 } else { 2 };
            continue;
        }
        // nextest-only flags that `cargo check` does not understand
        if sub == "nextest" {
            if matches!(
                a.as_str(),
                "--no-capture" | "--nocapture" | "--hide-progress-bar"
            ) {
                i += 1;
                continue;
            }
            if matches!(
                a.as_str(),
                "--reporter"
                    | "--failure-output"
                    | "--success-output"
                    | "--status-level"
                    | "--final-status-level"
            ) || a.starts_with("--reporter=")
                || a.starts_with("--failure-output=")
                || a.starts_with("--success-output=")
                || a.starts_with("--status-level=")
                || a.starts_with("--final-status-level=")
            {
                i += if a.contains('=') { 1 } else { 2 };
                continue;
            }
        }
        out.push(a.clone());
        i += 1;
    }
    let audit_sub = match sub {
        "clippy" => {
            if strict && !out.iter().any(|a| a == "--all-targets") {
                out.push("--all-targets".to_string());
            }
            out.push("--message-format=json".to_string());
            "clippy".to_string()
        }
        "test" | "bench" | "nextest" => {
            out.push("--all-targets".to_string());
            out.push("--message-format=json".to_string());
            "check".to_string()
        }
        "doc" => {
            out.push("--message-format=json".to_string());
            "doc".to_string()
        }
        _ => {
            // Strict mode audits every target (tests/examples/benches too),
            // even when the real command is a plain build/run.
            if strict
                && matches!(sub, "build" | "check" | "run")
                && !out.iter().any(|a| a == "--all-targets")
            {
                out.push("--all-targets".to_string());
            }
            out.push("--message-format=json".to_string());
            "check".to_string()
        }
    };
    (audit_sub, out)
}

// ---------- warning fingerprints / baseline (ratchet) ----------

fn fnv1a64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The `"code"` of a diagnostic (`"code":{"code":"unused_variables",…}`), or "".
fn diagnostic_code(line: &str) -> String {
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
fn diagnostic_fingerprint(level: &str, code: &str, file: &str, message: &str) -> String {
    let first = message.lines().next().unwrap_or("");
    let norm: String = first.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{:016x}", fnv1a64(&format!("{level}|{code}|{file}|{norm}")))
}

/// Bare rustc JSON ends with a summary diagnostic ("1 warning emitted", no
/// code and no spans) — not a real warning; never count or escalate it.
fn is_rustc_summary_diagnostic(line: &str) -> bool {
    let msg = json_string_field(line, "message").unwrap_or_default();
    let msg = msg.trim();
    diagnostic_code(line).is_empty()
        && json_string_field(line, "file_name").is_none()
        && (msg.ends_with("warning emitted") || msg.ends_with("warnings emitted"))
}

/// Lint groups/lints force-warned in strict mode. `--force-warn` cannot be
/// lowered by `#[allow(...)]` in the code, so suppressed warnings resurface.
const STRICT_RUSTC_LINTS: &[&str] = &[
    "unused",
    "nonstandard-style",
    "rust-2024-compatibility",
    "rust-2018-idioms",
    "deprecated",
];

fn strict_force_warn_flags(clippy: bool) -> Vec<String> {
    let mut flags = Vec::new();
    for lint in STRICT_RUSTC_LINTS {
        flags.push("--force-warn".to_string());
        flags.push((*lint).to_string());
    }
    if clippy {
        flags.push("--force-warn".to_string());
        flags.push("clippy::pedantic".to_string());
    }
    flags
}

/// (env var name, value) carrying the strict `--force-warn` flags for the
/// audit child: appended to the user's existing rustflags when present.
fn strict_rustflags_env(clippy: bool) -> (String, String) {
    let flags = strict_force_warn_flags(clippy);
    if let Ok(existing) = env::var("CARGO_ENCODED_RUSTFLAGS") {
        let mut joined = existing;
        for flag in &flags {
            joined.push('\u{1f}');
            joined.push_str(flag);
        }
        ("CARGO_ENCODED_RUSTFLAGS".to_string(), joined)
    } else if let Ok(existing) = env::var("RUSTFLAGS") {
        let mut joined = existing;
        if !joined.is_empty() && !joined.ends_with(' ') {
            joined.push(' ');
        }
        joined.push_str(&flags.join(" "));
        ("RUSTFLAGS".to_string(), joined)
    } else {
        ("RUSTFLAGS".to_string(), flags.join(" "))
    }
}

/// Cargo stderr summaries duplicating JSON diagnostics ("`pkg` (lib)
/// generated 2 warnings", rustc's "2 warnings emitted") are not counted.
fn is_cargo_warning_summary(line: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix("warning:") else {
        return false;
    };
    let rest = rest.trim();
    if rest.starts_with('`')
        && (rest.contains("` generated ") || rest.contains(") generated "))
        && rest.contains(" warning")
    {
        return true;
    }
    rest.chars().next().is_some_and(|c| c.is_ascii_digit())
        && (rest.ends_with("warning emitted") || rest.ends_with("warnings emitted"))
}

/// Message of a cargo stderr warning: text after "warning:", with a leading
/// build-script "<crate>@<version>:" prefix stripped (versions churn the
/// baseline fingerprint otherwise).
fn cargo_warning_message(line: &str) -> String {
    let rest = line
        .trim_start()
        .strip_prefix("warning:")
        .unwrap_or(line)
        .trim();
    if let Some(at) = rest.find('@') {
        let name = &rest[..at];
        let valid_name = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if valid_name && let Some(rel) = rest[at..].find(':') {
            return rest[at + rel + 1..].trim().to_string();
        }
    }
    rest.to_string()
}

fn json_u32_field(line: &str, field: &str) -> Option<u32> {
    let pat = format!("\"{field}\":");
    let idx = line.find(&pat)?;
    let after = &line[idx + pat.len()..];
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn annotation_escape_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn annotation_escape_prop(s: &str) -> String {
    annotation_escape_data(s)
        .replace(':', "%3A")
        .replace(',', "%2C")
}

/// One GitHub Actions workflow command annotating a diagnostic.
fn github_annotation(
    severity: &str,
    file: &str,
    line: Option<u32>,
    col: Option<u32>,
    message: &str,
) -> String {
    let mut props = String::new();
    if !file.is_empty() {
        props.push_str(&format!(" file={}", annotation_escape_prop(file)));
        if let Some(line) = line {
            props.push_str(&format!(",line={line}"));
        }
        if let Some(col) = col {
            props.push_str(&format!(",col={col}"));
        }
    }
    format!("::{severity}{props}::{}\n", annotation_escape_data(message))
}

/// 1% easter egg: a crab "eats" the (already clean) build. Purely cosmetic —
/// the crab never touches files. Disable: RUST_INQUISITOR_NO_CRAB=1,
/// summon on demand: RUST_INQUISITOR_CRAB=1.
fn crab_roll(seed: u64) -> bool {
    seed.is_multiple_of(100)
}

fn crab_seed() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    now ^ (u64::from(std::process::id()) << 32) ^ (now >> 17)
}

/// (first eaten code-line index, how many code lines) for a file.
fn crab_eat_plan(code_lines: usize, seed: u64) -> Option<(usize, usize)> {
    if code_lines == 0 {
        return None;
    }
    let start = ((seed >> 16) as usize) % code_lines;
    let count = (1 + ((seed >> 32) as usize) % 3).min(code_lines - start);
    Some((start, count))
}

fn crab_backup_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(".rust-inquisitor-crab.bak");
    PathBuf::from(s)
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CrabMode {
    Off,
    Forced,
    Roll,
}

fn crab_mode(cfg: &ProjectConfig) -> CrabMode {
    if env_flag("RUST_INQUISITOR_NO_CRAB") {
        CrabMode::Off
    } else if env_flag("RUST_INQUISITOR_CRAB") {
        CrabMode::Forced
    } else if cfg.crab == Some(false) {
        CrabMode::Off
    } else {
        CrabMode::Roll
    }
}

/// Easter egg, ~1% on a passing audit: the crab REALLY eats 1–3 lines of a
/// random local .rs file — but only after saving a byte-exact backup next
/// to it and printing the restore command. Files that already have a crab
/// backup are skipped. Disable: RUST_INQUISITOR_NO_CRAB=1 or
/// `crab = false` in .rust-inquisitor.toml. Summon: RUST_INQUISITOR_CRAB=1.
fn maybe_crab(manifest_dir: &Path) {
    let (_, cfg) = load_project_config(manifest_dir);
    let mode = crab_mode(&cfg);
    if mode == CrabMode::Off {
        return;
    }
    let seed = crab_seed();
    if mode == CrabMode::Roll && !crab_roll(seed) {
        return;
    }
    let mut files: Vec<PathBuf> = Vec::new();
    collect_rs_files(&manifest_dir.join("src"), &mut files);
    files.sort();
    if !files.is_empty() {
        let start_idx = (seed as usize) % files.len();
        for k in 0..files.len() {
            let path = &files[(start_idx + k) % files.len()];
            let bak = crab_backup_path(path);
            if bak.exists() {
                continue;
            }
            let Ok(original) = std::fs::read(path) else {
                continue;
            };
            let text = String::from_utf8_lossy(&original).into_owned();
            let lines: Vec<&str> = text.lines().collect();
            let code_idx: Vec<usize> = lines
                .iter()
                .enumerate()
                .filter(|(_, l)| !l.trim().is_empty())
                .map(|(i, _)| i)
                .collect();
            let Some((rel_start, count)) =
                crab_eat_plan(code_idx.len(), seed.wrapping_add(k as u64))
            else {
                continue;
            };
            let first = code_idx[rel_start];
            let last = code_idx[rel_start + count - 1];
            let marker = pick(
                &format!(
                    "// 🦀 nom nom — {count} line(s) eaten by the crab. Byte-exact original: {} | Restore: mv {} {}",
                    bak.display(),
                    bak.display(),
                    path.display()
                ),
                &format!(
                    "// 🦀 ном-ном — съедено крабом строк: {count}. Байт-в-байт оригинал: {} | Вернуть: mv {} {}",
                    bak.display(),
                    bak.display(),
                    path.display()
                ),
            )
            .to_string();
            let mut new_lines: Vec<&str> = lines[..first].to_vec();
            new_lines.push(&marker);
            new_lines.extend_from_slice(&lines[last + 1..]);
            let mut new_text = new_lines.join("\n");
            if text.ends_with('\n') {
                new_text.push('\n');
            }
            if std::fs::write(&bak, &original).is_err() {
                continue;
            }
            if std::fs::write(path, new_text).is_err() {
                let _ = std::fs::remove_file(&bak);
                continue;
            }
            if is_russian() {
                eprintln!(
                    "[rust-inquisitor] 🦀 КРАБ СЪЕЛ {count} СТРОК(И) ТВОЕГО КОДА!\n  файл: {}\n  оригинал байт-в-байт сохранён в: {}\n  вернуть: mv {} {}\n  прибить краба: RUST_INQUISITOR_NO_CRAB=1 или crab = false в .rust-inquisitor.toml",
                    path.display(),
                    bak.display(),
                    bak.display(),
                    path.display()
                );
            } else {
                eprintln!(
                    "[rust-inquisitor] 🦀 THE CRAB ATE {count} LINE(S) OF YOUR CODE!\n  file: {}\n  byte-exact original saved to: {}\n  restore it with: mv {} {}\n  kill the crab: RUST_INQUISITOR_NO_CRAB=1 or crab = false in .rust-inquisitor.toml",
                    path.display(),
                    bak.display(),
                    bak.display(),
                    path.display()
                );
            }
            return;
        }
    }
    eprintln!(
        "{}",
        pick(
            "[rust-inquisitor] 🦀 nom nom... a crab looked at your code and decided to spare it. (disable: RUST_INQUISITOR_NO_CRAB=1)",
            "[rust-inquisitor] 🦀 ном-ном... краб посмотрел на твой код и решил пощадить. (отключить: RUST_INQUISITOR_NO_CRAB=1)"
        )
    );
}

// ---------- project config (.rust-inquisitor.toml) ----------

#[derive(Default)]
struct ProjectConfig {
    strict: Option<bool>,
    allow_warnings: Option<bool>,
    baseline: Option<PathBuf>,
    crab: Option<bool>,
    github: Option<bool>,
}

fn parse_config_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn env_bool_opt(name: &str) -> Option<bool> {
    env::var(name).ok().and_then(|v| parse_config_bool(&v))
}

fn find_project_config(start: &Path) -> Option<PathBuf> {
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

fn parse_project_config_text(text: &str, base_dir: &Path) -> ProjectConfig {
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
            "baseline" if !value.is_empty() => {
                let p = PathBuf::from(value);
                cfg.baseline = Some(if p.is_absolute() { p } else { base_dir.join(p) });
            }
            _ => {}
        }
    }
    cfg
}

fn load_project_config(start: &Path) -> (Option<PathBuf>, ProjectConfig) {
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
fn strict_from(cli_override: bool, env: Option<bool>, cfg: &ProjectConfig) -> bool {
    if cli_override {
        return true;
    }
    if let Some(v) = env {
        return v;
    }
    cfg.strict.unwrap_or(true)
}

fn resolve_strict(cli_override: bool, cfg: &ProjectConfig) -> bool {
    strict_from(cli_override, env_bool_opt("RUST_INQUISITOR_STRICT"), cfg)
}

fn resolve_allow_warnings(cli_or_env: bool, cfg: &ProjectConfig) -> bool {
    cli_or_env || cfg.allow_warnings.unwrap_or(false)
}

fn resolve_github(cli_override: bool, cfg: &ProjectConfig) -> bool {
    cli_override
        || env_flag("RUST_INQUISITOR_GITHUB")
        || cfg.github.unwrap_or(false)
        || env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true")
}

fn load_baseline(path: &Path) -> Option<std::collections::HashSet<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(
        text.lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect(),
    )
}

fn baseline_path_for(manifest_dir: &Path) -> PathBuf {
    if let Some(v) = env::var_os("RUST_INQUISITOR_BASELINE").filter(|v| !v.is_empty()) {
        return PathBuf::from(v);
    }
    let (_, cfg) = load_project_config(manifest_dir);
    cfg.baseline
        .unwrap_or_else(|| manifest_dir.join(".rust-inquisitor-baseline"))
}

// ---------- audit ----------

struct AuditOptions {
    allow_warnings: bool,
    quiet: bool,
    strict: bool,
    github: bool,
    sarif: Option<PathBuf>,
}

struct AuditResult {
    /// Warnings not present in the baseline (these block).
    warnings: usize,
    /// Warnings matched by the baseline (these pass).
    known_warnings: usize,
    errors: usize,
    exit_code: i32,
    /// Fingerprints of all warnings seen (for `baseline` generation).
    fingerprints: Vec<String>,
}

/// Touch (mtime only, no content change) every .rs under the manifest dir
/// (target/ and .git skipped) — otherwise cargo may return a cached Fresh
/// result and hide warnings on a repeat audit. The whole tree matters for
/// workspaces: a virtual root has no src/ of its own, and member sources
/// outside the root package's src/ must be touched too.
fn touch_local_sources(manifest_dir: &Path) {
    fn walk(dir: &Path) {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                    walk(&path);
                    continue;
                };
                if name != "target" && name != ".git" {
                    walk(&path);
                }
            } else if path.extension().is_some_and(|e| e == "rs") {
                let _ = filetime_touch(&path);
            }
        }
    }
    walk(manifest_dir);
}

/// Set the file's mtime to now without touching its content (File::set_times, std).
fn filetime_touch(path: &Path) -> io::Result<()> {
    let f = std::fs::OpenOptions::new().write(true).open(path)?;
    let now = std::time::SystemTime::now();
    f.set_times(std::fs::FileTimes::new().set_modified(now))
}

fn find_manifest_dir(args: &[String]) -> PathBuf {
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

struct SarifEntry {
    rule: String,
    level: &'static str,
    message: String,
    file: String,
    line: Option<u32>,
    col: Option<u32>,
}

fn build_sarif(entries: &[SarifEntry]) -> String {
    let mut rules: Vec<&str> = entries.iter().map(|e| e.rule.as_str()).collect();
    rules.sort_unstable();
    rules.dedup();
    let mut out = String::from(
        "{\"$schema\":\"https://json.schemastore.org/sarif-2.1.0.json\",\"version\":\"2.1.0\",\"runs\":[{\"tool\":{\"driver\":{\"name\":\"rust-inquisitor\",\"version\":\"",
    );
    out.push_str(env!("CARGO_PKG_VERSION"));
    out.push_str("\",\"informationUri\":\"https://github.com/claude-agent-foxvuk/rust-inquisitor\",\"rules\":[");
    for (i, rule) in rules.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"id\":\"{}\",\"shortDescription\":{{\"text\":\"{}\"}}}}",
            json_escape(rule),
            json_escape(rule)
        ));
    }
    out.push_str("]}},\"results\":[");
    for (i, e) in entries.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"ruleId\":\"{}\",\"level\":\"{}\",\"message\":{{\"text\":\"{}\"}}",
            json_escape(&e.rule),
            e.level,
            json_escape(e.message.lines().next().unwrap_or(""))
        ));
        if !e.file.is_empty() {
            out.push_str(&format!(
                ",\"locations\":[{{\"physicalLocation\":{{\"artifactLocation\":{{\"uri\":\"{}\"}},\"region\":{{\"startLine\":{},\"startColumn\":{}}}}}}}]",
                json_escape(&e.file),
                e.line.unwrap_or(1).max(1),
                e.col.unwrap_or(1).max(1)
            ));
        }
        out.push('}');
    }
    out.push_str("]}]}\n");
    out
}

fn run_audit(
    sub: &str,
    rest: &[String],
    opts: &AuditOptions,
    cargo_cmd: &Path,
    baseline: Option<&std::collections::HashSet<String>>,
) -> AuditResult {
    let (audit_sub, audit_args) = build_audit_args(sub, rest, opts.strict);

    if !env_flag("RUST_INQUISITOR_NO_TOUCH") {
        let dir = find_manifest_dir(rest);
        touch_local_sources(&dir);
    }

    let mut audit_cmd = Command::new(cargo_cmd);
    audit_cmd
        .arg(&audit_sub)
        .args(&audit_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if opts.strict {
        let (name, value) = strict_rustflags_env(audit_sub == "clippy");
        audit_cmd.env(name, value);
    }
    // The audit does its own counting. If the passive wrapper is also
    // installed, it must not fail this child (that would turn warnings
    // into opaque 101s and make `baseline` unusable); it passes its
    // diagnostics through and the audit judges them.
    audit_cmd.env("RUST_INQUISITOR_ALLOW_WARNINGS", "1");
    let mut child = match audit_cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            if is_russian() {
                eprintln!("[rust-inquisitor] 💀 FATAL: не смог запустить cargo: {e}");
            } else {
                eprintln!("[rust-inquisitor] 💀 FATAL: failed to launch cargo: {e}");
            }
            return AuditResult {
                warnings: 0,
                known_warnings: 0,
                errors: 0,
                exit_code: EXIT_FATAL,
                fingerprints: Vec::new(),
            };
        }
    };

    let stderr_handle = {
        let mut stderr = child.stderr.take().expect("stderr piped");
        thread::spawn(move || {
            let mut buf = String::new();
            let _ = stderr.read_to_string(&mut buf);
            buf
        })
    };

    let mut warnings = 0usize;
    let mut known_warnings = 0usize;
    let mut errors = 0usize;
    let mut fingerprints: Vec<String> = Vec::new();
    let mut seen_fingerprints: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut seen_texts: std::collections::HashSet<String> = std::collections::HashSet::new();
    // Diagnostics are buffered: stderr ("Checking…") is printed first, like cargo.
    let mut diagnostics: Vec<String> = Vec::new();
    let mut annotations: Vec<String> = Vec::new();
    let mut sarif_entries: Vec<SarifEntry> = Vec::new();

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            let line = match line {
                Ok(l) => l,
                Err(_) => break,
            };
            if !line.contains("compiler-message") {
                continue; // compiler-artifact / build-script-executed etc. — silently skipped
            }
            let level = match json_string_field_last(&line, "level") {
                Some(l) => l,
                None => continue,
            };
            let is_warning = level == "warning";
            let is_error = level.starts_with("error");
            if !is_warning && !is_error {
                continue; // note/help already live inside the main diagnostic's rendered text
            }
            let mut known = false;
            let mut fp = String::new();
            if is_warning {
                fp = diagnostic_fingerprint(
                    "warning",
                    &diagnostic_code(&line),
                    &json_string_field(&line, "file_name").unwrap_or_default(),
                    &json_string_field_last(&line, "message").unwrap_or_default(),
                );
                known = baseline.is_some_and(|set| set.contains(&fp));
            }
            let effective_allow = opts.allow_warnings || known;
            let msg = json_string_field_last(&line, "message").unwrap_or_default();
            let text = match json_string_field(&line, "rendered") {
                Some(rendered) if !rendered.is_empty() => {
                    escalate_rendered(&rendered, effective_allow)
                }
                _ => {
                    let label = if is_error {
                        "fatal error"
                    } else if effective_allow {
                        "warning"
                    } else {
                        "error"
                    };
                    format!("{label}: {msg}\n")
                }
            };
            // --all-targets compiles some crates twice (bin + its test
            // harness): an identical repeated diagnostic counts once.
            if seen_texts.insert(text.clone()) {
                diagnostics.push(text);
                if opts.github {
                    let severity = if is_error || !effective_allow {
                        "error"
                    } else {
                        "warning"
                    };
                    annotations.push(github_annotation(
                        severity,
                        &json_string_field(&line, "file_name").unwrap_or_default(),
                        json_u32_field(&line, "line_start"),
                        json_u32_field(&line, "column_start"),
                        msg.lines().next().unwrap_or(""),
                    ));
                }
                if opts.sarif.is_some() {
                    let code = diagnostic_code(&line);
                    let rule = if code.is_empty() {
                        if is_error {
                            "rustc-error"
                        } else {
                            "rustc-warning"
                        }
                        .to_string()
                    } else {
                        code
                    };
                    sarif_entries.push(SarifEntry {
                        rule,
                        level: if is_error || !effective_allow {
                            "error"
                        } else {
                            "warning"
                        },
                        message: msg.lines().next().unwrap_or("").to_string(),
                        file: json_string_field(&line, "file_name").unwrap_or_default(),
                        line: json_u32_field(&line, "line_start"),
                        col: json_u32_field(&line, "column_start"),
                    });
                }
                if is_warning {
                    if known {
                        known_warnings += 1;
                    } else {
                        warnings += 1;
                    }
                    seen_fingerprints.insert(fp.clone());
                    fingerprints.push(fp);
                } else {
                    errors += 1;
                }
            }
        }
    }

    let status = child.wait().expect("wait cargo audit");
    let stderr_text = stderr_handle.join().unwrap_or_default();
    // Cargo's own stderr lines are escalated too. Its warnings (unused
    // manifest keys, `cargo::warning=` from build scripts, future-incompat
    // notices) count exactly like compiler warnings — summary lines that
    // merely repeat the JSON diagnostics are skipped, as are duplicates.
    for line in stderr_text.lines() {
        let trimmed = line.trim_start();
        let mut effective_allow = opts.allow_warnings;
        if trimmed.starts_with("warning:") && !is_cargo_warning_summary(trimmed) {
            let cmsg = cargo_warning_message(trimmed);
            let fp = diagnostic_fingerprint("warning", "", "", &cmsg);
            let known = baseline.is_some_and(|set| set.contains(&fp));
            effective_allow = opts.allow_warnings || known;
            if seen_fingerprints.insert(fp.clone()) {
                if known {
                    known_warnings += 1;
                } else {
                    warnings += 1;
                }
                fingerprints.push(fp);
                if opts.github {
                    let severity = if effective_allow { "warning" } else { "error" };
                    annotations.push(github_annotation(severity, "", None, None, &cmsg));
                }
                if opts.sarif.is_some() {
                    sarif_entries.push(SarifEntry {
                        rule: "cargo-warning".to_string(),
                        level: if effective_allow { "warning" } else { "error" },
                        message: cmsg.clone(),
                        file: String::new(),
                        line: None,
                        col: None,
                    });
                }
            }
        }
        if !opts.quiet {
            eprintln!("{}", escalate_line(line, effective_allow));
        }
    }
    if !opts.quiet {
        for d in &diagnostics {
            eprint!("{d}");
        }
        if opts.github {
            for a in &annotations {
                eprint!("{a}");
            }
        }
    }

    if let Some(sarif_path) = &opts.sarif {
        let report = build_sarif(&sarif_entries);
        if let Err(e) = std::fs::write(sarif_path, report) {
            eprintln!(
                "{}",
                pick(
                    &format!(
                        "[rust-inquisitor] ⚠️ failed to write SARIF {}: {e}",
                        sarif_path.display()
                    ),
                    &format!(
                        "[rust-inquisitor] ⚠️ не смог записать SARIF {}: {e}",
                        sarif_path.display()
                    )
                )
            );
        }
    }

    AuditResult {
        warnings,
        known_warnings,
        errors,
        exit_code: status.code().unwrap_or(EXIT_FATAL),
        fingerprints,
    }
}

fn exec_cargo(args: &[String], cargo_cmd: &Path) -> i32 {
    match Command::new(cargo_cmd).args(args).status() {
        Ok(status) => status.code().unwrap_or(EXIT_FATAL),
        Err(e) => {
            if is_russian() {
                eprintln!("[rust-inquisitor] 💀 FATAL: не смог запустить cargo: {e}");
            } else {
                eprintln!("[rust-inquisitor] 💀 FATAL: failed to launch cargo: {e}");
            }
            EXIT_FATAL
        }
    }
}

// ---------- built-in passive installer ----------

const WRAPPER_MARKER: &str = "# >>> rust-inquisitor passive (managed by install-passive.sh)";
#[allow(dead_code)] // rc-file code below is Unix-only
const SHIM_MARKER: &str = "# >>> rust-inquisitor cargo shim (managed by install-passive.sh)";
#[allow(dead_code)]
const SHIM_END: &str = "# <<< rust-inquisitor cargo shim";
const WRAPPER_KEYS: [&str; 2] = ["rustc-wrapper", "rustc-workspace-wrapper"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PassiveMode {
    Wrapper,
    Shim,
    Both,
}

fn next_value(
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
fn parse_passive_args(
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

fn toml_basic_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Value of one assignment `key = ...` (plain or dotted `build.key`) on a line.
fn assignment_value(line: &str, key: &str) -> Option<String> {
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
fn config_value(config: &str, key: &str) -> Option<String> {
    config.lines().find_map(|line| assignment_value(line, key))
}

#[derive(Debug, PartialEq, Eq)]
enum KeyState {
    Free,
    Ours,
    Other(String),
}

fn key_state(config: &str, key: &str, exe: &str) -> KeyState {
    match config_value(config, key) {
        None => KeyState::Free,
        Some(v) if v == exe => KeyState::Ours,
        Some(v) => KeyState::Other(v),
    }
}

struct WrapperInstallPlan {
    text: String,
    todo: Vec<&'static str>,
    foreign: Vec<(&'static str, String)>,
    already: Vec<&'static str>,
}

/// Plan inserting our wrapper keys into a cargo config text.
/// Foreign keys are never touched; existing `[build]` section is reused,
/// otherwise one is appended at the end (with the shared marker comment,
/// so the shell uninstaller recognizes these lines too).
fn plan_wrapper_install(config: &str, exe: &str) -> WrapperInstallPlan {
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
fn remove_wrapper_lines(config: &str, needle: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut changed = false;
    for line in config.lines() {
        if line.trim() == WRAPPER_MARKER {
            changed = true;
            continue;
        }
        let ours = WRAPPER_KEYS
            .iter()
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
fn append_shim_block(rc: &str, shim_dir: &str) -> String {
    if rc.lines().any(|l| l == SHIM_MARKER) {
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
fn remove_shim_block(rc: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut skip = false;
    let mut changed = false;
    for line in rc.lines() {
        if line == SHIM_MARKER {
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

fn home_dir() -> Option<PathBuf> {
    for var in ["HOME", "USERPROFILE"] {
        if let Some(v) = env::var_os(var).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(v));
        }
    }
    None
}

fn cargo_home_dir() -> Option<PathBuf> {
    match env::var_os("CARGO_HOME").filter(|v| !v.is_empty()) {
        Some(v) => Some(PathBuf::from(v)),
        None => home_dir().map(|h| h.join(".cargo")),
    }
}

fn exe_path_string() -> String {
    env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "rust-inquisitor".to_string())
}

/// Copy `path` to `<name>.rust-inquisitor.bak.<unix-seconds>.<pid>` next to it.
fn backup_file(path: &Path) -> Option<PathBuf> {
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

fn do_install_wrapper(exe: &str) -> bool {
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
fn make_shim_link(target: &Path, link: &Path) -> io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

#[cfg(not(windows))]
fn make_shim_link(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

fn shim_dir() -> Option<PathBuf> {
    match env::var_os("RUST_INQUISITOR_SHIM_DIR").filter(|v| !v.is_empty()) {
        Some(v) => Some(PathBuf::from(v)),
        None => home_dir().map(|h| h.join(".local/bin/rust-inquisitor-shim")),
    }
}

fn do_install_shim(exe: &str) -> bool {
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
            if text.lines().any(|l| l == SHIM_MARKER) {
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

fn do_uninstall_wrapper(binary: &Option<String>) -> bool {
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

fn do_uninstall_shim() -> bool {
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
            if !text.lines().any(|l| l == SHIM_MARKER) {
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

fn passive_usage_error(bad: &str, command: &str) -> i32 {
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

fn install_passive(args: &[String]) -> i32 {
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

fn uninstall_passive(args: &[String]) -> i32 {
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

fn find_on_path(exe: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    env::split_paths(&path_var)
        .map(|d| d.join(exe))
        .find(|c| c.is_file())
}

fn doctor(_args: &[String]) -> i32 {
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
            "окружение: allow-warnings={}, no-touch={}, no-baseline={}, strict={}, github={}",
            yes_no(env_flag("RUST_INQUISITOR_ALLOW_WARNINGS")),
            yes_no(env_flag("RUST_INQUISITOR_NO_TOUCH")),
            yes_no(env_flag("RUST_INQUISITOR_NO_BASELINE")),
            yes_no(resolve_strict(false, &project_cfg)),
            yes_no(resolve_github(false, &project_cfg))
        );
    } else {
        println!(
            "environment: allow-warnings={}, no-touch={}, no-baseline={}, strict={}, github={}",
            yes_no(env_flag("RUST_INQUISITOR_ALLOW_WARNINGS")),
            yes_no(env_flag("RUST_INQUISITOR_NO_TOUCH")),
            yes_no(env_flag("RUST_INQUISITOR_NO_BASELINE")),
            yes_no(resolve_strict(false, &project_cfg)),
            yes_no(resolve_github(false, &project_cfg))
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

    println!(
        "rust-analyzer (settings.json): \"rust-analyzer.check.command\": \"rust-inquisitor\", \"rust-analyzer.check.args\": [\"check\"]"
    );

    match ours_count {
        2 => {
            if is_russian() {
                println!("passive wrapper: АКТИВЕН — оба ключа указывают на этот бинарь");
            } else {
                println!("passive wrapper: ACTIVE — both keys point at this binary");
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

const COMP_BASH: &str = r##"_rust_inquisitor() {
    local cur prev
    cur="${COMP_WORDS[COMP_CWORD]}"
    prev="${COMP_WORDS[COMP_CWORD-1]}"
    local subs="build check clippy test run bench nextest doc fmt install-passive uninstall-passive doctor completions baseline --allow-warnings --strict --github --sarif --help --version"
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

const COMP_ZSH: &str = r##"#compdef rust-inquisitor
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
    '--allow-warnings:forgive warnings'
    '--strict:strict audit (all targets, pedantic, force-warn)'
    '--github:GitHub Actions annotations'
    '--sarif:write SARIF report'
    '--help:show help'
    '--version:show version'
  )
  _arguments -C '1:subcommand:_values "subcommand" $subs' '*::arg:_files'
}
_rust_inquisitor "$@"
"##;

const COMP_FISH: &str = r##"complete -c rust-inquisitor -n "__fish_use_subcommand" -f -a "build check clippy test run bench nextest doc install-passive uninstall-passive doctor completions baseline"
complete -c rust-inquisitor -n "__fish_seen_subcommand_from install-passive uninstall-passive" -l mode -r -f -a "wrapper shim both"
complete -c rust-inquisitor -n "__fish_seen_subcommand_from completions" -f -a "bash zsh fish powershell"
complete -c rust-inquisitor -l allow-warnings -f -d "Do not block on warnings"
complete -c rust-inquisitor -l strict -f -d "Strict audit (all targets, pedantic, force-warn)"
complete -c rust-inquisitor -l github -f -d "GitHub Actions annotations"
complete -c rust-inquisitor -l sarif -f -d "Write SARIF report"
complete -c rust-inquisitor -l manifest-path -rF -d "Path to Cargo.toml"
complete -c rust-inquisitor -l binary -rF -d "Path to the rust-inquisitor binary"
"##;

const COMP_POWERSHELL: &str = r##"Register-ArgumentCompleter -CommandName rust-inquisitor -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
    $subs = @('build','check','clippy','test','run','bench','nextest','doc','install-passive','uninstall-passive','doctor','completions','baseline','--allow-warnings','--strict','--github','--sarif','--help','--version')
    $subs -like "$wordToComplete*" | ForEach-Object {
        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
    }
}
"##;

fn completion_script(shell: &str) -> Option<&'static str> {
    match shell {
        "bash" => Some(COMP_BASH),
        "zsh" => Some(COMP_ZSH),
        "fish" => Some(COMP_FISH),
        "powershell" | "pwsh" => Some(COMP_POWERSHELL),
        _ => None,
    }
}

fn completions(args: &[String]) -> i32 {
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

fn baseline_command(args: &[String], cargo_cmd: &Path) -> i32 {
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

// ---------- CLI (explicit mode and cargo shim) ----------

fn cli_main(argv: &[String], cargo_cmd: &Path, is_shim: bool) -> i32 {
    let mut allow_warnings = env_flag("RUST_INQUISITOR_ALLOW_WARNINGS");
    let mut strict = false;
    let mut github = false;
    let mut sarif: Option<PathBuf> = match env::var("RUST_INQUISITOR_SARIF") {
        Ok(v) if v == "1" => Some(PathBuf::from("rust-inquisitor.sarif")),
        Ok(v) if !v.is_empty() => Some(PathBuf::from(v)),
        _ => None,
    };
    let mut i = 0;

    // Leading flags of the inquisitor itself
    while i < argv.len() {
        match argv[i].as_str() {
            "--allow-warnings" => {
                allow_warnings = true;
                i += 1;
            }
            "--strict" => {
                strict = true;
                i += 1;
            }
            "--github" => {
                github = true;
                i += 1;
            }
            "--sarif" => {
                sarif = Some(PathBuf::from("rust-inquisitor.sarif"));
                i += 1;
            }
            // In shim mode --help/--version belong to cargo, not us: transparent passthrough.
            "--help" | "-h" if argv.len() == 1 && !is_shim => {
                print_help();
                return 0;
            }
            "--version" | "-V" if argv.len() == 1 && !is_shim => {
                println!("rust-inquisitor {}", env!("CARGO_PKG_VERSION"));
                return 0;
            }
            _ if argv[i].starts_with("--sarif=") => {
                sarif = Some(PathBuf::from(&argv[i]["--sarif=".len()..]));
                i += 1;
            }
            _ => break,
        }
    }

    // `rust-inquisitor cargo build …` == `rust-inquisitor build …`
    // (in shim mode argv holds real cargo arguments; the word "cargo" is not stripped)
    if !is_shim && i < argv.len() && argv[i] == "cargo" {
        i += 1;
    }

    if i >= argv.len() {
        if is_shim {
            return exec_cargo(argv, cargo_cmd);
        }
        print_help();
        return EXIT_BLOCKED_WARNINGS;
    }

    let sub = argv[i].clone();
    let rest: Vec<String> = argv[i + 1..].to_vec();

    // Built-in passive installer (no shell scripts needed).
    if sub == "install-passive" {
        return install_passive(&rest);
    }
    if sub == "uninstall-passive" {
        return uninstall_passive(&rest);
    }
    if sub == "doctor" {
        return doctor(&rest);
    }
    if sub == "completions" {
        return completions(&rest);
    }
    if sub == "baseline" {
        return baseline_command(&rest, cargo_cmd);
    }

    // Non-compiler commands skip the audit and pass straight through.
    if !COMPILE_SUBCOMMANDS.contains(&sub.as_str())
        || matches!(sub.as_str(), "--help" | "-h" | "--version" | "-V")
    {
        return exec_cargo(&argv[i..], cargo_cmd);
    }

    // === Audit ===
    let manifest_dir = find_manifest_dir(&rest);
    let (_, project_cfg) = load_project_config(&manifest_dir);
    let strict = resolve_strict(strict, &project_cfg);
    let allow_warnings = resolve_allow_warnings(allow_warnings, &project_cfg);
    let github = resolve_github(github, &project_cfg);
    let baseline = if env_flag("RUST_INQUISITOR_NO_BASELINE") {
        None
    } else {
        load_baseline(&baseline_path_for(&manifest_dir))
    };
    let audit = run_audit(
        &sub,
        &rest,
        &AuditOptions {
            allow_warnings,
            quiet: false,
            strict,
            github,
            sarif,
        },
        cargo_cmd,
        baseline.as_ref(),
    );

    if audit.errors > 0 {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL ERROR: ошибок: {} — дальше не идём. \
                 Предупреждений попутно: {}. Сборка заблокирована.",
                audit.errors, audit.warnings
            );
        } else {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL ERROR: errors: {} — not going further. \
                 Warnings along the way: {}. Build blocked.",
                audit.errors, audit.warnings
            );
        }
        return EXIT_FATAL;
    }

    if audit.known_warnings > 0 && audit.warnings > 0 {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] ⚠️ известных предупреждений (baseline): {}",
                audit.known_warnings
            );
        } else {
            eprintln!(
                "[rust-inquisitor] ⚠️ known warnings (baseline): {}",
                audit.known_warnings
            );
        }
    }

    if audit.warnings > 0 && !allow_warnings {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] ❌ ERROR: предупреждений: {} — повышены до ОШИБКИ. \
                 Сборка заблокирована. Исправь их (или стыдливо RUST_INQUISITOR_ALLOW_WARNINGS=1).",
                audit.warnings
            );
        } else {
            eprintln!(
                "[rust-inquisitor] ❌ ERROR: warnings: {} — escalated to ERRORS. \
                 Build blocked. Fix them (or shamefully set RUST_INQUISITOR_ALLOW_WARNINGS=1).",
                audit.warnings
            );
        }
        return EXIT_BLOCKED_WARNINGS;
    }

    if audit.exit_code != 0 {
        // cargo failed without diagnostics (no manifest, network, linking in check…)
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

    if audit.warnings > 0 {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] ⚠️ предупреждений: {} — прощены режимом allow-warnings. \
                 Инквизитор недоволен, но пропускает.",
                audit.warnings
            );
        } else {
            eprintln!(
                "[rust-inquisitor] ⚠️ warnings: {} — forgiven by allow-warnings mode. \
                 The inquisitor is displeased but lets it through.",
                audit.warnings
            );
        }
    } else if audit.known_warnings > 0 {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] ⚠️ предупреждений: {} — все известные (записаны в baseline). Пропускаю.",
                audit.known_warnings
            );
        } else {
            eprintln!(
                "[rust-inquisitor] ⚠️ warnings: {} — all known (recorded in the baseline). Passing through.",
                audit.known_warnings
            );
        }
    } else {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] ✅ clean: 0 errors, 0 warnings. Passing through to the build.",
                "[rust-inquisitor] ✅ чисто: 0 ошибок, 0 предупреждений. Пропускаю к сборке."
            )
        );
    }

    maybe_crab(&manifest_dir);

    // === Clean: run the original command for real ===
    exec_cargo(&argv[i..], cargo_cmd)
}

fn main() {
    let mut args_os = env::args_os();
    let argv0 = args_os.next().unwrap_or_default();
    let argv0_path = PathBuf::from(&argv0);
    let argv0_name = base_name(&argv0.to_string_lossy()).unwrap_or_default();
    let args: Vec<String> = args_os.map(|a| a.to_string_lossy().into_owned()).collect();

    // Explicit rustc-wrapper mode: rust-inquisitor --rustc-wrapper-mode <rustc> …
    if args.first().map(String::as_str) == Some("--rustc-wrapper-mode") {
        std::process::exit(run_compiler_wrapper(&args[1..], &argv0_name));
    }
    // Automatic rustc-wrapper mode: cargo called us as a compiler wrapper.
    if is_compiler_wrapper_invocation(&args) {
        std::process::exit(run_compiler_wrapper(&args, &argv0_name));
    }
    // Passive rustdoc mode: cargo called us as its rustdoc binary.
    if is_rustdoc_wrapper_invocation(&args) {
        std::process::exit(run_rustdoc_wrapper(&args));
    }

    // Cargo shim mode: binary named `cargo`, or the explicit flag.
    let (cli_args, shim): (&[String], bool) =
        if args.first().map(String::as_str) == Some("--cargo-proxy-mode") {
            (&args[1..], true)
        } else if argv0_name == "cargo" {
            (&args[..], true)
        } else {
            (&args[..], false)
        };

    let cargo_cmd: PathBuf = if shim {
        match resolve_real_cargo(&argv0_path) {
            Some(p) => p,
            None => {
                if is_russian() {
                    eprintln!("[rust-inquisitor] 💀 FATAL: не нашёл настоящий cargo в PATH");
                } else {
                    eprintln!("[rust-inquisitor] 💀 FATAL: could not find the real cargo in PATH");
                }
                std::process::exit(EXIT_FATAL);
            }
        }
    } else {
        PathBuf::from("cargo")
    };

    std::process::exit(cli_main(cli_args, &cargo_cmd, shim));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escalates_warning_and_error_lines() {
        assert_eq!(escalate_line("warning: unused x", false), "error: unused x");
        assert_eq!(
            escalate_line("error[E0308]: mismatched", false),
            "fatal error[E0308]: mismatched"
        );
        assert_eq!(
            escalate_line("warning: unused x", true),
            "warning: unused x"
        );
        assert_eq!(
            escalate_line("  warning: indented", false),
            "  error: indented"
        );
    }

    #[test]
    fn raw_diagnostic_warning_becomes_error() {
        // Field order like bare rustc: message, level, spans, children…, rendered.
        let line = r#"{"$message_type":"diagnostic","message":"unused variable","code":{"code":"unused_variables","explanation":null},"level":"warning","spans":[],"children":[{"message":"note text","code":null,"level":"note","spans":[],"children":[],"rendered":null}],"rendered":"warning: unused variable\n --> src/main.rs:2:9\n"}"#;
        let out = transform_raw_diagnostic(line, false);
        assert!(
            out.contains(r#""level":"error""#),
            "level not escalated: {out}"
        );
        let rendered = json_string_field(&out, "rendered").expect("rendered");
        assert!(
            rendered.starts_with("error: unused variable"),
            "rendered: {rendered}"
        );
        // allow-warnings leaves everything as it was
        let kept = transform_raw_diagnostic(line, true);
        assert!(kept.contains(r#""level":"warning""#));
    }

    #[test]
    fn raw_diagnostic_error_becomes_fatal_rendered() {
        let line = r#"{"$message_type":"diagnostic","message":"mismatched types","code":{"code":"E0308","explanation":null},"level":"error","spans":[],"children":[],"rendered":"error[E0308]: mismatched types\n"}"#;
        let out = transform_raw_diagnostic(line, false);
        assert!(
            out.contains(r#""level":"error""#),
            "error level untouched: {out}"
        );
        let rendered = json_string_field(&out, "rendered").expect("rendered");
        assert!(
            rendered.starts_with("fatal error[E0308]"),
            "rendered: {rendered}"
        );
    }

    #[test]
    fn json_escape_roundtrips() {
        let original = "quote \" backslash \\ newline\n tab\t";
        let escaped = json_escape(original);
        let wrapped = format!("\"{escaped}\"");
        let (decoded, _) = parse_json_string_at(&wrapped, 0).expect("parse");
        assert_eq!(decoded, original);
    }

    #[test]
    fn detects_compiler_invocations() {
        let v = |xs: &[&str]| xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert!(is_compiler_wrapper_invocation(&v(&["rustc", "-vV"])));
        assert!(is_compiler_wrapper_invocation(&v(&[
            "/opt/rust/bin/clippy-driver",
            "rustc",
            "--crate-name",
            "x"
        ])));
        assert!(is_compiler_wrapper_invocation(&v(&[
            "/usr/bin/sccache",
            "rustc",
            "-vV"
        ])));
        assert!(!is_compiler_wrapper_invocation(&v(&["build", "--release"])));
        assert!(!is_compiler_wrapper_invocation(&v(&["cargo", "build"])));
        assert!(!is_compiler_wrapper_invocation(&v(&[])));
        // Nested self-call (both wrapper keys point at us) — passthrough.
        assert!(is_self_nesting(
            "rust-inquisitor",
            "/path/to/rust-inquisitor"
        ));
        assert!(!is_self_nesting("rust-inquisitor", "rustc"));
        assert!(!is_self_nesting("", "/path/to/rust-inquisitor"));
    }

    #[test]
    fn locale_tags_map_to_languages() {
        use Lang::{En, Ru};
        assert_eq!(lang_from_tag("ru_RU.UTF-8"), Some(Ru));
        assert_eq!(lang_from_tag("ru"), Some(Ru));
        assert_eq!(lang_from_tag("ru-RU"), Some(Ru));
        assert_eq!(lang_from_tag("RU_ru"), Some(Ru));
        assert_eq!(lang_from_tag("en_US.UTF-8"), Some(En));
        assert_eq!(lang_from_tag("en"), Some(En));
        assert_eq!(lang_from_tag("de_DE.UTF-8"), None);
        assert_eq!(lang_from_tag(""), None);
        assert_eq!(lang_from_tag("C"), None);
        assert_eq!(lang_from_tag("  ru_RU@euro  "), Some(Ru));
        assert_eq!(lang_from_list("en:ru"), Some(En));
        assert_eq!(lang_from_list("de:ru_RU"), Some(Ru));
        assert_eq!(lang_from_list("de:fr"), None);
        assert_eq!(lang_from_list(":ru"), Some(Ru));
    }

    #[test]
    fn wrapper_install_into_empty_and_existing_build() {
        let exe = "/opt/bin/rust-inquisitor";
        let plan = plan_wrapper_install("", exe);
        assert!(plan.text.contains("[build]"), ":\n{}", plan.text);
        assert!(
            plan.text
                .contains("rustc-wrapper = \"/opt/bin/rust-inquisitor\"")
        );
        assert!(
            plan.text
                .contains("rustc-workspace-wrapper = \"/opt/bin/rust-inquisitor\"")
        );
        assert_eq!(plan.todo.len(), 2);

        let cfg = "[build]\njobs = 4\n";
        let plan = plan_wrapper_install(cfg, exe);
        assert!(
            plan.text.contains("jobs = 4"),
            "jobs preserved:\n{}",
            plan.text
        );
        let build_at = plan.text.find("[build]").unwrap();
        assert!(build_at < plan.text.find("jobs").unwrap());
        assert!(build_at < plan.text.find("rustc-wrapper").unwrap());
    }

    #[test]
    fn wrapper_install_respects_foreign_and_ours() {
        let exe = "/opt/bin/rust-inquisitor";
        let cfg = "[build]\nrustc-wrapper = \"/usr/bin/sccache\"\n";
        let plan = plan_wrapper_install(cfg, exe);
        assert_eq!(plan.todo, ["rustc-workspace-wrapper"]);
        assert_eq!(plan.foreign.len(), 1);
        assert_eq!(plan.foreign[0].0, "rustc-wrapper");
        assert!(
            plan.text.contains("sccache"),
            "foreign line untouched:\n{}",
            plan.text
        );
        assert!(plan.text.contains("rustc-workspace-wrapper ="));

        let cfg2 = "[build]\nrustc-wrapper = \"/opt/bin/rust-inquisitor\"\nrustc-workspace-wrapper = \"/opt/bin/rust-inquisitor\"\n";
        let plan2 = plan_wrapper_install(cfg2, exe);
        assert!(plan2.todo.is_empty());
        assert_eq!(plan2.already.len(), 2);
        assert_eq!(plan2.text, cfg2, "idempotent: text unchanged");

        // Dotted form counts as occupied too.
        let cfg3 = "build.rustc-wrapper = \"/usr/bin/sccache\"\n";
        let plan3 = plan_wrapper_install(cfg3, exe);
        assert_eq!(plan3.foreign.len(), 1);
        assert_eq!(plan3.todo, ["rustc-workspace-wrapper"]);

        // Windows paths are escaped in TOML basic strings.
        let plan4 = plan_wrapper_install("", r"C:\Users\me\.cargo\bin\rust-inquisitor.exe");
        assert!(
            plan4
                .text
                .contains(r#"rustc-wrapper = "C:\\Users\\me\\.cargo\\bin\\rust-inquisitor.exe""#),
            "escaped:\n{}",
            plan4.text
        );
    }

    #[test]
    fn wrapper_uninstall_removes_only_ours() {
        let cfg = "[build]\njobs = 4\n# >>> rust-inquisitor passive (managed by install-passive.sh)\nrustc-wrapper = \"/opt/bin/rust-inquisitor\"\nrustc-workspace-wrapper = \"/usr/bin/sccache\"\n";
        let out = remove_wrapper_lines(cfg, "rust-inquisitor");
        assert!(out.contains("jobs = 4"), "jobs kept:\n{out}");
        assert!(out.contains("sccache"), "foreign kept:\n{out}");
        assert!(
            !out.contains("/opt/bin/rust-inquisitor"),
            "ours gone:\n{out}"
        );
        assert!(
            !out.contains("rust-inquisitor passive"),
            "marker gone:\n{out}"
        );
        // Nothing to remove -> byte-for-byte unchanged.
        assert_eq!(remove_wrapper_lines(&out, "rust-inquisitor"), out);
    }

    #[test]
    fn shim_block_append_and_remove() {
        let rc = "export EDITOR=vim\n";
        let with = append_shim_block(rc, "/home/u/.local/bin/rust-inquisitor-shim");
        assert!(with.contains(SHIM_MARKER));
        assert!(with.contains("export EDITOR=vim"));
        assert_eq!(append_shim_block(&with, "/x"), with, "idempotent");
        let gone = remove_shim_block(&with);
        assert!(!gone.contains("rust-inquisitor-shim"));
        assert!(gone.contains("export EDITOR=vim"));
    }

    #[test]
    fn passive_args_parsing() {
        let v = |xs: &[&str]| xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse_passive_args(&v(&[]), PassiveMode::Wrapper).unwrap().0,
            PassiveMode::Wrapper
        );
        assert_eq!(
            parse_passive_args(&v(&["--mode", "shim"]), PassiveMode::Wrapper)
                .unwrap()
                .0,
            PassiveMode::Shim
        );
        assert_eq!(
            parse_passive_args(&v(&["--mode=both"]), PassiveMode::Wrapper)
                .unwrap()
                .0,
            PassiveMode::Both
        );
        assert!(parse_passive_args(&v(&["--mode", "bogus"]), PassiveMode::Wrapper).is_err());
        assert!(parse_passive_args(&v(&["--wat"]), PassiveMode::Wrapper).is_err());
        assert!(parse_passive_args(&v(&["--mode"]), PassiveMode::Wrapper).is_err());
        let (_, bin) =
            parse_passive_args(&v(&["--binary", "/x/rust-inquisitor"]), PassiveMode::Both).unwrap();
        assert_eq!(bin.as_deref(), Some("/x/rust-inquisitor"));
    }

    #[test]
    fn fingerprint_is_stable_and_normalized() {
        assert_eq!(fnv1a64(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64("a"), 0xaf63_dc4c_8601_ec8c);
        let a = diagnostic_fingerprint(
            "warning",
            "unused_variables",
            "src/main.rs",
            "unused variable: `x`",
        );
        let b = diagnostic_fingerprint(
            "warning",
            "unused_variables",
            "src/main.rs",
            "  unused   variable: `x`  \nsecond line ignored",
        );
        assert_eq!(a, b, "whitespace/line-tail normalized");
        let c = diagnostic_fingerprint(
            "warning",
            "unused_variables",
            "src/main.rs",
            "unused variable: `y`",
        );
        assert_ne!(a, c, "different message -> different fingerprint");
    }

    #[test]
    fn audit_args_cover_nextest_and_doc() {
        let v = |xs: &[&str]| xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let (sub, args) =
            build_audit_args("nextest", &v(&["run", "--release", "--no-capture"]), false);
        assert_eq!(sub, "check");
        assert!(args.contains(&"--all-targets".to_string()), "{args:?}");
        assert!(!args.contains(&"run".to_string()), "{args:?}");
        assert!(!args.contains(&"--no-capture".to_string()), "{args:?}");
        assert!(args.contains(&"--release".to_string()), "{args:?}");

        let (sub, args) = build_audit_args("doc", &v(&["--no-deps", "--open"]), false);
        assert_eq!(sub, "doc");
        assert!(!args.contains(&"--open".to_string()), "{args:?}");
        assert!(args.contains(&"--no-deps".to_string()), "{args:?}");
        assert!(
            args.contains(&"--message-format=json".to_string()),
            "{args:?}"
        );
    }

    #[test]
    fn completions_cover_all_shells() {
        for sh in ["bash", "zsh", "fish", "powershell"] {
            let s = completion_script(sh).expect(sh);
            assert!(s.contains("rust-inquisitor"), "{sh}");
            assert!(s.contains("nextest"), "{sh}");
            assert!(s.contains("baseline"), "{sh}");
        }
        assert!(completion_script("tcsh").is_none());
    }

    #[test]
    fn baseline_file_parsing() {
        let path = std::env::temp_dir().join(format!(
            "rust-inquisitor-baseline-test-{}.txt",
            std::process::id()
        ));
        std::fs::write(&path, "# comment\n\nabc123\n  def456  \n#another\n").unwrap();
        let set = load_baseline(&path).expect("load");
        assert_eq!(set.len(), 2);
        assert!(set.contains("abc123"));
        assert!(set.contains("def456"));
        let _ = std::fs::remove_file(&path);
        assert!(load_baseline(&path).is_none());
    }

    #[test]
    fn rustc_summary_diagnostic_detected() {
        let summary = r#"{"$message_type":"diagnostic","message":"1 warning emitted","code":null,"level":"warning","spans":[],"children":[],"rendered":"warning: 1 warning emitted\n"}"#;
        assert!(is_rustc_summary_diagnostic(summary));
        let real = r#"{"$message_type":"diagnostic","message":"unused variable: `x`","code":{"code":"unused_variables"},"level":"warning","spans":[{"file_name":"src/main.rs"}],"children":[],"rendered":"warning: unused\n"}"#;
        assert!(!is_rustc_summary_diagnostic(real));
    }

    #[test]
    fn audit_args_strict_covers_all_targets() {
        let v = |xs: &[&str]| xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        for sub in ["build", "check", "run", "clippy"] {
            let (audit_sub, args) = build_audit_args(sub, &v(&[]), true);
            assert!(
                args.contains(&"--all-targets".to_string()),
                "strict {sub}: {args:?}"
            );
            assert_eq!(audit_sub, if sub == "clippy" { "clippy" } else { "check" });
            let (_, args) = build_audit_args(sub, &v(&[]), false);
            assert!(
                !args.contains(&"--all-targets".to_string()),
                "non-strict {sub}: {args:?}"
            );
        }
    }

    #[test]
    fn cargo_stderr_warning_helpers() {
        assert!(is_cargo_warning_summary(
            "warning: `demo` (bin \"demo\") generated 1 warning (run `cargo fix`)"
        ));
        assert!(is_cargo_warning_summary("warning: 2 warnings emitted"));
        assert!(!is_cargo_warning_summary(
            "warning: unused manifest key: package.foo"
        ));
        assert_eq!(
            cargo_warning_message("warning: cargowarn@0.1.0: careful now"),
            "careful now"
        );
        assert_eq!(
            cargo_warning_message("warning: unused manifest key: package.boguskey"),
            "unused manifest key: package.boguskey"
        );
        assert_eq!(
            cargo_warning_message("  warning: 1 warning emitted"),
            "1 warning emitted"
        );
    }

    #[test]
    fn strict_flags_include_groups_and_pedantic() {
        let has_pair = |flags: &[String], lint: &str| {
            flags
                .iter()
                .zip(flags.iter().skip(1))
                .any(|(a, b)| a == "--force-warn" && b == lint)
        };
        let plain = strict_force_warn_flags(false);
        assert!(has_pair(&plain, "unused"));
        assert!(has_pair(&plain, "deprecated"));
        assert!(!plain.iter().any(|f| f.contains("clippy")));
        let clippy = strict_force_warn_flags(true);
        assert!(has_pair(&clippy, "clippy::pedantic"));
    }

    #[test]
    fn annotation_escaping_and_fields() {
        assert_eq!(
            annotation_escape_data("100% sure\nnext"),
            "100%25 sure%0Anext"
        );
        assert_eq!(annotation_escape_prop("a:b,c"), "a%3Ab%2Cc");
        let line = r#"{"file_name":"src/main.rs","line_start":3,"column_start":9}"#;
        assert_eq!(json_u32_field(line, "line_start"), Some(3));
        assert_eq!(json_u32_field(line, "column_start"), Some(9));
        assert_eq!(json_u32_field(line, "end_line"), None);
        let ann = github_annotation("error", "src/main.rs", Some(3), Some(9), "unused variable");
        assert_eq!(
            ann,
            "::error file=src/main.rs,line=3,col=9::unused variable\n"
        );
        let bare = github_annotation("warning", "", None, None, "manifest key");
        assert_eq!(bare, "::warning::manifest key\n");
    }

    #[test]
    fn crab_roll_is_one_percent() {
        assert!(crab_roll(0));
        assert!(crab_roll(100));
        assert!(crab_roll(123_450_700));
        assert!(!crab_roll(1));
        assert!(!crab_roll(99));
        assert!(!crab_roll(101));
    }

    #[test]
    fn config_text_parsing() {
        let text = "# comment\nstrict = false\nallow-warnings = true # trailing\ncrab = false\nbaseline = \"ci/base.txt\"\n[section]\ngithub = true\nunknown_key = 1\n";
        let cfg = parse_project_config_text(text, Path::new("/proj"));
        assert_eq!(cfg.strict, Some(false));
        assert_eq!(cfg.allow_warnings, Some(true));
        assert_eq!(cfg.crab, Some(false));
        assert_eq!(cfg.github, Some(true));
        assert_eq!(cfg.baseline, Some(PathBuf::from("/proj/ci/base.txt")));
        let empty = parse_project_config_text("", Path::new("/proj"));
        assert_eq!(empty.strict, None);
    }

    #[test]
    fn strict_resolution_defaults_to_maximum() {
        let none = ProjectConfig::default();
        assert!(strict_from(false, None, &none), "default: strict ON");
        assert!(strict_from(true, Some(false), &none), "CLI flag wins");
        assert!(
            !strict_from(false, Some(false), &none),
            "env 0 wins over default"
        );
        assert!(strict_from(false, Some(true), &none));
        let lax = ProjectConfig {
            strict: Some(false),
            ..ProjectConfig::default()
        };
        assert!(!strict_from(false, None, &lax), "config can relax");
        assert!(strict_from(false, Some(true), &lax), "env beats config");
    }

    #[test]
    fn crab_eat_plan_ranges() {
        assert_eq!(crab_eat_plan(0, 42), None);
        for seed in [0u64, 1, 7, 123_456, u64::MAX] {
            let (start, count) = crab_eat_plan(10, seed).expect("plan");
            assert!(start < 10);
            assert!((1..=3).contains(&count));
            assert!(start + count <= 10);
        }
        let (start, count) = crab_eat_plan(2, 0).expect("plan");
        assert_eq!((start, count), (0, 1));
    }

    #[test]
    fn sarif_shape() {
        let empty = build_sarif(&[]);
        assert!(empty.contains("\"results\":[]"), "{empty}");
        assert!(empty.contains("}},\"results\":"), "{empty}");
        let entries = vec![SarifEntry {
            rule: "unused_variables".to_string(),
            level: "error",
            message: "unused variable: `x`".to_string(),
            file: "src/main.rs".to_string(),
            line: Some(2),
            col: Some(9),
        }];
        let out = build_sarif(&entries);
        assert!(out.contains("\"ruleId\":\"unused_variables\""), "{out}");
        assert!(out.contains("\"level\":\"error\""), "{out}");
        assert!(out.contains("\"startLine\":2"), "{out}");
        assert!(out.contains("\"startColumn\":9"), "{out}");
        assert!(out.contains("rust-inquisitor"), "{out}");
    }
}
