//! Project configuration (`.rust-inquisitor.toml`), baseline/ratchet file
//! plumbing, workspace/manifest resolution, and baseline expiry dates.
//! Precedence everywhere: CLI flag > env > config > defaults.

use std::env;
use std::path::{Path, PathBuf};

use crate::lang::{env_flag, pick};

#[derive(Default)]
pub(crate) struct ProjectConfig {
    pub(crate) strict: Option<bool>,
    pub(crate) allow_warnings: Option<bool>,
    pub(crate) baseline: Option<PathBuf>,
    pub(crate) crab: Option<bool>,
    pub(crate) github: Option<bool>,
    pub(crate) panic_police: Option<bool>,
    pub(crate) panic_patterns: Option<Vec<String>>,
    pub(crate) no_unsafe: Option<bool>,
}

pub(crate) fn parse_config_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub(crate) fn env_bool_opt(name: &str) -> Option<bool> {
    env::var(name).ok().and_then(|v| parse_config_bool(&v))
}

pub(crate) fn find_project_config(start: &Path) -> Option<PathBuf> {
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

pub(crate) fn parse_project_config_text(text: &str, base_dir: &Path) -> ProjectConfig {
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
            "panic_police" | "panic-police" => cfg.panic_police = parse_config_bool(value),
            "no_unsafe" | "no-unsafe" => cfg.no_unsafe = parse_config_bool(value),
            "panic_patterns" | "panic-patterns" => {
                cfg.panic_patterns = Some(
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect(),
                );
            }
            "baseline" if !value.is_empty() => {
                let p = PathBuf::from(value);
                cfg.baseline = Some(if p.is_absolute() { p } else { base_dir.join(p) });
            }
            _ => {}
        }
    }
    cfg
}

