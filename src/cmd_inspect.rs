//! Inspection commands: they look at an audit (or at the sources) and report
//! — 🗺️ `map`, 📏 `carpet`, 🗡️ `file`, 🔍 `grep` (the loupe), 📦 `customs`.
//! None of them run the user's real command.

use std::path::{Path, PathBuf};
#[allow(unused_imports)]
use std::process::Command;

use crate::destroyer::{AuditFinding, AuditOptions, collect_rs_files, run_audit};
use crate::helper::{
    baseline_path_for, env_flag, find_manifest_dir, json_string_field, load_baseline,
    load_project_config, pick, resolve_allow_warnings, resolve_github, resolve_strict,
};
use crate::{EXIT_BLOCKED_WARNINGS, EXIT_FATAL};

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
// One cohesive command handler: parse args, do the action, print the verdict.
#[allow(clippy::too_many_lines)]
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
                file_filter.clone_from(v);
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
            query.clone_from(a);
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
        eprintln!("  {total:>3}  {file} [blanket: {blanket}]");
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
        eprintln!("  {file} [blocking: {b}, known: {k}]");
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
