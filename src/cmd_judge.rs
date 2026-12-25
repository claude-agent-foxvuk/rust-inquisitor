//! Judge commands: 🧬 `autopsy` folds cascades of identical findings into
//! groups with counters (the root cause first, not fifty copies of it), and
//! 🕵️ `interrogate` asks the fate of every blocking warning group — axe,
//! baseline, or skip — collects the verdicts, then executes them once.

use std::io::{BufRead, Write};
use std::path::Path;

use crate::cmd_fix::axe_pass;
use crate::config::{
    baseline_expired, baseline_path_for, find_manifest_dir, load_baseline, load_project_config,
    resolve_allow_warnings, resolve_github, resolve_strict,
};
use crate::destroyer::{AuditFinding, AuditOptions, run_audit};
use crate::lang::{env_flag, pick};
use crate::{EXIT_BLOCKED_WARNINGS, EXIT_FATAL};

/// One folded finding group for `autopsy`: identical (severity, code,
/// message) findings collapsed, first occurrence kept for orientation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AutopsyGroup {
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) is_error: bool,
    pub(crate) count: usize,
    pub(crate) blocking: usize,
    pub(crate) known: usize,
    pub(crate) first_file: String,
    pub(crate) first_line: Option<u32>,
    pub(crate) first_col: Option<u32>,
}

/// Fold findings into autopsy groups: errors first (they are fatal), then
/// by repetition count, then code/message for a stable order.
pub(crate) fn autopsy_groups(findings: &[AuditFinding]) -> Vec<AutopsyGroup> {
    let mut groups: Vec<AutopsyGroup> = Vec::new();
    for f in findings {
        if let Some(g) = groups
            .iter_mut()
            .find(|g| g.is_error == f.is_error && g.code == f.code && g.message == f.message)
        {
            g.count += 1;
            if f.known {
                g.known += 1;
            } else {
                g.blocking += 1;
            }
        } else {
            groups.push(AutopsyGroup {
                code: f.code.clone(),
                message: f.message.clone(),
                is_error: f.is_error,
                count: 1,
                blocking: usize::from(!f.known),
                known: usize::from(f.known),
                first_file: f.file.clone(),
                first_line: f.line,
                first_col: f.col,
            });
        }
    }
    groups.sort_by(|a, b| {
        b.is_error
            .cmp(&a.is_error)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.code.cmp(&b.code))
            .then_with(|| a.message.cmp(&b.message))
    });
    groups
}

/// `file:line:col` for display, `(cargo)` when a finding has no file.
fn finding_loc(file: &str, line: Option<u32>, col: Option<u32>) -> String {
    let shown = if file.is_empty() { "(cargo)" } else { file };
    match (line, col) {
        (Some(l), Some(c)) => format!("{shown}:{l}:{c}"),
        (Some(l), None) => format!("{shown}:{l}"),
        _ => shown.to_string(),
    }
}

/// `rust-inquisitor autopsy [--clippy]` — 🧬 one quiet audit, folded:
/// identical findings collapse into one row with a counter, root causes
/// (errors, then the loudest groups) first. Exit codes as usual: project
/// errors are fatal (101), unknown warnings block (2).
pub(crate) fn autopsy_command(
    rest: &[String],
    cargo_cmd: &Path,
    allow_cli: bool,
    github_cli: bool,
) -> i32 {
    let clippy = rest.iter().any(|a| a == "--clippy");
    let audit_args: Vec<String> = rest
        .iter()
        .filter(|a| a.as_str() != "--clippy")
        .cloned()
        .collect();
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
    let groups = autopsy_groups(&r.findings);
    if groups.is_empty() {
        if r.exit_code != 0 {
            return r.exit_code;
        }
        eprintln!(
            "{}",
            pick(
                "🧬 autopsy: nothing to dissect — no findings.",
                "🧬 автопсия: вскрывать нечего — находок нет.",
            )
        );
        return 0;
    }
    eprintln!(
        "{}",
        pick(
            &format!(
                "🧬 autopsy: {} finding(s) folded into {} group(s) (root causes first):",
                r.findings.len(),
                groups.len()
            ),
            &format!(
                "🧬 автопсия: находок: {} свёрнуто в групп: {} (первопричины сверху):",
                r.findings.len(),
                groups.len()
            )
        )
    );
    for g in &groups {
        let level = if g.is_error { "fatal error" } else { "error" };
        let code = if g.code.is_empty() {
            "-"
        } else {
            g.code.as_str()
        };
        eprintln!(
            "  ×{} {level} [{code}] {} [blocking: {}, known: {}] {}",
            g.count,
            finding_loc(&g.first_file, g.first_line, g.first_col),
            g.blocking,
            g.known,
            g.message
        );
    }
    eprintln!(
        "{}",
        pick(
            &format!(
                "[rust-inquisitor] 🧬 autopsy: errors: {}, blocking warnings: {}, known: {}.",
                r.errors, r.warnings, r.known_warnings
            ),
            &format!(
                "[rust-inquisitor] 🧬 автопсия: ошибок: {}, блокирующих предупреждений: {}, известных: {}.",
                r.errors, r.warnings, r.known_warnings
            )
        )
    );
    if r.errors > 0 {
        return EXIT_FATAL;
    }
    if r.warnings > 0 && !allow_warnings {
        return EXIT_BLOCKED_WARNINGS;
    }
    0
}

