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
//!      Enabled via $`CARGO_HOME/config.toml` (`build.rustc-wrapper`) — `rust-inquisitor install-passive` sets it up.
//!   3. Passive cargo shim: the binary is named `cargo` and sits first in PATH —
//!      every `cargo build|…` audits itself, no prefix needed.
//!
//! Code layout: `destroyer` (audit engine, escalation, wrapper interception,
//! strict injection, reporting, crab) plus the `helper` hub re-exporting the
//! friendly machinery — `lang`, `help`, `config`, `diag`, `setup` (installer,
//! doctor, completions) and the `cmd_*` command modules. Since 0.4.0 the old
//! monolithic `helper.rs` is split along exactly those seams.
//!
//! 0.2.0: audits run through `build` (linker warnings included), inherited
//! RUSTFLAGS are sanitized (`-A warnings`, `--cap-lints`), the baseline
//! lives at the workspace root, the installer manages `build.rustdoc`,
//! and the legacy shell scripts are gone.
//!
//! Interface messages follow the system locale: English by default, Russian when
//! the system locale is Russian (see `detect_lang` below).

// NOTE: no `#![forbid(unsafe_code)]` — exactly one unsafe call exists:
// a Windows locale query (`windows_ui_is_russian` near `detect_lang`).

use std::env;
use std::path::{Path, PathBuf};

mod cmd_fix;
mod cmd_inspect;
mod cmd_judge;
mod cmd_run;
mod config;
mod destroyer;
mod diag;
mod help;
mod helper;
mod lang;
mod setup;

use destroyer::{
    AuditMode, AuditOptions, AuditPolice, AuditReport, AuditResult, exec_cargo, format_elapsed_ms,
    is_rustdoc_wrapper_invocation, maybe_crab, run_audit, run_compiler_wrapper,
    run_rustdoc_wrapper,
};
use helper::{
    autopsy_command, base_name, baseline_command, baseline_path_for, carpet_command, completions,
    crab_command, customs_command, doctor, env_flag, env_max_seconds, file_command,
    find_manifest_dir, fire_on_fail_hook, fix_command, grep_command, install_passive,
    interrogate_command, is_compiler_wrapper_invocation, is_russian, kraken_command, load_baseline,
    load_project_config, load_ratchet, map_command, pick, print_compass, print_help,
    ratchet_command, ratchet_path_for, resolve_allow_warnings, resolve_github, resolve_real_cargo,
    resolve_strict, sniff_command, uninstall_passive,
};

/// Warnings only, escalated to errors — blocked.
const EXIT_BLOCKED_WARNINGS: i32 = 2;
/// Fatal cargo/rustc failure (matches cargo's own exit code).
const EXIT_FATAL: i32 = 101;
/// Compiler-failure code in rustc-wrapper mode (like rustc itself on errors).
const EXIT_COMPILER_FAILURE: i32 = 1;

const COMPILE_SUBCOMMANDS: &[&str] = &[
    "build", "check", "clippy", "test", "run", "bench", "nextest", "doc",
];

// ---------- CLI (explicit mode and cargo shim) ----------

fn sarif_from_env() -> Option<PathBuf> {
    match env::var("RUST_INQUISITOR_SARIF") {
        Ok(v) if v == "1" => Some(PathBuf::from("rust-inquisitor.sarif")),
        Ok(v) if !v.is_empty() => Some(PathBuf::from(v)),
        _ => None,
    }
}

struct CliFlags {
    allow_warnings: bool,
    strict: bool,
    github: bool,
    profile: Option<String>,
    max_seconds: Option<u64>,
    sarif: Option<PathBuf>,
    index: usize,
}