pub(crate) fn load_project_config(start: &Path) -> (Option<PathBuf>, ProjectConfig) {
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
/// explicitly turns it off (`strict = false` or `RUST_INQUISITOR_STRICT=0`).
pub(crate) fn strict_from(cli_override: bool, env: Option<bool>, cfg: &ProjectConfig) -> bool {
    if cli_override {
        return true;
    }
    if let Some(v) = env {
        return v;
    }
    cfg.strict.unwrap_or(true)
}

pub(crate) fn resolve_strict(cli_override: bool, cfg: &ProjectConfig) -> bool {
    strict_from(cli_override, env_bool_opt("RUST_INQUISITOR_STRICT"), cfg)
}

pub(crate) fn resolve_allow_warnings(cli_or_env: bool, cfg: &ProjectConfig) -> bool {
    cli_or_env || cfg.allow_warnings.unwrap_or(false)
}

pub(crate) fn resolve_github(cli_override: bool, cfg: &ProjectConfig) -> bool {
    cli_override
        || env_flag("RUST_INQUISITOR_GITHUB")
        || cfg.github.unwrap_or(false)
        || env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true")
}

pub(crate) fn load_baseline(path: &Path) -> Option<std::collections::HashSet<String>> {
    if baseline_expired(path) {
        eprintln!(
            "{}",
            pick(
                "[rust-inquisitor] ⏳ baseline amnesty expired — known warnings are no longer forgiven. Re-record with `rust-inquisitor baseline` if still intended.",
                "[rust-inquisitor] ⏳ срок амнистии baseline истёк — известные предупреждения больше не прощаются. Перезапиши `rust-inquisitor baseline`, если так задумано.",
            )
        );
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    Some(
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect(),
    )
}

pub(crate) fn baseline_path_for(manifest_dir: &Path) -> PathBuf {
    if let Some(v) = env::var_os("RUST_INQUISITOR_BASELINE").filter(|v| !v.is_empty()) {
        return PathBuf::from(v);
    }
    let (_, cfg) = load_project_config(manifest_dir);
    cfg.baseline.unwrap_or_else(|| {
        // One baseline per workspace tree: always at the workspace root.
        find_workspace_root(manifest_dir).join(".rust-inquisitor-baseline")
    })
}

/// Ratchet ceiling file: next to the baseline (same workspace root).
pub(crate) fn ratchet_path_for(manifest_dir: &Path) -> PathBuf {
    if let Some(v) = env::var_os("RUST_INQUISITOR_RATCHET").filter(|v| !v.is_empty()) {
        return PathBuf::from(v);
    }
    find_workspace_root(manifest_dir).join(".rust-inquisitor-ratchet")
}

/// Parse a ratchet file body: just the ceiling number.
pub(crate) fn parse_ratchet(content: &str) -> Option<usize> {
    content.trim().parse::<usize>().ok()
}

pub(crate) fn load_ratchet(path: &Path) -> Option<usize> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_ratchet(&text)
}

/// The `--manifest-path` pieces of `rest`, ready to forward verbatim to
/// every sub-phase (both `--manifest-path P` and `--manifest-path=P`).
#[must_use]
pub(crate) fn forward_manifest_path_args(rest: &[String]) -> Vec<String> {
    let mut forward: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < rest.len() {
        if rest[i] == "--manifest-path" && i + 1 < rest.len() {
            forward.push(rest[i].clone());
            forward.push(rest[i + 1].clone());
            i += 2;
            continue;
        }
        if rest[i].starts_with("--manifest-path=") {
            forward.push(rest[i].clone());
        }
        i += 1;
    }
    forward
}

/// Workspace root for `start` (the manifest directory in use): the nearest
/// ancestor whose `Cargo.toml` declares a `[workspace]` table, else `start`
/// itself. The baseline always lives at the root so member-directory runs
/// and root runs share one file.
pub(crate) fn find_workspace_root(start: &Path) -> PathBuf {
    let mut dir = Some(start);
    while let Some(d) = dir {
        if let Ok(text) = std::fs::read_to_string(d.join("Cargo.toml"))
            && text.lines().any(|l| l.trim().starts_with("[workspace]"))
        {
            return d.to_path_buf();
        }
        dir = d.parent();
    }
    start.to_path_buf()
}

pub(crate) fn find_manifest_dir(args: &[String]) -> PathBuf {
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

// ---------- built-in passive installer ----------

/// Value of one assignment `key = ...` (plain or dotted `build.key`) on a line.
pub(crate) fn assignment_value(line: &str, key: &str) -> Option<String> {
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

/// Parse a `YYYY-MM-DD` date.
pub(crate) fn parse_ymd(s: &str) -> Option<(i32, u32, u32)> {
    let mut parts = s.trim().split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, d))
}

/// True when `today` is strictly past `expires` (amnesty dies after its date).
pub(crate) fn ymd_expired(expires: (i32, u32, u32), today: (i32, u32, u32)) -> bool {
    today > expires
}

/// Civil date (y, m, d) from days since 1970-01-01 (Hinnant's algorithm).
pub(crate) fn civil_from_days(z_in: i64) -> (i32, u32, u32) {
    let z = z_in + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(0);
    let m = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(0);
    let year = if m <= 2 { y + 1 } else { y };
    (i32::try_from(year).unwrap_or(0), m, d)
}

pub(crate) fn today_ymd() -> (i32, u32, u32) {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| {
            i64::try_from(d.as_secs() / 86_400).unwrap_or(i64::MAX)
        });
    civil_from_days(days)
}

/// Baseline amnesty expiry: env `RUST_INQUISITOR_BASELINE_EXPIRES=YYYY-MM-DD`
/// wins, else the sidecar `<baseline>.expires` file holding the date.
pub(crate) fn baseline_expired(path: &Path) -> bool {
    let raw = env::var("RUST_INQUISITOR_BASELINE_EXPIRES")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| std::fs::read_to_string(format!("{}.expires", path.display())).ok());
    let Some(raw) = raw else {
        return false;
    };
    let Some(expires) = parse_ymd(&raw) else {
        return false;
    };
    ymd_expired(expires, today_ymd())
}
