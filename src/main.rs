//! rust-inquisitor — агрессивная обёртка над cargo (Rust 2024 edition, MSRV 1.88).
//!
//! Маппинг строгостей:
//!   обычный cargo:  warning  /  error
//!   rust-inquisitor: error (БЛОКИРУЕТ, exit 2) / fatal error (exit 101)
//!
//! Режимы запуска:
//!   1. Явный: `rust-inquisitor build|check|clippy|test|run …` — аудит, затем команда.
//!   2. Пассивный rustc-wrapper: cargo вызывает нас как `rust-inquisitor <rustc> …`
//!      (или с явным флагом `--rustc-wrapper-mode`). Диагностики rustc/clippy
//!      перемаркировываются на лету, варнинги валят сборку. Включается пропиской
//!      в $CARGO_HOME/config.toml (`build.rustc-wrapper`) — см. install-passive.sh.
//!   3. Пассивный cargo-шим: бинарь назван `cargo` и стоит первым в PATH —
//!      каждый `cargo build|…` проходит аудит сам, без префикса.

#![forbid(unsafe_code)]

use std::env;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

/// Только предупреждения повышены до ошибок — заблокировано.
const EXIT_BLOCKED_WARNINGS: i32 = 2;
/// Фатальная ошибка cargo/rustc (совпадает с кодом самого cargo).
const EXIT_FATAL: i32 = 101;
/// Код неудачи компилятора в rustc-wrapper режиме (как у настоящего rustc при ошибках).
const EXIT_COMPILER_FAILURE: i32 = 1;

const COMPILE_SUBCOMMANDS: &[&str] = &["build", "check", "clippy", "test", "run", "bench"];

fn print_help() {
    eprintln!(
        r#"rust-inquisitor — агрессивная обёртка над cargo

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

Работает аудитом: сперва `cargo check/clippy --message-format=json`,
и только если там ноль предупреждений и ноль ошибок — исходная команда.
Для fmt/doc/--version и прочих не-компиляторных команд — прямой проброс в cargo.
В пассивном rustc-wrapper режиме диагностики перехватываются у самого rustc/clippy."#
    );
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

/// Повысить первую строку-префикс: `warning:` -> `error:`, `error:`/`error[` -> `fatal error...`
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

/// Повысить только первую строку многострочного rendered-диагностики.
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

// ---------- минимальный парсер JSON-строки (без внешних крейтов) ----------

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
                        // пара суррогатов \uD83D\uDE00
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

/// Главная диагностика в cargo-JSON идёт ПОСЛЕ children: сначала rendered, потом
/// children с их level=note/help, и только потом главные level/message.
/// Поэтому для cargo-сообщений level/message берём последнее вхождение.
/// (В голом rustc-JSON наоборот: message/level идут первыми — там первое.)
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

/// Перемаркировать голую rustc-диагностику (одна JSON-строка): rendered-префикс
/// `warning:` -> `error:`, `error…` -> `fatal error…`; level у варнинга -> "error",
/// level у ошибки не трогаем (cargo ждёт валидные уровни rustc).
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

// ---------- распостроение пассивных режимов ----------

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

/// Cargo зовёт враппер как `<wrapper> <rustc> <args…>`, а при clippy — как
/// `<wrapper> <clippy-driver> <rustc> <args…>`. Плюс запасной вариант: первым
/// идёт любой путь, вторым — rustc (вложенные врапперы типа sccache).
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

/// Найти настоящий cargo в PATH, пропустив самого себя (шим с именем cargo).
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
            continue; // это мы сами в PATH — следующий
        }
        return Some(candidate);
    }
    None
}

// ---------- пассивный rustc-wrapper режим ----------

/// Мы сами вложились в себя (оба ключа rustc-wrapper и rustc-workspace-wrapper
/// указывают на нас): внешний слой — прозрачный проброс, трансформирует внутренний.
fn is_self_nesting(argv0_name: &str, compiler: &str) -> bool {
    !argv0_name.is_empty() && base_name(compiler).as_deref() == Some(argv0_name)
}