/// Parse the inquisitor's own leading flags (plus the `cargo` word and
/// the empty-argv cases). Err(code) means: exit with that code now.
fn parse_cli_flags(argv: &[String], cargo_cmd: &Path, is_shim: bool) -> Result<CliFlags, i32> {
    let mut allow_warnings = env_flag("RUST_INQUISITOR_ALLOW_WARNINGS");
    let mut strict = false;
    let mut github = false;
    let mut profile: Option<String> = None;
    let mut max_seconds: Option<u64> = env_max_seconds();
    let mut sarif = sarif_from_env();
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
            "--profile" => match argv.get(i + 1) {
                Some(v) if matches!(v.as_str(), "mercy" | "normal" | "cruel") => {
                    profile = Some(v.clone());
                    i += 2;
                }
                _ => {
                    eprintln!("[rust-inquisitor] usage: --profile mercy|normal|cruel");
                    return Err(EXIT_BLOCKED_WARNINGS);
                }
            },
            _ if argv[i].starts_with("--profile=") => {
                let v = &argv[i]["--profile=".len()..];
                if matches!(v, "mercy" | "normal" | "cruel") {
                    profile = Some(v.to_string());
                    i += 1;
                } else {
                    eprintln!("[rust-inquisitor] usage: --profile mercy|normal|cruel");
                    return Err(EXIT_BLOCKED_WARNINGS);
                }
            }
            "--max-seconds" => {
                if let Some(v) = argv.get(i + 1).and_then(|v| v.parse::<u64>().ok()) {
                    max_seconds = Some(v);
                    i += 2;
                } else {
                    eprintln!("[rust-inquisitor] usage: --max-seconds <seconds>");
                    return Err(EXIT_BLOCKED_WARNINGS);
                }
            }
            _ if argv[i].starts_with("--max-seconds=") => {
                if let Ok(v) = argv[i]["--max-seconds=".len()..].parse::<u64>() {
                    max_seconds = Some(v);
                    i += 1;
                } else {
                    eprintln!("[rust-inquisitor] usage: --max-seconds <seconds>");
                    return Err(EXIT_BLOCKED_WARNINGS);
                }
            }
            "--sarif" => {
                sarif = Some(PathBuf::from("rust-inquisitor.sarif"));
                i += 1;
            }
            // In shim mode --help/--version belong to cargo, not us: transparent passthrough.
            "--help" | "-h" if argv.len() == 1 && !is_shim => {
                print_help();
                return Err(0);
            }
            "--version" | "-V" if argv.len() == 1 && !is_shim => {
                println!("rust-inquisitor {}", env!("CARGO_PKG_VERSION"));
                return Err(0);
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
            return Err(exec_cargo(argv, cargo_cmd));
        }
        print_help();
        return Err(EXIT_BLOCKED_WARNINGS);
    }
    Ok(CliFlags {
        allow_warnings,
        strict,
        github,
        profile,
        max_seconds,
        sarif,
        index: i,
    })
}

/// Built-in subcommands that never reach the audit. None = not ours.
fn dispatch_builtin(
    sub: &str,
    rest: &[String],
    cargo_cmd: &Path,
    is_shim: bool,
    allow_warnings: bool,
    github: bool,
    sarif: Option<&PathBuf>,
) -> Option<i32> {
    // Built-in passive installer (no shell scripts needed).
    if sub == "install-passive" {
        return Some(install_passive(rest));
    }
    if sub == "uninstall-passive" {
        return Some(uninstall_passive(rest));
    }
    if sub == "doctor" {
        return Some(doctor(rest));
    }
    if sub == "completions" {
        return Some(completions(rest));
    }
    if sub == "baseline" {
        return Some(baseline_command(rest, cargo_cmd));
    }
    if sub == "crab" {
        return Some(crab_command(rest));
    }
    if sub == "kraken" {
        return Some(kraken_command(
            rest,
            cargo_cmd,
            allow_warnings,
            github,
            sarif,
        ));
    }
    if sub == "fix" && !is_shim {
        return Some(fix_command(
            rest,
            cargo_cmd,
            allow_warnings,
            github,
            sarif.cloned(),
        ));
    }
    if sub == "ratchet" {
        return Some(ratchet_command(rest, cargo_cmd));
    }
    if sub == "map" {
        return Some(map_command(rest, cargo_cmd, allow_warnings, github));
    }
    if sub == "carpet" {
        return Some(carpet_command(rest));
    }
    if sub == "file" {
        return Some(file_command(rest, cargo_cmd, allow_warnings, github));
    }
    if sub == "sniff" && !is_shim {
        return Some(sniff_command());
    }
    if sub == "grep" && !is_shim {
        return Some(grep_command(rest, cargo_cmd, allow_warnings, github));
    }
    if sub == "customs" && !is_shim {
        return Some(customs_command(rest, cargo_cmd));
    }
    if sub == "autopsy" && !is_shim {
        return Some(autopsy_command(rest, cargo_cmd, allow_warnings, github));
    }
    if sub == "interrogate" && !is_shim {
        return Some(interrogate_command(rest, cargo_cmd, allow_warnings, github));
    }
    None
}

