//! Passive-mode setup and diagnostics: wrapper/rustdoc/shim installation
//! and removal, `doctor` (text + JSON), and shell completions.

use std::env;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::destroyer::{CrabMode, crab_mode};
use crate::helper::{
    ProjectConfig, assignment_value, baseline_path_for, env_flag, find_manifest_dir, is_russian,
    json_escape, load_baseline, load_project_config, pick, resolve_github, resolve_strict,
};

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
    if let Some(v) = inline {
        Ok(v)
    } else {
        *i += 1;
        args.get(*i).cloned().ok_or_else(|| flag.to_string())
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
    if let Some(idx) = lines.iter().position(|l| l.trim() == "[build]") {
        for (off, bline) in block.iter().enumerate() {
            lines.insert(idx + 1 + off, bline.clone());
        }
    } else {
        lines.push("[build]".to_string());
        lines.extend(block);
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
    let _ = write!(out, "export PATH=\"{shim_dir}:$PATH\"");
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
    env::current_exe().map_or_else(
        |_| "rust-inquisitor".to_string(),
        |p| p.to_string_lossy().into_owned(),
    )
}

/// Copy `path` to `<name>.rust-inquisitor.bak.<unix-seconds>.<pid>` next to it.
pub(crate) fn backup_file(path: &Path) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let name = format!(
        "{}.rust-inquisitor.bak.{secs}.{}",
        path.file_name()?.to_string_lossy(),
        std::process::id()
    );
    let backup = path.with_file_name(name);
    std::fs::copy(path, &backup).ok()?;
    Some(backup)
}

fn ensure_dir(path: &Path) -> bool {
    if let Err(e) = std::fs::create_dir_all(path) {
        if is_russian() {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL: не смог создать {}: {e}",
                path.display()
            );
        } else {
            eprintln!(
                "[rust-inquisitor] 💀 FATAL: failed to create {}: {e}",
                path.display()
            );
        }
        return false;
    }
    true
}