/// The three fates the interrogator offers per warning group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JudgeDecision {
    /// Swing the axe (whole project) once after questioning.
    Fix,
    /// Record the group's fingerprints in the baseline.
    Baseline,
    /// Leave it blocking.
    Skip,
}

/// Parse one interrogation answer: first letter (or the whole word),
/// anything else — including an empty line — means skip.
pub(crate) fn judge_decision(input: &str) -> JudgeDecision {
    match input.trim().to_ascii_lowercase().as_str() {
        "f" | "fix" => JudgeDecision::Fix,
        "b" | "baseline" | "known" => JudgeDecision::Baseline,
        _ => JudgeDecision::Skip,
    }
}

/// One blocking warning group under interrogation: non-error, not already
/// baseline-known findings grouped by (code, message), fingerprints kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct JudgeGroup {
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) count: usize,
    pub(crate) first_file: String,
    pub(crate) first_line: Option<u32>,
    pub(crate) first_col: Option<u32>,
    pub(crate) fingerprints: Vec<String>,
}

/// Group the findings that need a verdict: warnings the baseline does not
/// know yet, loudest groups first.
pub(crate) fn judge_groups(findings: &[AuditFinding]) -> Vec<JudgeGroup> {
    let mut groups: Vec<JudgeGroup> = Vec::new();
    for f in findings {
        if f.is_error || f.known {
            continue;
        }
        if let Some(g) = groups
            .iter_mut()
            .find(|g| g.code == f.code && g.message == f.message)
        {
            g.count += 1;
            if !f.fingerprint.is_empty() && !g.fingerprints.contains(&f.fingerprint) {
                g.fingerprints.push(f.fingerprint.clone());
            }
        } else {
            let mut fingerprints = Vec::new();
            if !f.fingerprint.is_empty() {
                fingerprints.push(f.fingerprint.clone());
            }
            groups.push(JudgeGroup {
                code: f.code.clone(),
                message: f.message.clone(),
                count: 1,
                first_file: f.file.clone(),
                first_line: f.line,
                first_col: f.col,
                fingerprints,
            });
        }
    }
    groups.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.code.cmp(&b.code))
            .then_with(|| a.message.cmp(&b.message))
    });
    groups
}

/// Ask the fate of every group (prompts on stderr, answers from stdin);
/// an empty line or a closed stdin means skip from there on.
fn ask_verdicts(groups: &[JudgeGroup]) -> Vec<(JudgeGroup, JudgeDecision)> {
    eprintln!(
        "{}",
        pick(
            &format!(
                "🕵️ interrogate: {} blocking group(s). Answer per group; verdicts run after questioning.",
                groups.len()
            ),
            &format!(
                "🕵️ дознаватель: блокирующих групп: {}. Отвечай по каждой; приговоры исполнятся после допроса.",
                groups.len()
            )
        )
    );
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut decisions: Vec<(JudgeGroup, JudgeDecision)> = Vec::new();
    let mut stdin_closed = false;
    for (idx, g) in groups.iter().enumerate() {
        if stdin_closed {
            decisions.push((g.clone(), JudgeDecision::Skip));
            continue;
        }
        let code = if g.code.is_empty() {
            "-"
        } else {
            g.code.as_str()
        };
        eprintln!(
            "  [{}/{}] [{code}] {} ×{} — first: {}",
            idx + 1,
            groups.len(),
            g.message,
            g.count,
            finding_loc(&g.first_file, g.first_line, g.first_col)
        );
        eprint!(
            "{}",
            pick(
                "  fate: [f]ix (swing the axe) / [b]aseline (record as known) / [s]kip: ",
                "  участь: [f]ix (секира) / [b]aseline (в baseline) / [s]kip: ",
            )
        );
        let _ = std::io::stderr().flush();
        if let Some(Ok(answer)) = lines.next() {
            decisions.push((g.clone(), judge_decision(&answer)));
        } else {
            stdin_closed = true;
            eprintln!(
                "{}",
                pick(
                    "  (stdin closed — the rest is skipped)",
                    "  (stdin закрыт — остальные пропущены)",
                )
            );
            decisions.push((g.clone(), JudgeDecision::Skip));
        }
    }
    decisions
}

