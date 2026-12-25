//! Destroyer module: the aggressive core — severity escalation
//! (warning -> error, error -> fatal error), the audit engine, compiler
//! and rustdoc wrapper interception, strict `--force-warn` injection,
//! GitHub annotations / SARIF reporting, and the crab. 🦀
//! Everything here exists to make warnings impossible to ignore; the
//! friendly machinery around it lives in [`crate::helper`].

use std::env;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use crate::helper::*;
use crate::{EXIT_COMPILER_FAILURE, EXIT_FATAL};

/// Escalate the first-line prefix: `warning:` -> `error:`, `error:`/`error[` -> `fatal error...`
pub(crate) fn escalate_line(line: &str, allow_warnings: bool) -> String {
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
pub(crate) fn escalate_rendered(rendered: &str, allow_warnings: bool) -> String {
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

pub(crate) fn parse_json_string_at(s: &str, open_quote: usize) -> Option<(String, usize)> {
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

pub(crate) fn json_string_field(line: &str, field: &str) -> Option<String> {
    let marker = format!("\"{field}\":\"");
    let idx = line.find(&marker)?;
    parse_json_string_at(line, idx + marker.len() - 1).map(|(v, _)| v)
}

/// In cargo JSON the main diagnostic comes AFTER its children: `rendered`
/// first, then children with `level=note/help`, and only then the main
/// `level`/`message`. So for cargo messages take the LAST occurrence.
/// (Bare rustc JSON is the opposite: message/level come first — there, the first.)
pub(crate) fn json_string_field_last(line: &str, field: &str) -> Option<String> {
    let marker = format!("\"{field}\":\"");
    let idx = line.rfind(&marker)?;
    parse_json_string_at(line, idx + marker.len() - 1).map(|(v, _)| v)
}

pub(crate) fn json_escape(s: &str) -> String {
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
pub(crate) fn transform_raw_diagnostic(line: &str, allow_warnings: bool) -> String {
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

// ---------- passive rustc-wrapper mode ----------

/// We nested into ourselves (both rustc-wrapper and rustc-workspace-wrapper
/// point at us): the outer layer passes through transparently, the inner transforms.
pub(crate) fn is_self_nesting(argv0_name: &str, compiler: &str) -> bool {
    !argv0_name.is_empty() && base_name(compiler).as_deref() == Some(argv0_name)
}

/// Passive rustdoc mode: cargo was told `build.rustdoc = "<this binary>"`
/// and invokes us directly with rustdoc arguments (no leading compiler
/// path, but --crate-name and a .rs input are present).
pub(crate) fn is_rustdoc_wrapper_invocation(args: &[String]) -> bool {
    args.first().is_some_and(|a| a.starts_with('-'))
        && args.iter().any(|a| a == "--crate-name")
        && args.iter().any(|a| a.ends_with(".rs"))
}

pub(crate) fn run_rustdoc_wrapper(args: &[String]) -> i32 {
    run_compiler_with("rustdoc", args, "")
}

pub(crate) fn run_compiler_wrapper(args: &[String], argv0_name: &str) -> i32 {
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

pub(crate) fn run_compiler_with(compiler: &str, compiler_args: &[String], argv0_name: &str) -> i32 {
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
pub(crate) const AUDIT_DROP_EXACT: &[&str] = &[
    "--no-run",
    "--no-fail-fast",
    "--include-ignored",
    "--ignored",
    "--exact",
    "--keep-going",
    "--open",
];

pub(crate) fn build_audit_args(sub: &str, rest: &[String], strict: bool) -> (String, Vec<String>) {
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
            // Audit through a real `build`, not `check`: linker warnings
            // (`warning: ...` from ld/lld) only appear when linking happens,
            // and `check` never links. The real run afterwards is Fresh.
            "build".to_string()
        }
    };
    (audit_sub, out)
}

/// Lint groups/lints force-warned in strict mode. `--force-warn` cannot be
/// lowered by `#[allow(...)]` in the code, so suppressed warnings resurface.
pub(crate) const STRICT_RUSTC_LINTS: &[&str] = &[
    "unused",
    "nonstandard-style",
    "rust-2024-compatibility",
    "rust-2018-idioms",
    "deprecated",
];

pub(crate) fn strict_force_warn_flags(clippy: bool) -> Vec<String> {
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
pub(crate) fn strict_rustflags_env(clippy: bool) -> (String, String) {
    let flags = strict_force_warn_flags(clippy);
    if let Ok(existing) = env::var("CARGO_ENCODED_RUSTFLAGS") {
        // Sanitize first: appending force-warn flags to a value that still
        // carries `-A warnings` would resurrect the muffling, because the
        // caller sets this over the earlier sanitized value.
        let (clean, _) = sanitize_rustflags_value(&existing.replace('\u{1f}', " "));
        let mut joined = clean.replace(' ', "\u{1f}");
        for flag in &flags {
            if !joined.is_empty() {
                joined.push('\u{1f}');
            }
            joined.push_str(flag);
        }
        ("CARGO_ENCODED_RUSTFLAGS".to_string(), joined)
    } else if let Ok(existing) = env::var("RUSTFLAGS") {
        let (clean, _) = sanitize_rustflags_value(&existing);
        let mut joined = clean;
        if !joined.is_empty() && !joined.ends_with(' ') {
            joined.push(' ');
        }
        joined.push_str(&flags.join(" "));
        ("RUSTFLAGS".to_string(), joined)
    } else {
        ("RUSTFLAGS".to_string(), flags.join(" "))
    }
}

/// Remove the inherited-flag tokens that would muffle the inquisitor before
/// any warning is born: `-A warnings` silences the whole `warnings` group,
/// and `--cap-lints <level>` caps every lint the compiler emits (a leftover
/// `--cap-lints allow` in RUSTFLAGS used to make plain audits vacuously
/// green). Strict mode force-warns only the key groups; a global
/// `-A warnings` would still defeat the *other* lints. Returns the cleaned
/// value plus whether anything was actually cut.
pub(crate) fn sanitize_rustflags_value(value: &str) -> (String, bool) {
    let flags: Vec<&str> = value.split_whitespace().collect();
    let mut kept: Vec<&str> = Vec::with_capacity(flags.len());
    let mut changed = false;
    let mut i = 0usize;
    while i < flags.len() {
        let f = flags[i];
        if f == "-A" && i + 1 < flags.len() && flags[i + 1] == "warnings" {
            changed = true;
            i += 2;
            continue;
        }
        if f == "--cap-lints" {
            changed = true;
            i += 1;
            if i < flags.len() {
                i += 1;
            }
            continue;
        }
        if f == "-Awarnings" || f.starts_with("--cap-lints=") {
            changed = true;
            i += 1;
            continue;
        }
        kept.push(f);
        i += 1;
    }
    (kept.join(" "), changed)
}

/// Sanitize inherited RUSTFLAGS / CARGO_ENCODED_RUSTFLAGS for an audit child.
/// Returns the variable to set and its cleaned value (possibly empty, which
/// clears it); `None` when neither variable is present.
pub(crate) fn sanitized_rustflags_env() -> Option<(String, String)> {
    if let Ok(v) = env::var("CARGO_ENCODED_RUSTFLAGS") {
        let joined = v.replace('\u{1f}', " ");
        let (clean, _) = sanitize_rustflags_value(&joined);
        return Some(("CARGO_ENCODED_RUSTFLAGS".to_string(), clean));
    }
    if let Ok(v) = env::var("RUSTFLAGS") {
        let (clean, _) = sanitize_rustflags_value(&v);
        return Some(("RUSTFLAGS".to_string(), clean));
    }
    None
}

/// Cargo stderr summaries duplicating JSON diagnostics ("`pkg` (lib)
/// generated 2 warnings", rustc's "2 warnings emitted") are not counted.
pub(crate) fn is_cargo_warning_summary(line: &str) -> bool {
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
/// build-script `"<crate>@<version>:"` prefix stripped (versions churn the
/// baseline fingerprint otherwise).
pub(crate) fn cargo_warning_message(line: &str) -> String {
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

pub(crate) fn json_u32_field(line: &str, field: &str) -> Option<u32> {
    let pat = format!("\"{field}\":");
    let idx = line.find(&pat)?;
    let after = &line[idx + pat.len()..];
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

pub(crate) fn annotation_escape_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

pub(crate) fn annotation_escape_prop(s: &str) -> String {
    annotation_escape_data(s)
        .replace(':', "%3A")
        .replace(',', "%2C")
}

/// One GitHub Actions workflow command annotating a diagnostic.
pub(crate) fn github_annotation(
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
pub(crate) fn crab_roll(seed: u64) -> bool {
    seed.is_multiple_of(100)
}

pub(crate) fn crab_seed() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    now ^ (u64::from(std::process::id()) << 32) ^ (now >> 17)
}

/// (first eaten code-line index, how many code lines) for a file.
/// The crab's portrait, left in place of the devoured lines (and printed
/// on a successful bite).
pub(crate) const CRAB_ART: [&str; 3] = ["  \\    //", "   (o)(o)", "  /|    |\\"];
/// December variant: the crab in its pompom hat (its pompom season).
pub(crate) const CRAB_ART_XMAS: [&str; 4] = ["      o", "  \\    //", "   (o)(o)", "  /|    |\\"];

/// Month (1-12) from days since the Unix epoch (civil-from-days).
pub(crate) fn month_from_days(days: i64) -> i64 {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    if mp < 10 { mp + 3 } else { mp - 9 }
}

pub(crate) fn is_december_month(days: i64) -> bool {
    month_from_days(days) == 12
}

/// The crab dresses up in December.
pub(crate) fn crab_is_december() -> bool {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    is_december_month(days)
}

pub(crate) fn crab_art_lines() -> &'static [&'static str] {
    if crab_is_december() {
        &CRAB_ART_XMAS
    } else {
        &CRAB_ART
    }
}

/// Lines the crab leaves in place of the eaten ones: its portrait in
/// comments, the devoured count and the byte-exact restore command.
pub(crate) fn crab_replacement_lines(count: usize, bak: &Path, path: &Path) -> Vec<String> {
    let mut out: Vec<String> = vec![
        pick(
            &format!("// 🦀 THE CRAB ATE LINES HERE 🦀 ({count} line(s) eaten)"),
            &format!("// 🦀 КРАБ СЪЕЛ ЗДЕСЬ СТРОКИ 🦀 (съедено строк: {count})"),
        )
        .to_string(),
    ];
    for art in crab_art_lines() {
        out.push(format!("// {art}"));
    }
    out.push(
        pick(
            &format!("// restore: mv {} {}", bak.display(), path.display()),
            &format!("// вернуть: mv {} {}", bak.display(), path.display()),
        )
        .to_string(),
    );
    out
}

pub(crate) fn crab_eat_plan(code_lines: usize, seed: u64) -> Option<(usize, usize)> {
    if code_lines == 0 {
        return None;
    }
    let start = ((seed >> 16) as usize) % code_lines;
    let count = (1 + ((seed >> 32) as usize) % 3).min(code_lines - start);
    Some((start, count))
}

pub(crate) fn crab_backup_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(".rust-inquisitor-crab.bak");
    PathBuf::from(s)
}

pub(crate) fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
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
pub(crate) enum CrabMode {
    Off,
    Forced,
    Roll,
}

pub(crate) fn crab_mode(cfg: &ProjectConfig) -> CrabMode {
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
pub(crate) fn maybe_crab(manifest_dir: &Path) {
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
            let mut new_lines: Vec<String> = lines[..first].iter().map(|s| s.to_string()).collect();
            new_lines.extend(crab_replacement_lines(count, &bak, path));
            new_lines.extend(lines[last + 1..].iter().map(|s| s.to_string()));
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
            for art_line in crab_art_lines() {
                eprintln!("  {art_line}");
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

// ---------- audit ----------

pub(crate) struct AuditOptions {
    pub(crate) allow_warnings: bool,
    pub(crate) quiet: bool,
    pub(crate) strict: bool,
    pub(crate) github: bool,
    pub(crate) sarif: Option<PathBuf>,
    /// Unsafe ban switch (the campaign default is on; env/config may veto).
    pub(crate) no_unsafe: bool,
    /// Profile override for the panic police (mercy/cruel), if any.
    pub(crate) panic_override: Option<bool>,
    /// Stopwatch limit in seconds (None = no limit).
    pub(crate) max_seconds: Option<u64>,
}

/// One finding of an audit, kept for the loupe (`grep`): what, where, and
/// whether the baseline already knows it.
#[derive(Clone)]
pub(crate) struct AuditFinding {
    pub(crate) code: String,
    pub(crate) file: String,
    pub(crate) line: Option<u32>,
    pub(crate) col: Option<u32>,
    pub(crate) message: String,
    pub(crate) known: bool,
    pub(crate) is_error: bool,
}

/// True when the elapsed audit time ran past the stopwatch limit.
pub(crate) fn deadline_exceeded(elapsed_ms: u64, max_seconds: Option<u64>) -> bool {
    max_seconds.is_some_and(|m| elapsed_ms > m.saturating_mul(1000))
}

/// `12345` ms -> `12.3s` (one decimal digit, no floats).
pub(crate) fn format_elapsed_ms(ms: u64) -> String {
    format!("{}.{}s", ms / 1000, (ms % 1000) / 100)
}

pub(crate) struct AuditResult {
    /// Warnings not present in the baseline (these block).
    pub(crate) warnings: usize,
    /// Warnings matched by the baseline (these pass).
    pub(crate) known_warnings: usize,
    pub(crate) errors: usize,
    pub(crate) exit_code: i32,
    /// Fingerprints of all warnings seen (for `baseline` generation).
    pub(crate) fingerprints: Vec<String>,
    /// (file, known) for every warning seen (the map of sins aggregates these).
    pub(crate) warning_files: Vec<(String, bool)>,
    /// Every finding with code/file/line/message (the loupe's quarry).
    pub(crate) findings: Vec<AuditFinding>,
    /// Audit wall-clock time in milliseconds (the stopwatch).
    pub(crate) elapsed_ms: u64,
    /// True when the audit ran past `max_seconds`.
    pub(crate) slow: bool,
}

/// Panic-police default hunted patterns: (substring, diagnostic code).
/// These compile perfectly and crash the programme at runtime instead —
/// the compiler never warns about them. Needles arebuilt with concat! so
/// this very table does not flag itself during a self-audit.
pub(crate) const PANIC_PATTERNS_DEFAULT: [(&str, &str); 5] = [
    (concat!(".unwrap", "()"), "panic-unwrap"),
    (concat!(".expect", "("), "panic-expect"),
    (concat!("panic", "!"), "panic-macro"),
    (concat!("todo", "!("), "panic-todo"),
    (concat!("unimplemented", "!("), "panic-unimplemented"),
];

/// Resolve the effective pattern list: project-configured needles
/// (`panic_patterns`) replace the defaults wholesale.
pub(crate) fn panic_patterns_resolved(cfg: &ProjectConfig) -> Vec<(String, String)> {
    match &cfg.panic_patterns {
        Some(list) => list
            .iter()
            .map(|p| (p.clone(), "panic-custom".to_string()))
            .collect(),
        None => PANIC_PATTERNS_DEFAULT
            .iter()
            .map(|(n, c)| (n.to_string(), c.to_string()))
            .collect(),
    }
}

/// One source line → the panicking needles it contains: (needle, code,
/// 1-based column). Comment-only lines are ignored.
pub(crate) fn panic_findings_in_line(
    line: &str,
    patterns: &[(String, String)],
) -> Vec<(String, String, u32)> {
    if line.trim_start().starts_with("//") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (needle, code) in patterns {
        if needle.is_empty() {
            continue;
        }
        if let Some(idx) = line.find(needle.as_str()) {
            let col = line[..idx].chars().count() as u32 + 1;
            out.push((needle.clone(), code.clone(), col));
        }
    }
    out
}

pub(crate) struct PanicFinding {
    pub(crate) code: String,
    pub(crate) file_rel: String,
    pub(crate) line_no: u32,
    pub(crate) col: u32,
    pub(crate) message: String,
}

/// Scan the package's own sources for `unsafe` blocks: the places where
/// the programmer switched the compiler's safety checks off. Judged like
/// panic-police findings when the unsafe ban is on (the default).
pub(crate) fn scan_unsafe_blocks(manifest_dir: &Path) -> Vec<PanicFinding> {
    const TOKENS: [&str; 6] = [
        "unsafe {",
        "unsafe{",
        "unsafe fn",
        "unsafe impl",
        "unsafe trait",
        "unsafe extern",
    ];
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
    let mut findings = Vec::new();
    for path in files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let rel = path
            .strip_prefix(manifest_dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        for (i, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            let Some(pos) = TOKENS.iter().filter_map(|t| line.find(t)).min() else {
                continue;
            };
            findings.push(PanicFinding {
                code: "unsafe_block".to_string(),
                file_rel: rel.clone(),
                line_no: i as u32 + 1,
                col: line[..pos].chars().count() as u32 + 1,
                message: pick(
                    "unsafe block — the compiler's checks are switched off here",
                    "unsafe-блок — проверки компилятора здесь отключены",
                )
                .to_string(),
            });
        }
    }
    findings
}

/// Scan the package's own sources (src/, tests/, examples/, benches/) for
/// panicking calls. `#[cfg(test)]` regions are skipped (test code unwraps
/// legitimately) — tracked by naive brace counting, a heuristic: braces
/// inside strings/comments can throw it off. Line numbers are recorded for
/// display only; baseline fingerprints ignore them, like compiler
/// diagnostics.
pub(crate) fn scan_panic_patterns(
    manifest_dir: &Path,
    patterns: &[(String, String)],
) -> Vec<PanicFinding> {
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
    let mut findings = Vec::new();
    for path in files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let rel = path
            .strip_prefix(manifest_dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let mut in_test_region = false;
        let mut pending_cfg_test = false;
        let mut test_depth: i32 = 0;
        for (i, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if in_test_region {
                test_depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
                if test_depth <= 0 {
                    in_test_region = false;
                }
                continue;
            }
            if pending_cfg_test {
                if trimmed.contains('{') {
                    in_test_region = true;
                    test_depth =
                        line.matches('{').count() as i32 - line.matches('}').count() as i32;
                    pending_cfg_test = false;
                    if test_depth <= 0 {
                        in_test_region = false;
                    }
                    continue;
                }
                if trimmed.ends_with(';') {
                    // A cfg(test) item without a body (const/static): done.
                    pending_cfg_test = false;
                }
                continue;
            }
            if trimmed == "#[cfg(test)]" {
                pending_cfg_test = true;
                continue;
            }
            for (needle, code, col) in panic_findings_in_line(line, patterns) {
                findings.push(PanicFinding {
                    code,
                    file_rel: rel.clone(),
                    line_no: i as u32 + 1,
                    col,
                    message: pick(
                        &format!(
                            "panicking call `{needle}` — the programme may crash here at runtime"
                        ),
                        &format!(
                            "паникующий вызов `{needle}` — программа может упасть здесь во время работы"
                        ),
                    )
                    .to_string(),
                });
            }
        }
    }
    findings
}

/// Touch (mtime only, no content change) every .rs under the manifest dir
/// (target/ and .git skipped) — otherwise cargo may return a cached Fresh
/// result and hide warnings on a repeat audit. The whole tree matters for
/// workspaces: a virtual root has no src/ of its own, and member sources
/// outside the root package's src/ must be touched too.
pub(crate) fn touch_local_sources(manifest_dir: &Path) {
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
pub(crate) fn filetime_touch(path: &Path) -> io::Result<()> {
    let f = std::fs::OpenOptions::new().write(true).open(path)?;
    let now = std::time::SystemTime::now();
    f.set_times(std::fs::FileTimes::new().set_modified(now))
}

pub(crate) struct SarifEntry {
    pub(crate) rule: String,
    pub(crate) level: &'static str,
    pub(crate) message: String,
    pub(crate) file: String,
    pub(crate) line: Option<u32>,
    pub(crate) col: Option<u32>,
}

pub(crate) fn build_sarif(entries: &[SarifEntry]) -> String {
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

pub(crate) fn run_audit(
    sub: &str,
    rest: &[String],
    opts: &AuditOptions,
    cargo_cmd: &Path,
    baseline: Option<&std::collections::HashSet<String>>,
) -> AuditResult {
    let started = std::time::Instant::now();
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
    // Sanitize inherited flags first (`-A warnings`, `--cap-lints ...`).
    if let Some((name, value)) = sanitized_rustflags_env() {
        audit_cmd.env(name, value);
    }
    if opts.strict {
        let (name, value) = strict_rustflags_env(audit_sub == "clippy");
        audit_cmd.env(&name, value);
        // strict_rustflags_env prefers CARGO_ENCODED_RUSTFLAGS; if the plain
        // RUSTFLAGS also carried muffling tokens, clear those too.
        if name == "CARGO_ENCODED_RUSTFLAGS"
            && let Ok(v) = env::var("RUSTFLAGS")
        {
            let (clean, _) = sanitize_rustflags_value(&v);
            audit_cmd.env("RUSTFLAGS", clean);
        }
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
                warning_files: Vec::new(),
                findings: Vec::new(),
                elapsed_ms: 0,
                slow: false,
            };
        }
    };

    let mut stderr = match child.stderr.take() {
        Some(s) => s,
        None => {
            return AuditResult {
                warnings: 0,
                known_warnings: 0,
                errors: 0,
                exit_code: EXIT_FATAL,
                fingerprints: Vec::new(),
                warning_files: Vec::new(),
                findings: Vec::new(),
                elapsed_ms: 0,
                slow: false,
            };
        }
    };
    let stderr_handle = {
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
    let mut warning_files: Vec<(String, bool)> = Vec::new();
    let mut findings: Vec<AuditFinding> = Vec::new();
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
            let file_name = json_string_field(&line, "file_name").unwrap_or_default();
            if is_warning {
                fp = diagnostic_fingerprint(
                    "warning",
                    &diagnostic_code(&line),
                    &file_name,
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
                findings.push(AuditFinding {
                    code: diagnostic_code(&line),
                    file: file_name.clone(),
                    line: json_u32_field(&line, "line_start"),
                    col: json_u32_field(&line, "column_start"),
                    message: msg.lines().next().unwrap_or("").to_string(),
                    known,
                    is_error,
                });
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
                    warning_files.push((file_name, known));
                    seen_fingerprints.insert(fp.clone());
                    fingerprints.push(fp);
                } else {
                    errors += 1;
                }
            }
        }
    }

    let status = match child.wait() {
        Ok(s) => s,
        Err(_) => {
            return AuditResult {
                warnings,
                known_warnings,
                errors: errors + 1,
                exit_code: EXIT_FATAL,
                fingerprints,
                warning_files,
                findings,
                elapsed_ms: started.elapsed().as_millis() as u64,
                slow: false,
            };
        }
    };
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
                warning_files.push((String::new(), known));
                findings.push(AuditFinding {
                    code: String::new(),
                    file: String::new(),
                    line: None,
                    col: None,
                    message: cmsg.clone(),
                    known,
                    is_error: false,
                });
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

    // Panic police: judge source-scan findings exactly like compiler
    // warnings — same counters, baseline fingerprints, annotations, SARIF.
    {
        let manifest_dir = find_manifest_dir(rest);
        let (_, pcfg) = load_project_config(&manifest_dir);
        let police_on = match opts.panic_override {
            Some(v) => v,
            None => {
                !env_flag("RUST_INQUISITOR_NO_PANIC_POLICE") && pcfg.panic_police.unwrap_or(true)
            }
        };
        if police_on {
            let patterns = panic_patterns_resolved(&pcfg);
            for finding in scan_panic_patterns(&manifest_dir, &patterns) {
                let fp = diagnostic_fingerprint(
                    "warning",
                    &finding.code,
                    &finding.file_rel,
                    &finding.message,
                );
                if !seen_fingerprints.insert(fp.clone()) {
                    continue;
                }
                let known = baseline.is_some_and(|set| set.contains(&fp));
                if known {
                    known_warnings += 1;
                } else {
                    warnings += 1;
                }
                fingerprints.push(fp);
                warning_files.push((finding.file_rel.clone(), known));
                findings.push(AuditFinding {
                    code: finding.code.clone(),
                    file: finding.file_rel.clone(),
                    line: Some(finding.line_no),
                    col: Some(finding.col),
                    message: finding.message.clone(),
                    known,
                    is_error: false,
                });
                if !opts.quiet {
                    if opts.github {
                        let severity = if known || opts.allow_warnings {
                            "warning"
                        } else {
                            "error"
                        };
                        eprint!(
                            "{}",
                            github_annotation(
                                severity,
                                &finding.file_rel,
                                Some(finding.line_no),
                                Some(finding.col),
                                &finding.message,
                            )
                        );
                    }
                    if !known {
                        eprintln!(
                            "error: {}\n  --> {}:{}:{}",
                            finding.message, finding.file_rel, finding.line_no, finding.col
                        );
                    }
                }
                if opts.sarif.is_some() {
                    sarif_entries.push(SarifEntry {
                        rule: finding.code.clone(),
                        level: "warning",
                        message: finding.message.clone(),
                        file: finding.file_rel.clone(),
                        line: Some(finding.line_no),
                        col: Some(finding.col),
                    });
                }
            }
        }
    }

    // Unsafe ban (on by default): judge unsafe blocks exactly like warnings.
    if opts.no_unsafe {
        let manifest_dir = find_manifest_dir(rest);
        let (_, pcfg) = load_project_config(&manifest_dir);
        let unsafe_on = !env_flag("RUST_INQUISITOR_NO_UNSAFE") && pcfg.no_unsafe.unwrap_or(true);
        if unsafe_on {
            for finding in scan_unsafe_blocks(&manifest_dir) {
                let fp = diagnostic_fingerprint(
                    "warning",
                    &finding.code,
                    &finding.file_rel,
                    &finding.message,
                );
                if !seen_fingerprints.insert(fp.clone()) {
                    continue;
                }
                let known = baseline.is_some_and(|set| set.contains(&fp));
                if known {
                    known_warnings += 1;
                } else {
                    warnings += 1;
                }
                fingerprints.push(fp);
                warning_files.push((finding.file_rel.clone(), known));
                findings.push(AuditFinding {
                    code: finding.code.clone(),
                    file: finding.file_rel.clone(),
                    line: Some(finding.line_no),
                    col: Some(finding.col),
                    message: finding.message.clone(),
                    known,
                    is_error: false,
                });
                if !opts.quiet {
                    if opts.github {
                        let severity = if known || opts.allow_warnings {
                            "warning"
                        } else {
                            "error"
                        };
                        eprint!(
                            "{}",
                            github_annotation(
                                severity,
                                &finding.file_rel,
                                Some(finding.line_no),
                                Some(finding.col),
                                &finding.message,
                            )
                        );
                    }
                    if !known {
                        eprintln!(
                            "error: {}\n  --> {}:{}:{}",
                            finding.message, finding.file_rel, finding.line_no, finding.col
                        );
                    }
                }
                if opts.sarif.is_some() {
                    sarif_entries.push(SarifEntry {
                        rule: finding.code.clone(),
                        level: "warning",
                        message: finding.message.clone(),
                        file: finding.file_rel.clone(),
                        line: Some(finding.line_no),
                        col: Some(finding.col),
                    });
                }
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

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let slow = deadline_exceeded(elapsed_ms, opts.max_seconds);
    AuditResult {
        warnings,
        known_warnings,
        errors,
        exit_code: status.code().unwrap_or(EXIT_FATAL),
        fingerprints,
        warning_files,
        findings,
        elapsed_ms,
        slow,
    }
}

pub(crate) fn exec_cargo(args: &[String], cargo_cmd: &Path) -> i32 {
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