/// Verdict after a clean-of-errors audit: ratchet, warnings, stopwatch,
/// compass and crab. Some(code) = blocked, exit now; None = run for real.
fn report_fatal_errors(audit: &AuditResult) {
    const EPITAPHS_EN: [&str; 4] = [
        "here lies a build, slain by its own errors",
        "requiescat in pace, little compilation",
        "it compiled bravely; it compiled once",
        "ashes to ashes, errors to fatal",
    ];
    const EPITAPHS_RU: [&str; 4] = [
        "здесь покоится сборка, сражённая собственными ошибками",
        "покойся с миром, маленькая компиляция",
        "она честно пыталась скомпилироваться",
        "прах к праху, ошибки к fatal",
    ];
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
    eprintln!(
        "🪦 {}",
        pick(EPITAPHS_EN[audit.errors % 4], EPITAPHS_RU[audit.errors % 4])
    );
    fire_on_fail_hook();
}

fn report_blocking_warnings(
    audit: &AuditResult,
    manifest_dir: &Path,
    ratchet_over: bool,
    _ratchet_allows: bool,
    _allow_warnings: bool,
    ceiling_shown: usize,
) {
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
    if ratchet_over {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🧊 ratchet: {} warning(s) over the ceiling {} — blocked. The ratchet only tightens: fix sins, then `ratchet --set` to lock the gain.",
                    audit.warnings, ceiling_shown
                ),
                &format!(
                    "[rust-inquisitor] 🧊 храповик: предупреждений: {} при потолке {} — заблокировано. Храповик только ужесточается: исправь грехи и запусти `ratchet --set`.",
                    audit.warnings, ceiling_shown
                )
            )
        );
    }
    print_compass(
        manifest_dir,
        audit.errors,
        audit.warnings,
        audit.known_warnings,
    );
    fire_on_fail_hook();
}

fn report_slow_audit(audit: &AuditResult, manifest_dir: &Path, max_seconds: Option<u64>) {
    eprintln!(
        "{}",
        pick(
            &format!(
                "[rust-inquisitor] ⏱️ STOPWATCH: audit took {} — over the {}s limit. Too slow is a sin too. Build blocked.",
                format_elapsed_ms(audit.elapsed_ms),
                max_seconds.unwrap_or(0)
            ),
            &format!(
                "[rust-inquisitor] ⏱️ СЕКУНДОМЕР: аудит занял {} — дольше лимита {}с. Медлительность — тоже грех. Сборка заблокирована.",
                format_elapsed_ms(audit.elapsed_ms),
                max_seconds.unwrap_or(0)
            )
        )
    );
    print_compass(
        manifest_dir,
        audit.errors,
        audit.warnings,
        audit.known_warnings,
    );
    fire_on_fail_hook();
}

fn report_success_notes(
    audit: &AuditResult,
    allow_warnings: bool,
    ratchet_allows: bool,
    ceiling_shown: usize,
    max_seconds: Option<u64>,
) {
    if max_seconds.is_some() {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] ⏱️ stopwatch: audit took {} (limit {}s) — within limits.",
                    format_elapsed_ms(audit.elapsed_ms),
                    max_seconds.unwrap_or(0)
                ),
                &format!(
                    "[rust-inquisitor] ⏱️ секундомер: аудит занял {} (лимит {}с) — в пределах.",
                    format_elapsed_ms(audit.elapsed_ms),
                    max_seconds.unwrap_or(0)
                )
            )
        );
    }

    if audit.warnings > 0 && ratchet_allows && !allow_warnings {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🧊 ratchet: {} warning(s) within the ceiling {} — allowed. Fix sins and run `ratchet --set` to tighten.",
                    audit.warnings, ceiling_shown
                ),
                &format!(
                    "[rust-inquisitor] 🧊 храповик: предупреждений: {} в пределах потолка {} — разрешено. Исправь грехи и запусти `ratchet --set`, чтобы ужесточить.",
                    audit.warnings, ceiling_shown
                )
            )
        );
    } else if audit.warnings > 0 {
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
}