/// Record the Baseline verdicts into the baseline file (merged with what is
/// already there). Returns the number of groups recorded.
fn record_baseline_decisions(
    manifest_dir: &Path,
    decisions: &[(JudgeGroup, JudgeDecision)],
) -> Result<usize, i32> {
    let recorded_groups = decisions
        .iter()
        .filter(|(_, d)| *d == JudgeDecision::Baseline)
        .count();
    if recorded_groups == 0 {
        return Ok(0);
    }
    let path = baseline_path_for(manifest_dir);
    let mut fps = load_baseline(&path).unwrap_or_default();
    let mut recorded_fps = 0usize;
    for (g, d) in decisions {
        if *d == JudgeDecision::Baseline {
            for fp in &g.fingerprints {
                if fps.insert(fp.clone()) {
                    recorded_fps += 1;
                }
            }
        }
    }
    let mut sorted: Vec<String> = fps.into_iter().collect();
    sorted.sort();
    let mut text = String::from(
        "# rust-inquisitor baseline v1: warning fingerprints (level|code|file|message).\n\
         # Regenerate with: rust-inquisitor baseline\n",
    );
    for fp in &sorted {
        text.push_str(fp);
        text.push('\n');
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::write(&path, text) {
        Ok(()) => {
            eprintln!(
                "{}",
                pick(
                    &format!(
                        "[rust-inquisitor] 🕵️ interrogate: recorded {} new fingerprint(s) from {} group(s) -> {}",
                        recorded_fps,
                        recorded_groups,
                        path.display()
                    ),
                    &format!(
                        "[rust-inquisitor] 🕵️ дознаватель: записано новых отпечатков: {}, групп: {} -> {}",
                        recorded_fps,
                        recorded_groups,
                        path.display()
                    )
                )
            );
            if baseline_expired(&path) {
                eprintln!(
                    "{}",
                    pick(
                        "[rust-inquisitor] ⏳ baseline amnesty deadline has passed — these fingerprints will not be honored until it is refreshed (`rust-inquisitor baseline`).",
                        "[rust-inquisitor] ⏳ срок амнистии baseline истёк — эти отпечатки не будут действовать, пока срок не обновлён (`rust-inquisitor baseline`).",
                    )
                );
            }
            Ok(recorded_groups)
        }
        Err(e) => {
            eprintln!(
                "{}",
                pick(
                    &format!(
                        "[rust-inquisitor] 🕵️ interrogate: cannot write {}: {e}",
                        path.display()
                    ),
                    &format!(
                        "[rust-inquisitor] 🕵️ дознаватель: не могу записать {}: {e}",
                        path.display()
                    )
                )
            );
            Err(EXIT_FATAL)
        }
    }
}

/// Swing the axe once (whole project) for the Fix verdicts; returns the
/// touched files and the total number of applied fixes.
fn swing_for_verdicts(cargo_cmd: &Path, audit_args: &[String]) -> (Vec<String>, usize) {
    eprintln!(
        "{}",
        pick(
            "🪓 interrogate: swinging the axe (whole project)…",
            "🪓 дознаватель: секира замахивается (весь проект)…",
        )
    );
    let mut forward: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < audit_args.len() {
        if audit_args[i] == "--manifest-path" && i + 1 < audit_args.len() {
            forward.push(audit_args[i].clone());
            forward.push(audit_args[i + 1].clone());
            i += 2;
            continue;
        }
        if audit_args[i].starts_with("--manifest-path=") {
            forward.push(audit_args[i].clone());
        }
        i += 1;
    }
    let (mut touched, mut applied) = axe_pass(cargo_cmd, "fix", &forward);
    let (clippy_files, extra) = axe_pass(cargo_cmd, "clippy", &forward);
    for f in clippy_files {
        if !touched.contains(&f) {
            touched.push(f);
        }
    }
    applied += extra;
    let fixes = applied;
    eprintln!(
        "{}",
        pick(
            &format!(
                "🪓 axe: applied {fixes} fix(es) in {} file(s).",
                touched.len()
            ),
            &format!(
                "🪓 секира: применено исправлений: {fixes} в файлах: {}.",
                touched.len()
            )
        )
    );
    (touched, fixes)
}

/// `rust-inquisitor interrogate [--clippy]` — 🕵️ the interrogator: one quiet
/// audit, then for every blocking warning group it asks your verdict —
/// `f` swing the axe, `b` record in the baseline, `s` skip (default).
/// Verdicts are executed once after questioning (axe whole-project, then
/// baseline append), followed by a final quiet re-audit. Answers are read
/// line-by-line from stdin, so the verdicts can be piped in.
pub(crate) fn interrogate_command(
    rest: &[String],
    cargo_cmd: &Path,
    allow_cli: bool,
    github_cli: bool,
) -> i32 {
    let clippy = rest.iter().any(|a| a == "--clippy");
    let audit_args: Vec<String> = rest
        .iter()
        .filter(|a| a.as_str() != "--clippy")
        .cloned()
        .collect();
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
    let sub = if clippy { "clippy" } else { "check" };
    let r = run_audit(sub, &audit_args, &opts, cargo_cmd, baseline.as_ref());
    if r.errors > 0 {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🕵️ interrogate: errors: {} — fix the bleeding first, questions later.",
                    r.errors
                ),
                &format!(
                    "[rust-inquisitor] 🕵️ дознаватель: ошибок: {} — сначала останови кровь, вопросы потом.",
                    r.errors
                )
            )
        );
        return EXIT_FATAL;
    }
    if r.exit_code != 0 {
        return r.exit_code;
    }
    let groups = judge_groups(&r.findings);
    if groups.is_empty() {
        eprintln!(
            "{}",
            pick(
                "🕵️ interrogate: no blocking warnings — nobody to question.",
                "🕵️ дознаватель: блокирующих предупреждений нет — допрашивать некого.",
            )
        );
        return 0;
    }
    let decisions = ask_verdicts(&groups);
    let recorded_groups = match record_baseline_decisions(&manifest_dir, &decisions) {
        Ok(n) => n,
        Err(code) => return code,
    };
    let fix_groups = decisions
        .iter()
        .filter(|(_, d)| *d == JudgeDecision::Fix)
        .count();
    let skipped = decisions
        .iter()
        .filter(|(_, d)| *d == JudgeDecision::Skip)
        .count();
    if fix_groups > 0 {
        swing_for_verdicts(cargo_cmd, &audit_args);
    }
    let final_baseline = if recorded_groups > 0 {
        load_baseline(&baseline_path_for(&manifest_dir))
    } else {
        baseline.clone()
    };
    let r2 = run_audit(sub, &audit_args, &opts, cargo_cmd, final_baseline.as_ref());
    eprintln!(
        "{}",
        pick(
            &format!(
                "[rust-inquisitor] 🕵️ interrogate: verdicts executed (fix groups: {fix_groups}, baselined groups: {recorded_groups}, skipped: {skipped}). Remaining: errors: {}, blocking warnings: {}, known: {}.",
                r2.errors, r2.warnings, r2.known_warnings
            ),
            &format!(
                "[rust-inquisitor] 🕵️ дознаватель: приговоры исполнены (секира — групп: {fix_groups}, в baseline — групп: {recorded_groups}, пропущено: {skipped}). Осталось: ошибок: {}, блокирующих предупреждений: {}, известных: {}.",
                r2.errors, r2.warnings, r2.known_warnings
            )
        )
    );
    if r2.errors > 0 {
        return EXIT_FATAL;
    }
    if r2.warnings > 0 && !allow_warnings {
        return EXIT_BLOCKED_WARNINGS;
    }
    0
}
