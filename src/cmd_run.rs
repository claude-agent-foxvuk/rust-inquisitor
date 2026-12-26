//! Action commands: 🦀 `crab`, 🐙 `kraken`, 🧊 `ratchet`, `baseline`,
//! 👃 `sniff`, plus the 🧭 compass hint and the 🔔 siren hook shared with
//! the main verdict path.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::destroyer::{
    AuditMode, AuditOptions, AuditPolice, AuditReport, AuditResult, escalate_line, run_audit,
};
use crate::helper::{
    baseline_path_for, env_flag, find_manifest_dir, find_workspace_root,
    forward_manifest_path_args, is_russian, load_baseline, load_project_config, load_ratchet, pick,
    ratchet_path_for, resolve_allow_warnings, resolve_github, resolve_strict,
};
use crate::{EXIT_BLOCKED_WARNINGS, EXIT_FATAL};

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
            .is_some_and(|n| n.to_string_lossy().ends_with(".rust-inquisitor-crab.bak"))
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

fn kraken_verdict(total_errors: usize, blocking: usize, known: usize, allow_warnings: bool) -> i32 {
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

/// `rust-inquisitor kraken` — pre-flight full sweep: all-features/
/// all-targets check, strict clippy and docs, aggregated into one verdict.
/// Kraken only inspects: it never runs the user's command, never bites
/// (no crab) and writes no baseline. Findings from every phase are
/// deduplicated by fingerprint before counting.
#[must_use]
fn kraken_phase_options(
    idx: usize,
    allow_warnings: bool,
    github: bool,
    sarif: Option<&PathBuf>,
) -> AuditOptions {
    AuditOptions {
        mode: AuditMode {
            allow_warnings,
            quiet: false,
            strict: true,
        },
        report: AuditReport {
            github,
            sarif: if idx == 0 { sarif.cloned() } else { None },
        },
        police: AuditPolice {
            no_unsafe: true,
            panic_override: None,
        },
        max_seconds: None,
    }
}

pub(crate) fn kraken_command(
    rest: &[String],
    cargo_cmd: &Path,
    allow_cli: bool,
    github_cli: bool,
    sarif: Option<&PathBuf>,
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
    let forward = forward_manifest_path_args(rest);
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
        let phase_opts = kraken_phase_options(idx, allow_warnings, github, sarif);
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
    kraken_verdict(total_errors, blocking, known, allow_warnings)
}

fn ratchet_report(ceiling: Option<usize>, warnings: usize) -> i32 {
    match ceiling {
        Some(c) if warnings > c => {
            eprintln!(
                "{}",
                pick(
                    &format!(
                        "[rust-inquisitor] 🧊 ratchet: ceiling {c}, current {warnings} — OVER. Blocked."
                    ),
                    &format!(
                        "[rust-inquisitor] 🧊 храповик: потолок {c}, сейчас {warnings} — ПРЕВЫШЕН. Заблокировано."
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
                        "[rust-inquisitor] 🧊 ratchet: ceiling {c}, current {warnings} — within limits. (ratchet --set to tighten, --clear to remove)"
                    ),
                    &format!(
                        "[rust-inquisitor] 🧊 храповик: потолок {c}, сейчас {warnings} — в пределах. (ratchet --set — ужесточить, --clear — снять)"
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
                        "[rust-inquisitor] 🧊 ratchet: not set (current blocking warnings: {warnings}). Run `ratchet --set` to lock this ceiling."
                    ),
                    &format!(
                        "[rust-inquisitor] 🧊 храповик: не установлен (сейчас блокирующих предупреждений: {warnings}). Запусти `ratchet --set`, чтобы зафиксировать потолок."
                    )
                )
            );
            0
        }
    }
}

fn ratchet_clear(path: &Path) -> i32 {
    let existed = path.exists();
    let _removed = existed && std::fs::remove_file(path).is_ok();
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
    0
}

fn ratchet_set(path: &Path, ceiling: Option<usize>, warnings: usize, force: bool) -> i32 {
    if let Some(c) = ceiling
        && warnings > c
        && !force
    {
        eprintln!(
            "{}",
            pick(
                &format!(
                    "[rust-inquisitor] 🧊 ratchet: {warnings} warning(s) is above the ceiling {c} — refusing to raise it (use --force if you really mean it)."
                ),
                &format!(
                    "[rust-inquisitor] 🧊 храповик: {warnings} предупреждений выше потолка {c} — поднимать отказываюсь (нужен --force, если правда надо)."
                )
            )
        );
        return EXIT_BLOCKED_WARNINGS;
    }
    match std::fs::write(path, format!("{warnings}\n")) {
        Ok(()) => {
            eprintln!(
                "{}",
                pick(
                    &format!(
                        "[rust-inquisitor] 🧊 ratchet set: ceiling = {warnings} blocking warning(s). It only tightens from here."
                    ),
                    &format!(
                        "[rust-inquisitor] 🧊 храповик установлен: потолок = {warnings} блокирующих предупреждений. Дальше — только вниз."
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
    }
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
        return ratchet_clear(&path);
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
        mode: AuditMode {
            allow_warnings,
            quiet: false,
            strict,
        },
        report: AuditReport {
            github: false,
            sarif: None,
        },
        police: AuditPolice {
            no_unsafe: true,
            panic_override: None,
        },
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
        return ratchet_set(&path, ceiling, r.warnings, force);
    }
    ratchet_report(ceiling, r.warnings)
}

/// Classify one line of foreign cargo output: 0 = other, 1 = warning, 2 = error.
pub(crate) fn sniff_class(line: &str) -> u8 {
    let t = line.trim_start();
    if t.starts_with("error") {
        2
    } else {
        u8::from(t.starts_with("warning"))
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

fn parse_baseline_args(
    args: &[String],
) -> (bool, bool, Option<PathBuf>, &'static str, Vec<String>) {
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
    let (sub, rest): (&'static str, Vec<String>) = match own_args.first().map(String::as_str) {
        Some("clippy") => ("clippy", own_args[1..].to_vec()),
        Some("doc") => ("doc", own_args[1..].to_vec()),
        _ => ("build", own_args),
    };
    (strict_token, prune, sarif, sub, rest)
}

fn baseline_audit_options(strict: bool, sarif: Option<PathBuf>) -> AuditOptions {
    AuditOptions {
        mode: AuditMode {
            allow_warnings: true,
            quiet: true,
            strict,
        },
        report: AuditReport {
            github: false,
            sarif,
        },
        police: AuditPolice {
            no_unsafe: true,
            panic_override: None,
        },
        max_seconds: None,
    }
}

fn baseline_audit_failure(audit: &AuditResult) -> Option<i32> {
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
        return Some(EXIT_FATAL);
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
        return Some(audit.exit_code);
    }
    None
}

pub(crate) fn baseline_command(args: &[String], cargo_cmd: &Path) -> i32 {
    let (strict_token, prune, sarif, sub, rest) = parse_baseline_args(args);
    let dir = find_manifest_dir(&rest);
    let (_, project_cfg) = load_project_config(&dir);
    let strict = resolve_strict(strict_token, &project_cfg);
    let audit = run_audit(
        sub,
        &rest,
        &baseline_audit_options(strict, sarif),
        cargo_cmd,
        None,
    );

    if let Some(code) = baseline_audit_failure(&audit) {
        return code;
    }

    let mut fps = audit.fingerprints.clone();
    fps.sort();
    fps.dedup();
    let path = baseline_path_for(&dir);
    let mut pruned_count = 0usize;
    if prune {
        if let Some(existing) = load_baseline(&path) {
            let before = existing.len();
            fps.retain(|fp| existing.contains(fp));
            pruned_count = before.saturating_sub(fps.len());
        } else {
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
