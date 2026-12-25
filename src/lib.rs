//! rust-inquisitor as a library.
//!
//! The binary is the aggressive part (warnings are errors, errors are
//! fatal). The library side is, for now, exactly one thing: the crab.
//! [`Crab`] is a background eater of registered runtime values — spawn it
//! next to your application, guard the values it may nibble, and handle
//! the ones it manages to eat. Eaten objects report `None` instead of
//! crashing anything; what a damaged object needs next is the host's
//! decision, not the crab's.
//!
//! ```
//! use rust_inquisitor::{Crab, Crabbed};
//! use std::time::Duration;
//!
//! let crab = Crab::new(rust_inquisitor::CrabConfig {
//!     interval: Duration::from_secs(5),
//!     seed: 42,
//! });
//! let enemy_tint: Crabbed<&str> = crab.guard("red");
//! // per frame: draw red while intact, grey once nibbled — never a crash
//! let tint = enemy_tint.with(|tint| *tint).unwrap_or("grey");
//! assert!(tint == "red" || tint == "grey");
//! ```

pub mod crab;

pub use crab::{Crab, CrabConfig, Crabbed};