fn explicit_verdict(
    audit: &AuditResult,
    manifest_dir: &Path,
    allow_warnings: bool,
    max_seconds: Option<u64>,
) -> Option<i32> {
    // 🧊 Ratchet: a ceiling on blocking warnings that only tightens.
    // At/under the ceiling warnings pass; over it they block regardless.
    let ratchet_ceiling = if env_flag("RUST_INQUISITOR_NO_RATCHET") {
        None
    } else {
        load_ratchet(&ratchet_path_for(manifest_dir))
    };
    let ceiling_shown = ratchet_ceiling.unwrap_or(0);
    let ratchet_over = ratchet_ceiling.is_some_and(|c| audit.warnings > c);
    let ratchet_allows = ratchet_ceiling.is_some_and(|c| audit.warnings <= c);

    if audit.errors > 0 {
        report_fatal_errors(audit);
        return Some(EXIT_FATAL);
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

    if audit.warnings > 0 && (ratchet_over || (!allow_warnings && !ratchet_allows)) {
        report_blocking_warnings(
            audit,
            manifest_dir,
            ratchet_over,
            ratchet_allows,
            allow_warnings,
            ceiling_shown,
        );
        return Some(EXIT_BLOCKED_WARNINGS);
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
        fire_on_fail_hook();
        return Some(audit.exit_code);
    }

    // ⏱️ Stopwatch: an audit that dawdles past the limit blocks too —
    // slow is a sin of its own. (Errors and blocking warnings above
    // still outrank it.)
    if audit.slow {
        report_slow_audit(audit, manifest_dir, max_seconds);
        return Some(EXIT_BLOCKED_WARNINGS);
    }
    report_success_notes(
        audit,
        allow_warnings,
        ratchet_allows,
        ceiling_shown,
        max_seconds,
    );

    print_compass(
        manifest_dir,
        audit.errors,
        audit.warnings,
        audit.known_warnings,
    );
    maybe_crab(manifest_dir);
    None
}
fn cli_main(argv: &[String], cargo_cmd: &Path, is_shim: bool) -> i32 {
    let flags = match parse_cli_flags(argv, cargo_cmd, is_shim) {
        Ok(f) => f,
        Err(code) => return code,
    };
    let CliFlags {
        allow_warnings,
        strict,
        github,
        profile,
        max_seconds,
        sarif,
        index: i,
    } = flags;

    let sub = argv[i].clone();
    let rest: Vec<String> = argv[i + 1..].to_vec();

    if let Some(code) = dispatch_builtin(
        &sub,
        &rest,
        cargo_cmd,
        is_shim,
        allow_warnings,
        github,
        sarif.as_ref(),
    ) {
        return code;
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
    let mut strict = resolve_strict(strict, &project_cfg);
    let mut allow_warnings = resolve_allow_warnings(allow_warnings, &project_cfg);
    let github = resolve_github(github, &project_cfg);
    // 🎭 Profile: mercy forgives warnings and mutes the police;
    // cruel forces strict mode and the panic police (unsafe ban is
    // already on by default — see AuditOptions::no_unsafe).
    let mut panic_override: Option<bool> = None;
    let mut no_unsafe = true;
    match profile.as_deref() {
        Some("mercy") => {
            allow_warnings = true;
            strict = false;
            panic_override = Some(false);
            no_unsafe = false;
        }
        Some("cruel") => {
            strict = true;
            panic_override = Some(true);
        }
        _ => {}
    }
    let baseline = if env_flag("RUST_INQUISITOR_NO_BASELINE") {
        None
    } else {
        load_baseline(&baseline_path_for(&manifest_dir))
    };
    let audit = run_audit(
        &sub,
        &rest,
        &AuditOptions {
            mode: AuditMode {
                allow_warnings,
                quiet: false,
                strict,
            },
            report: AuditReport { github, sarif },
            police: AuditPolice {
                no_unsafe,
                panic_override,
            },
            max_seconds,
        },
        cargo_cmd,
        baseline.as_ref(),
    );

    if let Some(code) = explicit_verdict(&audit, &manifest_dir, allow_warnings, max_seconds) {
        return code;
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
        if let Some(p) = resolve_real_cargo(&argv0_path) {
            p
        } else {
            if is_russian() {
                eprintln!("[rust-inquisitor] 💀 FATAL: не нашёл настоящий cargo в PATH");
            } else {
                eprintln!("[rust-inquisitor] 💀 FATAL: could not find the real cargo in PATH");
            }
            std::process::exit(EXIT_FATAL);
        }
    } else {
        PathBuf::from("cargo")
    };

    std::process::exit(cli_main(cli_args, &cargo_cmd, shim));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::destroyer::{
        AuditFinding, SarifEntry, annotation_escape_data, annotation_escape_prop, build_audit_args,
        build_sarif, cargo_warning_message, crab_eat_plan, crab_roll, deadline_exceeded,
        escalate_line, github_annotation, is_cargo_warning_summary, is_december_month,
        is_self_nesting, panic_findings_in_line, sanitize_rustflags_value, strict_force_warn_flags,
        transform_raw_diagnostic,
    };
    use crate::helper::{
        JudgeDecision, Lang, PassiveMode, ProjectConfig, SHIM_MARKER, aggregate_sins,
        allow_attr_of, append_shim_block, autopsy_groups, carpet_counts, civil_from_days,
        compass_hint, completion_script, crab_original_path, diagnostic_fingerprint,
        duplicate_packages, fnv1a64, grep_finding_matches, heat_bar, is_blanket_allow,
        is_rustc_summary_diagnostic, json_escape, json_string_field, json_u32_field,
        judge_decision, judge_groups, lang_from_list, lang_from_tag, parse_fixed_report,
        parse_json_string_at, parse_metadata_packages, parse_passive_args,
        parse_project_config_text, parse_ratchet, parse_ymd, path_matches, plan_wrapper_install,
        remove_shim_block, remove_wrapper_lines, sniff_class, strict_from, ymd_expired,
    };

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
        assert!(plan.text.contains("rustdoc = \"/opt/bin/rust-inquisitor\""));
        assert_eq!(plan.todo.len(), 3);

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
        assert_eq!(plan.todo, ["rustc-workspace-wrapper", "rustdoc"]);
        assert_eq!(plan.foreign.len(), 1);
        assert_eq!(plan.foreign[0].0, "rustc-wrapper");
        assert!(
            plan.text.contains("sccache"),
            "foreign line untouched:\n{}",
            plan.text
        );
        assert!(plan.text.contains("rustc-workspace-wrapper ="));

        let cfg2 = "[build]\nrustc-wrapper = \"/opt/bin/rust-inquisitor\"\nrustc-workspace-wrapper = \"/opt/bin/rust-inquisitor\"\nrustdoc = \"/opt/bin/rust-inquisitor\"\n";
        let plan2 = plan_wrapper_install(cfg2, exe);
        assert_eq!(plan2.todo, [] as [&str; 0]);
        assert_eq!(plan2.already.len(), 3);
        assert_eq!(plan2.text, cfg2, "idempotent: text unchanged");

        // Dotted form counts as occupied too.
        let cfg3 = "build.rustc-wrapper = \"/usr/bin/sccache\"\n";
        let plan3 = plan_wrapper_install(cfg3, exe);
        assert_eq!(plan3.foreign.len(), 1);
        assert_eq!(plan3.todo, ["rustc-workspace-wrapper", "rustdoc"]);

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
        let cfg = "[build]\njobs = 4\n# >>> rust-inquisitor passive\nrustc-wrapper = \"/opt/bin/rust-inquisitor\"\nrustc-workspace-wrapper = \"/usr/bin/sccache\"\nrustdoc = \"/opt/bin/rust-inquisitor\"\n";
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
        assert!(!out.contains("rustdoc"), "rustdoc hook gone:\n{out}");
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
            assert_eq!(audit_sub, if sub == "clippy" { "clippy" } else { "build" });
            let (_, args) = build_audit_args(sub, &v(&[]), false);
            assert!(
                !args.contains(&"--all-targets".to_string()),
                "non-strict {sub}: {args:?}"
            );
        }
    }

    #[test]
    fn crab_original_path_strips_suffix() {
        let p = crab_original_path(Path::new("/x/src/lib.rs.rust-inquisitor-crab.bak"));
        assert_eq!(p, Path::new("/x/src/lib.rs"));
    }

    #[test]
    fn panic_findings_in_line_basics() {
        let pats: Vec<(String, String)> = vec![
            (
                concat!(".unwrap", "()").to_string(),
                "panic-unwrap".to_string(),
            ),
            (
                concat!("panic", "!(").to_string(),
                "panic-macro".to_string(),
            ),
        ];
        let hits = panic_findings_in_line("    let x = foo.unwrap();", &pats);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, "panic-unwrap");
        assert_eq!(hits[0].2, 16);
        assert_eq!(
            panic_findings_in_line("// foo.unwrap() in a comment", &pats),
            [] as [(std::string::String, std::string::String, u32); 0]
        );
        assert_eq!(
            panic_findings_in_line("let y = foo.unwrap_or_default();", &pats),
            [] as [(std::string::String, std::string::String, u32); 0]
        );
        assert_eq!(panic_findings_in_line("panic!(\"boom\")", &pats).len(), 1);
    }

    #[test]
    fn december_detection() {
        assert!(is_december_month(11_316)); // 2000-12-25
        assert!(!is_december_month(10_957)); // 2000-01-01
        assert!(is_december_month(20_805)); // 2026-12-18
    }

    #[test]
    fn sanitize_drops_muffling_tokens() {
        let (clean, changed) =
            sanitize_rustflags_value("-A warnings --cap-lints allow -C opt-level=2");
        assert_eq!(clean, "-C opt-level=2");
        assert!(changed);
        let (clean, changed) = sanitize_rustflags_value("-Awarnings -D warnings");
        assert_eq!(clean, "-D warnings");
        assert!(changed);
        let (clean, changed) = sanitize_rustflags_value("--cap-lints=warn -A deprecated");
        assert_eq!(clean, "-A deprecated");
        assert!(changed);
        let (clean, changed) = sanitize_rustflags_value("-C opt-level=2");
        assert_eq!(clean, "-C opt-level=2");
        assert!(!changed);
        let (clean, changed) = sanitize_rustflags_value("-A unused");
        assert_eq!(clean, "-A unused");
        assert!(!changed);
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

    #[test]
    fn ratchet_parse_basics() {
        assert_eq!(parse_ratchet("3\n"), Some(3));
        assert_eq!(parse_ratchet(" 12 "), Some(12));
        assert_eq!(parse_ratchet(""), None);
        assert_eq!(parse_ratchet("many"), None);
        assert_eq!(parse_ratchet("-1"), None);
    }

    #[test]
    fn axe_fixed_report_parsing() {
        let sample = "   Compiling demo v0.1.0\nFixed src/main.rs (1 fix)\nFixed src/lib.rs (2 fixes)\nFixed src/main.rs (1 fix)\nwarning: unused\n";
        let (touched, applied) = parse_fixed_report(sample);
        assert_eq!(
            touched,
            vec!["src/main.rs".to_string(), "src/lib.rs".to_string()]
        );
        assert_eq!(applied, 4);
        assert_eq!(parse_fixed_report("nothing fixed\n"), (Vec::new(), 0));
    }

    #[test]
    fn map_aggregation_and_bars() {
        let f = vec![
            ("src/b.rs".to_string(), false),
            ("src/b.rs".to_string(), false),
            ("src/a.rs".to_string(), true),
            ("src/b.rs".to_string(), true),
        ];
        assert_eq!(
            aggregate_sins(&f),
            vec![
                ("src/b.rs".to_string(), 2, 1),
                ("src/a.rs".to_string(), 0, 1)
            ]
        );
        assert_eq!(heat_bar(0, 5), "");
        assert_eq!(heat_bar(5, 5).chars().count(), 24);
        assert_eq!(heat_bar(1, 5).chars().count(), 5);
        assert!(heat_bar(1, 100).chars().count() >= 1);
    }

    #[test]
    fn loupe_customs_and_stopwatch_helpers() {
        let f = AuditFinding {
            code: "unused_variables".to_string(),
            file: "src/main.rs".to_string(),
            line: Some(2),
            col: Some(9),
            message: "unused variable: `x`".to_string(),
            fingerprint: "abc123".to_string(),
            known: false,
            is_error: false,
        };
        assert!(grep_finding_matches(&f, "unused", &[], ""));
        assert!(grep_finding_matches(&f, "UNUSED_VAR", &[], ""));
        assert!(grep_finding_matches(&f, "", &["unused".to_string()], ""));
        assert!(grep_finding_matches(&f, "", &[], "main.rs"));
        assert!(grep_finding_matches(&f, "variable: `x`", &[], ""));
        assert!(!grep_finding_matches(&f, "deprecated", &[], ""));
        assert!(!grep_finding_matches(
            &f,
            "unused",
            &["deprecated".to_string()],
            ""
        ));
        assert!(!grep_finding_matches(&f, "", &[], "other.rs"));

        let meta = r#"{"packages":[{"name":"foo","version":"1.0.0","dependencies":[{"name":"bar","version":"9.9.9"}]},{"name":"foo","version":"2.0.0"},{"name":"bar","version":"0.3.0"}],"resolve":null}"#;
        let pkgs = parse_metadata_packages(meta);
        assert_eq!(
            pkgs,
            vec![
                ("foo".to_string(), "1.0.0".to_string()),
                ("foo".to_string(), "2.0.0".to_string()),
                ("bar".to_string(), "0.3.0".to_string()),
            ]
        );
        assert_eq!(
            duplicate_packages(&pkgs),
            vec![(
                "foo".to_string(),
                vec!["1.0.0".to_string(), "2.0.0".to_string()]
            )]
        );
        assert_eq!(
            duplicate_packages(&[("a".to_string(), "1".to_string())]),
            [] as [(std::string::String, std::vec::Vec<std::string::String>); 0]
        );
        assert_eq!(
            parse_metadata_packages("{}"),
            [] as [(std::string::String, std::string::String); 0]
        );

        assert!(deadline_exceeded(10_001, Some(10)));
        assert!(!deadline_exceeded(10_000, Some(10)));
        assert!(!deadline_exceeded(999_999, None));
        assert_eq!(format_elapsed_ms(0), "0.0s");
        assert_eq!(format_elapsed_ms(12_345), "12.3s");
        assert_eq!(format_elapsed_ms(999), "0.9s");

        for sh in ["bash", "zsh", "fish", "powershell"] {
            assert!(
                completion_script(sh).is_some_and(|s| s.contains("customs")
                    && s.contains("grep")
                    && s.contains("max-seconds")),
                "{sh}"
            );
        }
    }

    #[test]
    fn autopsy_and_judge_grouping() {
        let mk = |code: &str, message: &str, file: &str, known: bool, is_error: bool, fp: &str| {
            AuditFinding {
                code: code.to_string(),
                file: file.to_string(),
                line: Some(1),
                col: Some(2),
                message: message.to_string(),
                fingerprint: fp.to_string(),
                known,
                is_error,
            }
        };
        let findings = vec![
            mk(
                "unused_variables",
                "unused variable: `a`",
                "src/a.rs",
                false,
                false,
                "fp1",
            ),
            mk(
                "unused_variables",
                "unused variable: `a`",
                "src/b.rs",
                false,
                false,
                "fp2",
            ),
            mk(
                "unused_variables",
                "unused variable: `b`",
                "src/a.rs",
                false,
                false,
                "fp3",
            ),
            mk("E0425", "cannot find function", "src/a.rs", false, true, ""),
            mk("E0425", "cannot find function", "src/c.rs", false, true, ""),
            mk("dead_code", "never used", "src/a.rs", true, false, "fp9"),
        ];
        let groups = autopsy_groups(&findings);
        assert_eq!(groups.len(), 4);
        assert!(
            groups[0].is_error && groups[0].count == 2,
            "errors first: {groups:?}"
        );
        assert_eq!(groups[0].first_file, "src/a.rs");
        assert!(groups[1].count == 2 && !groups[1].is_error);
        assert_eq!(groups[1].blocking, 2);
        assert!(groups.iter().any(|g| g.known == 1 && g.code == "dead_code"));

        let judge = judge_groups(&findings);
        assert_eq!(judge.len(), 2);
        assert_eq!(judge[0].count, 2);
        assert_eq!(
            judge[0].fingerprints,
            vec!["fp1".to_string(), "fp2".to_string()]
        );
        assert!(judge.iter().all(|g| g.code != "dead_code"));

        assert_eq!(judge_decision("F"), JudgeDecision::Fix);
        assert_eq!(judge_decision(" fix "), JudgeDecision::Fix);
        assert_eq!(judge_decision("BASELINE"), JudgeDecision::Baseline);
        assert_eq!(judge_decision("b"), JudgeDecision::Baseline);
        assert_eq!(judge_decision(""), JudgeDecision::Skip);
        assert_eq!(judge_decision("whatever"), JudgeDecision::Skip);

        for sh in ["bash", "zsh", "fish", "powershell"] {
            assert!(
                completion_script(sh)
                    .is_some_and(|s| s.contains("autopsy") && s.contains("interrogate")),
                "{sh}"
            );
        }
    }

    #[test]
    fn carpet_sniff_compass_dates() {
        assert_eq!(
            allow_attr_of(concat!("    #[allow", "(unused_variables)]")),
            Some("unused_variables".to_string())
        );
        assert_eq!(allow_attr_of("    let x = foo.allow(1);"), None);
        assert!(is_blanket_allow("warnings"));
        assert!(is_blanket_allow("dead_code, warnings"));
        assert!(!is_blanket_allow("dead_code"));
        assert_eq!(
            carpet_counts(concat!(
                "#[allow",
                "(warnings)]\n// #[allow",
                "(dead_code)]\n#[allow",
                "(dead_code)]\n"
            )),
            (2, 1)
        );
        assert_eq!(sniff_class("warning: unused variable"), 1);
        assert_eq!(sniff_class("error[E0308]: mismatched types"), 2);
        assert_eq!(sniff_class("   Compiling demo v0.1.0"), 0);
        assert!(compass_hint(1, 5, 0, false, 0).is_none());
        assert!(compass_hint(0, 0, 0, false, 2).is_some_and(|(en, _)| en.contains("crab")));
        assert!(
            compass_hint(0, 3, 0, false, 0).is_some_and(|(en, _)| en.contains("ratchet --set"))
        );
        assert!(compass_hint(0, 3, 0, true, 0).is_some_and(|(en, _)| en.contains("fix")));
        assert!(compass_hint(0, 0, 2, true, 0).is_some_and(|(en, _)| en.contains("--prune")));
        assert_eq!(parse_ymd("2026-12-19"), Some((2026, 12, 19)));
        assert_eq!(parse_ymd("2026-13-01"), None);
        assert_eq!(parse_ymd("soon"), None);
        assert!(ymd_expired((2026, 1, 1), (2026, 1, 2)));
        assert!(!ymd_expired((2026, 1, 1), (2026, 1, 1)));
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20454), (2026, 1, 1));
        assert!(path_matches("src/lib.rs", "lib.rs"));
        assert!(path_matches("src/lib.rs", "/tmp/proj/src/lib.rs"));
        assert!(!path_matches("src/lib.rs", "src/other.rs"));
    }
}
