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

const COMPILE_SUBCOMMANDS: &[&str] = &["build", "check", "clippy", "test", "run", "bench"];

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

Exit codes:
  0    clean: no errors, no warnings
  2    there were warnings -> escalated to ERRORS, build blocked
  101  there were errors -> FATAL ERROR (same as cargo)

Environment variables:
  RUST_INQUISITOR_ALLOW_WARNINGS=1   do not block on warnings
  RUST_INQUISITOR_NO_TOUCH=1         do not touch .rs mtimes (audit may miss a warm cache)
  RUST_INQUISITOR_LANG=en|ru         message language (default: system locale)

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

Коды выхода:
  0    чисто: ни ошибок, ни предупреждений
  2    были предупреждения -> повышены до ОШИБКИ, сборка заблокирована
  101  были ошибки -> ФАТАЛЬНАЯ ОШИБКА (как у cargo)

Переменные окружения:
  RUST_INQUISITOR_ALLOW_WARNINGS=1   не блокировать на предупреждениях
  RUST_INQUISITOR_NO_TOUCH=1         не трогать mtime у .rs (аудит может пропустить кэш)
  RUST_INQUISITOR_LANG=en|ru         язык сообщений (по умолчанию — язык системы)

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

    let output = match Command::new(compiler).args(compiler_args).output() {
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
                warnings += 1;
                eprintln!("{}", transform_raw_diagnostic(line, allow_warnings));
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
];

fn build_audit_args(sub: &str, rest: &[String]) -> (String, Vec<String>) {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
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
        if sub == "test" && a.starts_with("--test-threads") {
            i += if a.contains('=') { 1 } else { 2 };
            continue;
        }
        out.push(a.clone());
        i += 1;
    }
    let audit_sub = match sub {
        "clippy" => {
            out.push("--message-format=json".to_string());
            "clippy".to_string()
        }
        "test" | "bench" => {
            out.push("--all-targets".to_string());
            out.push("--message-format=json".to_string());
            "check".to_string()
        }
        _ => {
            out.push("--message-format=json".to_string());
            "check".to_string()
        }
    };
    (audit_sub, out)
}

// ---------- audit ----------

struct AuditResult {
    warnings: usize,
    errors: usize,
    exit_code: i32,
}

/// Touch (mtime only, no content change) every .rs under src/ — otherwise cargo
/// may return a cached Fresh result and hide warnings on a repeat audit.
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
    walk(&manifest_dir.join("src"));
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

fn run_audit(sub: &str, rest: &[String], allow_warnings: bool, cargo_cmd: &Path) -> AuditResult {
    let (audit_sub, audit_args) = build_audit_args(sub, rest);

    if !env_flag("RUST_INQUISITOR_NO_TOUCH") {
        let dir = find_manifest_dir(rest);
        touch_local_sources(&dir);
    }

    let mut child = match Command::new(cargo_cmd)
        .arg(&audit_sub)
        .args(&audit_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            if is_russian() {
                eprintln!("[rust-inquisitor] 💀 FATAL: не смог запустить cargo: {e}");
            } else {
                eprintln!("[rust-inquisitor] 💀 FATAL: failed to launch cargo: {e}");
            }
            return AuditResult {
                warnings: 0,
                errors: 0,
                exit_code: EXIT_FATAL,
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
    let mut errors = 0usize;
    // Diagnostics are buffered: stderr ("Checking…") is printed first, like cargo.
    let mut diagnostics: Vec<String> = Vec::new();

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
            if is_warning {
                warnings += 1;
            } else {
                errors += 1;
            }
            match json_string_field(&line, "rendered") {
                Some(rendered) if !rendered.is_empty() => {
                    diagnostics.push(escalate_rendered(&rendered, allow_warnings));
                }
                _ => {
                    let msg = json_string_field_last(&line, "message").unwrap_or_default();
                    let label = if is_error {
                        "fatal error"
                    } else if allow_warnings {
                        "warning"
                    } else {
                        "error"
                    };
                    diagnostics.push(format!("{label}: {msg}\n"));
                }
            }
        }
    }

    let status = child.wait().expect("wait cargo audit");
    let stderr_text = stderr_handle.join().unwrap_or_default();
    // Cargo's own stderr lines ("error: could not compile…") are escalated too.
    for line in stderr_text.lines() {
        eprintln!("{}", escalate_line(line, allow_warnings));
    }
    for d in &diagnostics {
        eprint!("{d}");
    }

    AuditResult {
        warnings,
        errors,
        exit_code: status.code().unwrap_or(EXIT_FATAL),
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

// ---------- CLI (explicit mode and cargo shim) ----------

fn cli_main(argv: &[String], cargo_cmd: &Path, is_shim: bool) -> i32 {
    let mut allow_warnings = env_flag("RUST_INQUISITOR_ALLOW_WARNINGS");
    let mut i = 0;

    // Leading flags of the inquisitor itself
    while i < argv.len() {
        match argv[i].as_str() {
            "--allow-warnings" => {
                allow_warnings = true;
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

    // Non-compiler commands skip the audit and pass straight through.
    if !COMPILE_SUBCOMMANDS.contains(&sub.as_str())
        || matches!(sub.as_str(), "--help" | "-h" | "--version" | "-V")
    {
        return exec_cargo(&argv[i..], cargo_cmd);
    }

    // === Audit ===
    let audit = run_audit(&sub, &rest, allow_warnings, cargo_cmd);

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
    } else {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] ✅ clean: 0 errors, 0 warnings. Passing through to the build.",
                "[rust-inquisitor] ✅ чисто: 0 ошибок, 0 предупреждений. Пропускаю к сборке."
            )
        );
    }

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
}