fn doctor_report_cargo_config(exe: &str) -> (usize, bool) {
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
                let (label, is_ours) = match key_state(&config, key, exe) {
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
            rustdoc_ours = matches!(key_state(&config, "rustdoc", exe), KeyState::Ours);
            let rustdoc_label = match key_state(&config, "rustdoc", exe) {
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
    (ours_count, rustdoc_ours)
}

fn doctor_report_shim() {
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
}

fn doctor_report_baseline() {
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
}

fn doctor_report_environment() -> ProjectConfig {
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
    project_cfg
}

fn doctor_report_wrapper_verdict(ours_count: usize, rustdoc_ours: bool) {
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
}

/// Report a wrapper-install plan: both-slots-taken is fatal (false),
/// a taken slot and already-configured keys are warnings/notes.
fn report_wrapper_plan(plan: &WrapperInstallPlan) -> bool {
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
    true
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
        && !ensure_dir(parent)
    {
        return false;
    }
    let config = std::fs::read_to_string(&cfg).unwrap_or_default();
    let plan = plan_wrapper_install(&config, exe);
    if !report_wrapper_plan(&plan) {
        return false;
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

fn clear_old_shim_link(link: &Path) -> bool {
    if let Ok(md) = std::fs::symlink_metadata(link) {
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
        if let Err(e) = std::fs::remove_file(link) {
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
    true
}

fn create_shim_link(exe: &str, link: &Path) -> bool {
    match make_shim_link(Path::new(exe), link) {
        Ok(()) => {
            if is_russian() {
                eprintln!("[rust-inquisitor] шим: {} -> {}", link.display(), exe);
            } else {
                eprintln!("[rust-inquisitor] shim: {} -> {}", link.display(), exe);
            }
        }
        Err(e) => {
            // Symlinks need privileges on some platforms (Windows) — copy instead.
            match std::fs::copy(exe, link) {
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
    true
}

#[cfg(not(windows))]
fn add_shim_to_shell_rcs(dir: &Path) -> bool {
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
    if !ensure_dir(&dir) {
        return false;
    }
    let _link = dir.join("cargo");
    let link = dir.join("cargo");
    if !clear_old_shim_link(&link) {
        return false;
    }
    if !create_shim_link(exe, &link) {
        return false;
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
    add_shim_to_shell_rcs(&dir)
}

pub(crate) fn do_uninstall_wrapper(binary: Option<&String>) -> bool {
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
    let needle = binary.map_or("rust-inquisitor", |b| b.as_str());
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
        ok = do_uninstall_wrapper(binary.as_ref()) && ok;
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

    let (ours_count, rustdoc_ours) = doctor_report_cargo_config(&exe);
    doctor_report_shim();
    doctor_report_baseline();
    let project_cfg = doctor_report_environment();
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

    doctor_report_wrapper_verdict(ours_count, rustdoc_ours);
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
fn doctor_wrapper_keys_json(config_text: &str, exe: &str) -> (usize, usize, usize, String) {
    let mut ours = 0usize;
    let mut foreign = 0usize;
    let mut free = 0usize;
    let mut keys_json = String::new();
    for key in WRAPPER_KEYS
        .iter()
        .copied()
        .chain(std::iter::once(RUSTDOC_KEY))
    {
        let (state, value_json) = match key_state(config_text, key, exe) {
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
        let _ = write!(
            keys_json,
            "{{\"key\":\"{key}\",\"state\":\"{state}\",\"value\":{value_json}}}"
        );
    }
    (ours, foreign, free, keys_json)
}

pub(crate) fn doctor_json() -> i32 {
    fn opt_str(v: Option<&String>) -> String {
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
    let (ours, foreign, free, keys_json) = doctor_wrapper_keys_json(&config_text, &exe);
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
    let _ = write!(
        out,
        "{{\"version\":\"{}\",\"binary\":\"{}\",\"language\":\"{}\"",
        env!("CARGO_PKG_VERSION"),
        json_escape(&exe),
        if is_russian() { "ru" } else { "en" }
    );
    let _ = write!(
        out,
        ",\"cargo\":{},\"rustc\":{},\"rustc_version\":{}",
        opt_str(cargo_path.as_ref()),
        opt_str(rustc_path.as_ref()),
        opt_str(rustc_version.as_ref())
    );
    let _ = write!(
        out,
        ",\"wrapper\":{{\"ours\":{ours},\"foreign\":{foreign},\"free\":{free},\"config_dir\":{},\"keys\":[{keys_json}]}}",
        opt_str(config_dir.as_ref())
    );
    let _ = write!(
        out,
        ",\"shim\":{{\"present\":{shim_present},\"dir\":{shim_dir_json}}}"
    );
    let panic_police_on =
        !env_flag("RUST_INQUISITOR_NO_PANIC_POLICE") && project_cfg.panic_police.unwrap_or(true);
    let _ = write!(
        out,
        ",\"strict\":{},\"panic_police\":{},\"github\":{},\"status\":\"{status}\"}}",
        resolve_strict(false, &project_cfg),
        panic_police_on,
        resolve_github(false, &project_cfg)
    );
    println!("{out}");
    0
}

pub(crate) const COMP_BASH: &str = r#"_rust_inquisitor() {
    local cur prev
    cur="${COMP_WORDS[COMP_CWORD]}"
    prev="${COMP_WORDS[COMP_CWORD-1]}"
    local subs="build check clippy test run bench nextest doc fmt install-passive uninstall-passive doctor completions baseline crab kraken fix ratchet map carpet file sniff grep customs autopsy interrogate --allow-warnings --strict --github --sarif --max-seconds --help --version"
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
"#;

pub(crate) const COMP_ZSH: &str = r#"#compdef rust-inquisitor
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
    'carpet:list allow-attribute hiding places'
    'file:audit one file only'
    'sniff:escalate foreign cargo output from stdin'
    'grep:show only the findings you name'
    'customs:duplicate dependency versions'
    'autopsy:fold cascades of identical findings'
    'interrogate:pick each warning group's fate'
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
"#;

pub(crate) const COMP_FISH: &str = r#"complete -c rust-inquisitor -n "__fish_use_subcommand" -f -a "build check clippy test run bench nextest doc install-passive uninstall-passive doctor completions baseline crab kraken fix ratchet map carpet file sniff grep customs autopsy interrogate"
complete -c rust-inquisitor -n "__fish_seen_subcommand_from install-passive uninstall-passive" -l mode -r -f -a "wrapper shim both"
complete -c rust-inquisitor -n "__fish_seen_subcommand_from completions" -f -a "bash zsh fish powershell"
complete -c rust-inquisitor -l allow-warnings -f -d "Do not block on warnings"
complete -c rust-inquisitor -l strict -f -d "Strict audit (all targets, pedantic, force-warn)"
complete -c rust-inquisitor -l github -f -d "GitHub Actions annotations"
complete -c rust-inquisitor -l sarif -f -d "Write SARIF report"
complete -c rust-inquisitor -l max-seconds -r -d "Audit stopwatch limit (seconds)"
complete -c rust-inquisitor -l manifest-path -rF -d "Path to Cargo.toml"
complete -c rust-inquisitor -l binary -rF -d "Path to the rust-inquisitor binary"
"#;

pub(crate) const COMP_POWERSHELL: &str = r#"Register-ArgumentCompleter -CommandName rust-inquisitor -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
    $subs = @('build','check','clippy','test','run','bench','nextest','doc','install-passive','uninstall-passive','doctor','completions','baseline','crab','kraken','fix','ratchet','map','carpet','file','sniff','grep','customs','autopsy','interrogate','--allow-warnings','--strict','--github','--sarif','--max-seconds','--help','--version')
    $subs -like "$wordToComplete*" | ForEach-Object {
        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
    }
}
"#;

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
    let shell = args.first().map_or("", String::as_str);
    if let Some(script) = completion_script(shell) {
        print!("{script}");
        0
    } else {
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
