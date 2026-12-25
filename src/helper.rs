//! Helper hub: the friendly machinery around the aggressive core, split by
//! topic into modules (this file only re-exports them, so existing
//! `use helper::*` imports keep working):
//!
//! - `lang` — interface language + env flags
//! - `help` — the `--help` texts
//! - `config` — project config, baseline/ratchet plumbing, dates
//! - `diag` — JSON/diagnostic helpers, fingerprints
//! - `setup` — passive installer/uninstaller, `doctor`, completions
//! - `cmd_fix` — 🪓 `fix` (the axe)
//! - `cmd_inspect` — 🗺️ `map`, 📏 `carpet`, 🗡️ `file`, 🔍 `grep`, 📦 `customs`
//! - `cmd_run` — 🦀 `crab`, 🐙 `kraken`, 🧊 `ratchet`, `baseline`, 👃 `sniff`,
//!   🧭 compass + 🔔 siren
//! - `cmd_judge` — 🧬 `autopsy`, 🕵️ `interrogate`
//!
//! The aggressive core itself lives in [`crate::destroyer`].

pub(crate) use crate::cmd_fix::*;
pub(crate) use crate::cmd_inspect::*;
pub(crate) use crate::cmd_judge::*;
pub(crate) use crate::cmd_run::*;
pub(crate) use crate::config::*;
pub(crate) use crate::diag::*;
pub(crate) use crate::help::*;
pub(crate) use crate::lang::*;
pub(crate) use crate::setup::*;