fn run_compiler_wrapper(args: &[String], argv0_name: &str) -> i32 {
    let Some((compiler, compiler_args)) = args.split_first() else {
        eprintln!("error: rust-inquisitor: wrapper mode без компилятора");
        return EXIT_COMPILER_FAILURE;
    };
    if is_self_nesting(argv0_name, compiler) {
        return match Command::new(compiler).args(compiler_args).status() {
            Ok(status) => status.code().unwrap_or(EXIT_COMPILER_FAILURE),
            Err(e) => {
                eprintln!("error: rust-inquisitor: не смог запустить {compiler}: {e}");
                EXIT_COMPILER_FAILURE
            }
        };
    }
    let allow_warnings = env_flag("RUST_INQUISITOR_ALLOW_WARNINGS");

    let output = match Command::new(compiler).args(compiler_args).output() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: rust-inquisitor: не смог запустить {compiler}: {e}");
            return EXIT_COMPILER_FAILURE;
        }
    };

    let _ = io::stdout().lock().write_all(&output.stdout);

    let stderr_text = String::from_utf8_lossy(&output.stderr);
    let mut warnings = 0usize;
    let mut errors = 0usize;
    for line in stderr_text.lines() {
        if line.contains("\"$message_type\":\"diagnostic\"") {
            // Голый rustc-JSON: главная level/message — первые в объекте.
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
            // Не-JSON строки (линкер, пробы -vV и т.п.) — честно перемаркировываем.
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

// ---------- построение аудитной команды ----------

/// Флаги конкретной подкоманды, которые `cargo check` не понимает — выкидываем при аудите.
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
            break; // аргументы программы/тест-харнесса аудиту не нужны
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
        // `--test-threads N` и пр. тестовые флаги после подкоманды не для check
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

// ---------- аудит ----------

struct AuditResult {
    warnings: usize,
    errors: usize,
    exit_code: i32,
}

/// Тронуть (mtime, не содержимое) все .rs в src/ проекта — иначе cargo может
/// вернуть кэшированный Fresh и не прислать предупреждения второй раз подряд.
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

/// Меняет mtime файла на сейчас, не трогая содержимое (File::set_times, std).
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
    // Идём вверх от текущей папки до Cargo.toml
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
            eprintln!("[rust-inquisitor] 💀 FATAL: не смог запустить cargo: {e}");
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
    // Диагностики буферим: stderr («Checking…») напечатаем первым, как у cargo.
    let mut diagnostics: Vec<String> = Vec::new();

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            let line = match line {
                Ok(l) => l,
                Err(_) => break,
            };
            if !line.contains("compiler-message") {
                continue; // compiler-artifact / build-script-executed и пр. — молча мимо
            }
            let level = match json_string_field_last(&line, "level") {
                Some(l) => l,
                None => continue,
            };
            let is_warning = level == "warning";
            let is_error = level.starts_with("error");
            if !is_warning && !is_error {
                continue; // note/help уже сидят внутри rendered главной диагностики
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
    // Cargo-строки в stderr («error: could not compile…») тоже повышаем.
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
            eprintln!("[rust-inquisitor] 💀 FATAL: не смог запустить cargo: {e}");
            EXIT_FATAL
        }
    }
}

// ---------- CLI (явный режим и cargo-шим) ----------

