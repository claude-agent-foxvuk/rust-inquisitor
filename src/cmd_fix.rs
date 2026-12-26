//! `fix` — 🪓 the axe: machine-applicable autofixes, the dry-run snapshot,
//! and the `Fixed ...` report parser.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::destroyer::{AuditMode, AuditOptions, AuditPolice, AuditReport, AuditResult, run_audit};
use crate::helper::{
    baseline_path_for, env_flag, find_manifest_dir, forward_manifest_path_args, load_baseline,
    load_project_config, pick, resolve_allow_warnings, resolve_github,
};
use crate::{EXIT_BLOCKED_WARNINGS, EXIT_FATAL};

/// Parse a cargo/clippy `--fix` report: lines like
/// `Fixed src/main.rs (2 fixes)`. Returns (unique files, total fixes).
pub(crate) fn parse_fixed_report(text: &str) -> (Vec<String>, usize) {
    let mut touched: Vec<String> = Vec::new();
    let mut applied = 0usize;
    for line in text.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("Fixed ") else {
            continue;
        };
        let name = rest.split_whitespace().next().unwrap_or("");
        if !name.is_empty() && !touched.iter().any(|f| f == name) {
            touched.push(name.to_string());
        }
        if let Some(open) = rest.rfind('(')
            && let Some(close) = rest.rfind(')')
            && close > open
            && let Some(n) = rest[open + 1..close].split_whitespace().next()
            && let Ok(v) = n.parse::<usize>()
        {
            applied += v;
        }
    }
    (touched, applied)
}

/// Run one axe pass (`cargo fix` or `cargo clippy --fix`) and count what it cut.
pub(crate) fn axe_pass(cargo_cmd: &Path, sub: &str, forward: &[String]) -> (Vec<String>, usize) {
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

/// Both axe passes (`cargo fix`, then `cargo clippy --fix`), merged into
/// one touched-file list and one fix count.
fn axe_swing(cargo_cmd: &Path, forward: &[String]) -> (Vec<String>, usize) {
    let (mut all_files, mut fixes) = axe_pass(cargo_cmd, "fix", forward);
    let (clippy_files, extra_fixes) = axe_pass(cargo_cmd, "clippy", forward);
    fixes += extra_fixes;
    for f in clippy_files {
        if !all_files.contains(&f) {
            all_files.push(f);
        }
    }
    (all_files, fixes)
}
fn axe_verdict(r: &AuditResult, allow_warnings: bool) -> i32 {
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
    let forward = forward_manifest_path_args(rest);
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
    let (all_files, fixes) = axe_swing(cargo_cmd, &forward);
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
        mode: AuditMode {
            allow_warnings,
            quiet: false,
            strict: true,
        },
        report: AuditReport { github, sarif },
        police: AuditPolice {
            no_unsafe: true,
            panic_override: None,
        },
        max_seconds: None,
    };
    let r = run_audit("clippy", &forward, &opts, cargo_cmd, baseline.as_ref());
    axe_verdict(&r, allow_warnings)
}