fn cli_main(argv: &[String], cargo_cmd: &Path, is_shim: bool) -> i32 {
    let mut allow_warnings = env_flag("RUST_INQUISITOR_ALLOW_WARNINGS");
    let mut i = 0;

    // Ведущие флаги самого инквизитора
    while i < argv.len() {
        match argv[i].as_str() {
            "--allow-warnings" => {
                allow_warnings = true;
                i += 1;
            }
            // В шим-режиме --help/--version — это cargo, не мы: прозрачный проброс.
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
    // (в шим-режиме argv — настоящие аргументы cargo, слово cargo там не срезаем)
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

    // Не-компиляторные команды пропускаем аудит и просто пробрасываем.
    if !COMPILE_SUBCOMMANDS.contains(&sub.as_str())
        || matches!(sub.as_str(), "--help" | "-h" | "--version" | "-V")
    {
        return exec_cargo(&argv[i..], cargo_cmd);
    }

    // === Аудит ===
    let audit = run_audit(&sub, &rest, allow_warnings, cargo_cmd);

    if audit.errors > 0 {
        eprintln!(
            "[rust-inquisitor] 💀 FATAL ERROR: ошибок: {} — дальше не идём. \
             Предупреждений попутно: {}. Сборка заблокирована.",
            audit.errors, audit.warnings
        );
        return EXIT_FATAL;
    }

    if audit.warnings > 0 && !allow_warnings {
        eprintln!(
            "[rust-inquisitor] ❌ ERROR: предупреждений: {} — повышены до ОШИБКИ. \
             Сборка заблокирована. Исправь их (или стыдливо RUST_INQUISITOR_ALLOW_WARNINGS=1).",
            audit.warnings
        );
        return EXIT_BLOCKED_WARNINGS;
    }

    if audit.exit_code != 0 {
        // cargo упал без диагностик (нет манифеста, сеть, линковка при check и т.п.)
        eprintln!(
            "[rust-inquisitor] 💀 FATAL ERROR: cargo-аудит завершился с кодом {}.",
            audit.exit_code
        );
        return audit.exit_code;
    }

    if audit.warnings > 0 {
        eprintln!(
            "[rust-inquisitor] ⚠️ предупреждений: {} — прощены режимом allow-warnings. \
             Инквизитор недоволен, но пропускает.",
            audit.warnings
        );
    } else {
        eprintln!("[rust-inquisitor] ✅ чисто: 0 ошибок, 0 предупреждений. Пропускаю к сборке.");
    }

    // === Чисто: запускаем исходную команду по-настоящему ===
    exec_cargo(&argv[i..], cargo_cmd)
}

fn main() {
    let mut args_os = env::args_os();
    let argv0 = args_os.next().unwrap_or_default();
    let argv0_path = PathBuf::from(&argv0);
    let argv0_name = base_name(&argv0.to_string_lossy()).unwrap_or_default();
    let args: Vec<String> = args_os.map(|a| a.to_string_lossy().into_owned()).collect();

    // Явный rustc-wrapper режим: rust-inquisitor --rustc-wrapper-mode <rustc> …
    if args.first().map(String::as_str) == Some("--rustc-wrapper-mode") {
        std::process::exit(run_compiler_wrapper(&args[1..], &argv0_name));
    }
    // Автоматический rustc-wrapper режим: нас позвал cargo как враппер компилятора.
    if is_compiler_wrapper_invocation(&args) {
        std::process::exit(run_compiler_wrapper(&args, &argv0_name));
    }

    // Cargo-шим режим: бинарь назван cargo, либо явный флаг.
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
                eprintln!("[rust-inquisitor] 💀 FATAL: не нашёл настоящий cargo в PATH");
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
        // Порядок полей как у голого rustc: message, level, spans, children…, rendered.
        let line = r#"{"$message_type":"diagnostic","message":"unused variable","code":{"code":"unused_variables","explanation":null},"level":"warning","spans":[],"children":[{"message":"note text","code":null,"level":"note","spans":[],"children":[],"rendered":null}],"rendered":"warning: unused variable\n --> src/main.rs:2:9\n"}"#;
        let out = transform_raw_diagnostic(line, false);
        assert!(
            out.contains(r#""level":"error""#),
            "level не повышен: {out}"
        );
        let rendered = json_string_field(&out, "rendered").expect("rendered");
        assert!(
            rendered.starts_with("error: unused variable"),
            "rendered: {rendered}"
        );
        // allow-warnings оставляет всё как было
        let kept = transform_raw_diagnostic(line, true);
        assert!(kept.contains(r#""level":"warning""#));
    }

    #[test]
    fn raw_diagnostic_error_becomes_fatal_rendered() {
        let line = r#"{"$message_type":"diagnostic","message":"mismatched types","code":{"code":"E0308","explanation":null},"level":"error","spans":[],"children":[],"rendered":"error[E0308]: mismatched types\n"}"#;
        let out = transform_raw_diagnostic(line, false);
        assert!(
            out.contains(r#""level":"error""#),
            "level ошибки не трогаем: {out}"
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
        // Вложенный сам-вызов (оба wrapper-ключа указывают на нас) — проброс.
        assert!(is_self_nesting(
            "rust-inquisitor",
            "/path/to/rust-inquisitor"
        ));
        assert!(!is_self_nesting("rust-inquisitor", "rustc"));
        assert!(!is_self_nesting("", "/path/to/rust-inquisitor"));
    }
}
