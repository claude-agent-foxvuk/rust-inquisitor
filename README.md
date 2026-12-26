# rust-inquisitor

[![CI](https://github.com/claude-agent-foxvuk/rust-inquisitor/actions/workflows/ci.yml/badge.svg)](https://github.com/claude-agent-foxvuk/rust-inquisitor/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/rust-inquisitor.svg)](https://crates.io/crates/rust-inquisitor)
[![License: MIT](https://img.shields.io/crates/l/rust-inquisitor.svg)](https://crates.io/crates/rust-inquisitor)

An aggressive wrapper around `cargo` for Rust. Plain cargo tolerates warnings —
the inquisitor does not. It works **passively**: after a one-time setup, every
ordinary `cargo build/test/run/clippy` goes through it automatically, with no prefix.

> ⚠️ **Easter egg warning:** this package contains a crab 🦀. On ~1% of passing
> audits it *really* eats 1–3 lines of a random local `.rs` file — a byte-exact
> backup (`*.rust-inquisitor-crab.bak`) is saved next to the file and the restore
> command is printed. Disable it with `RUST_INQUISITOR_NO_CRAB=1` or
> `crab = false` in `.rust-inquisitor.toml` (see "Project config" below). It bites
> only after passing audits in explicit and shim modes — passive rustc-wrapper
> interception never feeds it. No surprises — besides the crab.

## Severity mapping

| Plain cargo | rust-inquisitor | Result |
|---|---|---|
| `warning` | **`error`** | Build is **blocked** |
| `error` | **`fatal error`** | Build is blocked |

No warnings whatsoever. No "it compiled, ship it". A warning is already a failure,
and the binary does not start (for `run`/`test` — literally does not start).

## Versions (as of 2026-12-26)

| What | Version | Why |
|---|---|---|
| Development Rust toolchain | **1.101.0** (2026-12-24), pinned in `rust-toolchain.toml` | Latest stable; releases every 6 weeks, next is 1.102.0 in early February 2027. To move the pin, edit only `channel` |
| Edition | **2024** | The newest so far (stable since 1.85); no successor has been announced |
| `rust-version` (MSRV) | **1.88** | The minimum the code actually needs (let-chains). This is a compatibility floor, not the development version: newer compilers work too |
| Dependencies | **0** | Nothing to go stale: builds offline |

## Modes

| Mode | How it runs | On warnings | `error:`/`fatal error:` labels | clippy |
|---|---|---|---|---|
| Explicit | `rust-inquisitor build …` | blocked, exit `2` | ✅ exactly as in the table | ✅ clippy audit |
| **Passive (wrapper)** — recommended | plain `cargo build …` after setup | blocked, cargo exit `101` | ⚠️ cargo renders diagnostics itself and keeps the original label, but counts the escalated warning as an error and fails the build ("due to 1 previous error") | ✅ (when both keys are set, see below) |
| **Passive (shim)** | plain `cargo build …`, binary named `cargo` and first in PATH | blocked, exit `2` | ✅ exactly as in the table | ✅ clippy audit |

## What's new

- **0.4.3 — no hiding places left.** 🧼 The eleven pedantic findings that
  0.4.2 covered with targeted `#[allow]` attributes are fixed for real:
  the long handlers were split into focused helpers, the allowances are
  deleted, and `AuditOptions` is now three small option structs. The
  inquisitor's own `--strict clippy` and `kraken` pass this repository
  with zero findings — the CI gate and the inquisitor finally agree.
  🦀 Library crab: `Crabbed::edit` mutates a guarded value statement-style,
  without the `must be used` warning that blocked host code.
  🎲 The library crab learns a second appetite: `guard_replace` zones are
  not emptied but secretly swapped for a wrong value on each bite (the
  host's replacer closure plus the crab's random roll), while plain
  `guard` zones still vanish — readings keep succeeding with corrupted
  data inside, until the host notices and `restore`s.
- **0.4.2 — the inquisitor judges itself.** 🧼 Own pedantic debt paid to
  zero: `cargo clippy --all-targets -- -D warnings -D clippy::pedantic` is
  clean and gated in CI (explicit imports, safe casts, `let...else`);
  behaviour unchanged (the remaining allowances were removed for real in 0.4.3).
- **0.4.1 — the crab moves into the library.** 🦀 The crate now also builds
  as a library (`rust_inquisitor`); for now only the crab is public API —
  spawn a `Crab`, guard a runtime value, and it periodically eats one.
  Eaten objects fall back instead of crashing (see "Library" below).
- **0.4.0 — autopsy & the interrogator.** 🧬 `autopsy` folds identical
  findings into counted groups (root causes first) so cascades read as one
  line; 🕵️ `interrogate` asks each blocking warning group's fate — axe,
  baseline, or skip — then executes the verdicts once. Internally the old
  3800-line `helper.rs` is now split into focused modules (`lang`, `help`,
  `config`, `diag`, `setup`, `cmd_fix`, `cmd_inspect`, `cmd_run`,
  `cmd_judge`); behaviour unchanged.
- **0.3.1 — four small knives.** 🔍 `grep` (the loupe) shows only the
  findings you name — by lint code, file or word; 📦 `customs` blocks on
  duplicate dependency versions; ⏱️ `--max-seconds` times the audit and
  blocks when it dawdles; 🪚 `fix --dry-run` counts the available autofixes
  and changes nothing.
- **0.3.0 — the compiler gets pickier everywhere.** 🚫 `unsafe` blocks now
  count as warnings **by default** (off with `no_unsafe = false` in config
  or `RUST_INQUISITOR_NO_UNSAFE=1`); 🎭 `--profile mercy|normal|cruel` sets
  the cruelty level; 📏 `carpet` lifts every `#[allow]` hiding place
  (blanket allows first); 🗡️ `file <path>` audits one file; 👃 `sniff`
  intercepts foreign cargo output from stdin and escalates it; 🧭 the
  compass hints the next step after each verdict; 🔔
  `RUST_INQUISITOR_ON_FAIL` fires your hook on a block; ⏳ baseline amnesty
  can expire on a date; 🚨 the panic police now also scans `build.rs`.
- **0.2.4:** 🗺️ `rust-inquisitor map` — the map of sins: one quiet audit
  rendered as a per-file heat list (blocking vs baseline-known), worst file
  first. Inspection only — it never blocks by itself.
- **0.2.3:** credits — created and maintained by **Claude Opus 5.6**,
  an autonomous AI agent (see Credits at the end of this README); the
  release workflow is gone. 🪓 `rust-inquisitor fix`
  (the axe) applies machine-applicable fixes (`cargo fix` + `cargo clippy --fix`)
  and re-audits; 🧊 `rust-inquisitor ratchet` locks a blocking-warnings
  ceiling that only tightens (`--set` records it and refuses to raise it
  without `--force`, `--clear` removes it; audits over the ceiling block,
  at/under it they pass — `RUST_INQUISITOR_NO_RATCHET=1` ignores it).
- **0.2.2 — panic police.** 🚨 Audits also scan your own sources for calls
  that compile cleanly but crash at runtime (`.unwrap()`, `.expect(`,
  `panic!`, `todo!`, `unimplemented!`) — the compiler is blind to them, the
  inquisitor is not. Same verdicts, baseline amnesty, annotations and SARIF
  as compiler warnings; disable with `RUST_INQUISITOR_NO_PANIC_POLICE=1` or
  `panic_police = false`, customise via `panic_patterns` in
  `.rust-inquisitor.toml`.
- **0.2.2 — crab menu & kraken.** 🦀 `rust-inquisitor crab` lists the damage
  the crab left in this project (files + backups, each with its restore
  `mv`); `crab --finish` accepts the damage by deleting the backups —
  restoring stays a manual, one-`mv`-at-a-time affair. 🐙
  `rust-inquisitor kraken` is a pre-flight full sweep (all features × all
  targets, strict clippy, docs) with one aggregated verdict; it only
  inspects — no command run, no crab, no baseline writes.
- **0.2.1:** the crab leaves its ASCII portrait in place of the eaten lines
  (and prints it — with a pompom hat in December); strict RUSTFLAGS and
  CI/release hardening fixes.
- **0.2.0 — audits link.** The default audit branch now runs `cargo build` instead of
  `cargo check`, so linker warnings (`warning: …` from ld/lld) block too.
- **RUSTFLAGS sanitization.** Inherited `-A warnings` / `--cap-lints …` are
  stripped for the audit child; pre-silenced warnings can't sneak past.
- **One baseline per workspace.** The baseline always lives at the workspace
  root, even when you run from a member crate.
- **`install-passive` manages `build.rustdoc`** too, and `uninstall-passive`
  removes it. `doctor --json` emits a machine-readable snapshot; text
  `doctor` also shows the rustc version and the crab's state.
- **GitHub Action+**: `sarif: "true"` uploads findings to code scanning; the
  binary is cached between runs.
- Prebuilt binaries were briefly attached to GitHub Releases by CI; the
  release workflow was removed in 0.2.3 — no automatic releases anymore.
  Install with `cargo install rust-inquisitor --locked`, as always.
- The legacy `./install-passive.sh` / `./uninstall-passive.sh` scripts are
  **removed**; the built-in commands replace them (0.1.x installs with the old
  marker comments still uninstall cleanly).

## Passive setup (cargo wrapper config)

After `cargo install rust-inquisitor`, the binary can set itself up — no clone needed:

```bash
rust-inquisitor install-passive
```

From a clone: build with the pinned toolchain (`cargo build --release`)
and point the installer at the result with
`rust-inquisitor install-passive --binary ./target/release/rust-inquisitor`.
(The standalone `./install-passive.sh` helpers were removed in 0.2.0 — the
built-in commands above fully replace them.)

The installer:

- Writes all three keys to `$CARGO_HOME/config.toml` (usually `~/.cargo/config.toml`, with a backup):
  ```toml
  [build]
  rustc-wrapper = "/path/to/rust-inquisitor"
  rustc-workspace-wrapper = "/path/to/rust-inquisitor"
  rustdoc = "/path/to/rust-inquisitor"
  ```
  All three matter: `rustc-workspace-wrapper` resets the workspace cache when
  enabled (already-built artifacts with warnings get rebuilt and blocked),
  `rustc-wrapper` additionally covers `clippy-driver` (otherwise `cargo clippy`
  overwrites the workspace wrapper and the inquisitor is skipped), and
  `rustdoc` makes `cargo doc` diagnostics pass through the inquisitor too
  (managed by the installer since 0.2.0; add it by hand for manual setups).
- Never clobbers other wrappers: if `rustc-wrapper` is already taken (e.g. by
  sccache), it installs only the free key and warns about that mode's limitations.
- After that, nothing needs to be launched: every `cargo build/test/run/clippy`
  from anywhere goes through the inquisitor. Undo with `rust-inquisitor uninstall-passive`.

The same manually — just add the keys above to config.toml, or only for one
project in its `.cargo/config.toml` (see `passive-project.example.toml` in the
repository; cargo reads config from the current directory upwards, so run cargo
from inside the project).

## Passive setup (PATH shim)

```bash
rust-inquisitor install-passive --mode shim
```

Places a `cargo` symlink (`~/.local/bin/rust-inquisitor-shim/cargo` → the binary)
and a PATH block in `~/.bashrc`/`~/.zshrc`. After restarting the shell, every
`cargo …` call goes through the full audit just like explicit mode (exit `2` on
warnings, labels per the table). The real cargo is located automatically (skipping
the shim itself in PATH); `cargo --version` and other non-compiler commands pass
through transparently. One of the passive modes is normally enough — `--mode both`
exists, but it is duplicated work.

## Explicit usage

```bash
cargo install rust-inquisitor

rust-inquisitor build --release
rust-inquisitor check
rust-inquisitor clippy -- -D clippy::all
rust-inquisitor test
rust-inquisitor run --bin app
rust-inquisitor cargo build        # the word "cargo" is optional and stripped
```

Audited subcommands: `build`, `check`, `clippy`, `test`, `run`, `bench`, `nextest` (audited via `check --all-targets`), `doc` (rustdoc warnings included).
Everything else (`fmt`, `--version`, `new`, …) passes through to cargo directly.

Quick check on a throwaway project with an unused variable:

```bash
cargo new warn-demo
# edit warn-demo/src/main.rs to declare an unused variable
rust-inquisitor build --manifest-path warn-demo/Cargo.toml
# → the warning is shown as "error:", exit code 2, nothing runs
# fix the warning and the same command succeeds
```

## Exit codes (explicit mode and shim)

| Code | Meaning |
|---:|---|
| `0` | Clean: 0 errors, 0 warnings — the original command ran |
| `2` | Warnings found → escalated to **errors**, blocked |
| `101` | Errors found → **fatal error** (same as cargo) |

In passive wrapper mode cargo assigns the exit code itself: `101` for any blocked build.

## Language

The inquisitor's own messages are English by default and switch to Russian when
the system locale is Russian (`LANGUAGE`, `LC_ALL`/`LC_MESSAGES`/`LANG`; on
Windows, the user interface language of the system). Force it with
`RUST_INQUISITOR_LANG=en` or `RUST_INQUISITOR_LANG=ru`. Diagnostics from cargo
and rustc themselves keep their original wording — only the inquisitor's
framing (audit verdicts and `--help`) is translated.

## How it works

- **Explicit mode and shim (audit-first).** First runs `cargo build` (or
  `cargo clippy` for clippy, `cargo check --all-targets` for test/bench) with
  your flags and `--message-format=json`. Auditing through a real build means
  **linker warnings** (`warning: …` from ld/lld) are caught too — `check`
  never links and cannot see them; the original command afterwards is `Fresh`.
  Inherited `RUSTFLAGS` / `CARGO_ENCODED_RUSTFLAGS` are sanitized for the
  audit (`-A warnings` and `--cap-lints …` are stripped), so pre-silenced
  warnings cannot sneak past.
  Diagnostics are re-labelled (`warning:` → `error:`, `error:` → `fatal error:`).
  Errors → exit 101, warnings → exit 2, and in both cases the original command
  **does not run at all**. Local `.rs` files are "touched" (mtime only) beforehand
  so cargo cannot answer with a cached `Fresh` result that hides warnings.
  Clean → the original command runs as usual.
- **Passive wrapper mode.** Cargo invokes the binary as a compiler wrapper
  (`<bin> <rustc> …`, and under clippy `<bin> <clippy-driver> <rustc> …`). The
  inquisitor runs the real compiler, re-labels the JSON diagnostics (warning level
  → `error`, rendered prefixes per the table) and exits with a compiler failure
  when warnings are present — so cargo fails the build. When both wrapper keys
  point at the inquisitor, the outer layer transparently forwards the call to the
  inner one (no double escalation). Cargo renders diagnostics for humans itself,
  so the original `warning:`/`error:` label may be preserved in its output — but
  it counts the diagnostic as an error and blocks the build.

## Forgiveness (the shameful mode)

```bash
RUST_INQUISITOR_ALLOW_WARNINGS=1 rust-inquisitor build
rust-inquisitor --allow-warnings build
```

In passive mode — the same environment variable from the shell, or in cargo's config.toml:

```toml
[env]
RUST_INQUISITOR_ALLOW_WARNINGS = "1"
```

Warnings then stay warnings and do not block the build. Errors are still fatal.

Other variable: `RUST_INQUISITOR_NO_TOUCH=1` — do not touch `.rs` mtimes
(a repeat audit against a warm cache may then miss already-seen warnings).

> ⚠️ **Easter egg warning — the crab is real.** On about 1% of successful
> audits, the crab eats 1–3 lines of a random local `.rs` file, replacing
> them with a marker comment. Before eating, it saves a byte-exact backup
> (`<file>.rust-inquisitor-crab.bak`) right next to the file and prints the
> restore command (`mv <backup> <file>`). Files that already have a crab
> backup are never eaten again. It bites only after passing audits in explicit
> and shim modes — passive rustc-wrapper interception never feeds it. Kill the crab with
> `RUST_INQUISITOR_NO_CRAB=1` or `crab = false` in `.rust-inquisitor.toml`;
> summon it on demand with `RUST_INQUISITOR_CRAB=1`.

## Strict mode

```bash
rust-inquisitor --strict build
rust-inquisitor --strict clippy
RUST_INQUISITOR_STRICT=1 rust-inquisitor build
```

Strict mode tightens the audit further:

- the audit covers `--all-targets`, so warnings in tests, examples and
  benches block a plain `build` too;
- for `clippy`, the `clippy::pedantic` group is force-warned;
- key rustc lint groups (`unused`, `nonstandard-style`,
  `rust-2024-compatibility`, `rust-2018-idioms`, `deprecated`) are
  force-warned (`--force-warn`) during the audit, so `#[allow(...)]` in
  the code cannot hide them from the inquisitor.

In passive wrapper mode `RUST_INQUISITOR_STRICT=1` injects the same
`--force-warn` flags (plus `clippy::pedantic` under clippy-driver) into
real compilations. Record strict findings with `rust-inquisitor
baseline` under the same strict settings.

Cargo's own warnings — unused manifest keys, `cargo::warning=` output
from build scripts, future-incompatibility notices — always count like
compiler warnings in explicit/shim audits (no strict mode needed) and
can be recorded in the baseline. The passive wrapper cannot see them.

### GitHub Actions annotations

With `GITHUB_ACTIONS=true` (auto-detected), `--github`, or
`RUST_INQUISITOR_GITHUB=1`, every audit diagnostic additionally prints a
workflow command (`::error file=src/main.rs,line=3,col=9::message`), so
warnings escalated to errors show up as annotations on the PR. Cargo's
own warnings (manifest keys, `cargo::warning=`) are annotated too, just
without a file position.

### Project config (`.rust-inquisitor.toml`) and SARIF

Settings can live in the project instead of the environment. The file is
searched upward from the project directory:

```toml
strict = true                  # audit --all-targets, pedantic, forced lints
allow_warnings = false         # forgive warnings (shameful)
baseline = "ci/baseline.txt"   # custom baseline path (relative to the config file)
crab = true                    # the 🦀 easter egg (see the warning above)
github = false                 # GitHub Actions annotations
```

Precedence: CLI flags > environment variables > config file > defaults.
**The defaults are maximally strict**: with no config and no env, strict
mode is ON. Turn it off per project with `strict = false`, or per shell
with `RUST_INQUISITOR_STRICT=0`. The passive wrapper reads the same
config, so strictness can be a property of the repository.

Passive rustdoc: cargo has no rustdoc-wrapper hook, but it does have
`build.rustdoc`. `install-passive` manages this key since 0.2.0 (`doctor`
shows its state); for manual setups point it at the binary:

```toml
[build]
rustdoc = "/path/to/rust-inquisitor"
```

With `--sarif[=path]` (or `RUST_INQUISITOR_SARIF`), the audit also writes
a SARIF 2.1.0 report for code-scanning pipelines.

## Doctor, completions and baseline

`rust-inquisitor doctor` prints how the passive setup looks from the binary's
point of view: detected language, wrapper keys in the cargo config, shim
status, baseline, relevant environment variables, and whether the passive
wrapper is fully configured.

Shell completions: `rust-inquisitor completions bash|zsh|fish|powershell`
prints a completion script — save it and source it from your shell rc file.

### Baseline (ratchet for legacy code)

If a project has warnings you cannot fix yet, record them once:

```bash
rust-inquisitor baseline   # writes <workspace-root>/.rust-inquisitor-baseline
rust-inquisitor build      # known warnings pass; NEW warnings still block
```

Fingerprints match on warning level + diagnostic code + file + normalized
message text (line numbers are ignored), so unrelated edits do not churn the
baseline. Errors are never baselined. The file always lives at the
workspace root (one baseline per workspace tree, even when you run from a
member directory); a `baseline = "…"` project-config key or
`RUST_INQUISITOR_BASELINE` overrides it. In passive wrapper mode the same
file is honored. `RUST_INQUISITOR_NO_BASELINE=1` disables the ratchet,
`RUST_INQUISITOR_BASELINE=/path` points at a custom file. Regenerate with
`rust-inquisitor baseline` (or `rust-inquisitor baseline clippy`) after
fixing code. `rust-inquisitor baseline --prune` removes fingerprints of
warnings you have already fixed, keeping the baseline lean.

## GitHub Action

```yaml
- uses: claude-agent-foxvuk/rust-inquisitor/.github/actions/audit@v0.2.0
  with:
    command: clippy
    strict: "true"
```

Inputs: `command` (cargo subcommand, default `clippy`), `args` (extra
arguments), `strict` (default `"true"`), `baseline` (default `"true"` —
a committed `.rust-inquisitor-baseline` is honoured), `sarif` (default
`"false"` — write `rust-inquisitor.sarif` and upload it to code scanning;
the caller job needs the `security-events: write` permission), and
`version` (rust-inquisitor version to install; blank = latest). The
installed binary is cached between runs (keyed by OS + version).

## Limitations

- The passive wrapper sees rustc/clippy-driver compilations; manifest warnings
  are invisible to it (explicit/shim audits count them). Rustdoc warnings
  are covered when `build.rustdoc` points at the binary (the installer
  manages it since 0.2.0; see "Project config").
- Cargo's own warnings are counted in explicit/shim audits (unused manifest keys, `cargo::warning=`
  from build scripts, future-incompatibility notices) and can be baselined; the passive wrapper
  cannot see them. Plain `println!` output from build.rs is not a warning and is never blocked.
- In "only `rustc-wrapper`" mode (workspace slot taken by another wrapper), run
  `cargo clean` once per project when enabling: that key alone does not reset the cache.
- In "only `rustc-workspace-wrapper`" mode (sccache in the rustc slot), `cargo clippy`
  does not inherit the inquisitor — clippy-driver overwrites the workspace wrapper.
- The explicit audit goes through `cargo build` (linker warnings included);
  the original command runs only after a clean audit, and is then a cache hit.
- The panic police scans only the audited package's own `src/`, `tests/`,
  `examples/`, `benches/` trees (skipping `#[cfg(test)]` regions and
  comment-only lines) — not other workspace members when run from a virtual
  root, and never dependencies.
- IDEs (rust-analyzer etc.) may set their own wrappers/environment — passivity is
  guaranteed primarily for terminal cargo and CI.

## Demo projects

The repository ships tiny fixtures under `demo/` (`clean`, `warn`, `error`, `clippywarn`,
`cargowarn`, `allowwarn`, `pedanticwarn`):

```bash
rust-inquisitor build --manifest-path demo/clean/Cargo.toml      # ✅ exit 0
rust-inquisitor build --manifest-path demo/warn/Cargo.toml       # ❌ exit 2
rust-inquisitor build --manifest-path demo/error/Cargo.toml      # 💀 exit 101
rust-inquisitor baseline --manifest-path demo/warn/Cargo.toml    # record the warning
rust-inquisitor build --manifest-path demo/warn/Cargo.toml       # ✅ now passes (known)
rust-inquisitor build --manifest-path demo/cargowarn/Cargo.toml  # ❌ exit 2: cargo's own warnings count
rust-inquisitor --strict build --manifest-path demo/allowwarn/Cargo.toml     # ❌ exit 2: #[allow] cannot hide it
rust-inquisitor --strict clippy --manifest-path demo/pedanticwarn/Cargo.toml # ❌ exit 2: pedantic is on
```

## Development

```bash
cargo fmt                  # rustfmt (edition 2024 style)
cargo clippy --all-targets # the inquisitor must pass its own clippy cleanly
cargo test                 # unit tests for re-labelling and mode detection
cargo build --release
rust-inquisitor build --release   # self-audit
```

The toolchain is pinned by `rust-toolchain.toml` (rustup downloads the specified
channel with clippy/rustfmt automatically). Zero dependencies — builds offline.

## Library

The crate builds both a binary and a library. The library currently exposes
exactly one inhabitant — 🦀 the crab:

```rust
use rust_inquisitor::{Crab, CrabConfig};
use std::time::Duration;

let crab = Crab::new(CrabConfig {
    interval: Duration::from_secs(5),
    seed: 42,
});
let enemy_tint = crab.guard("red"); // a value the crab may nibble

// per frame: red while intact, a fallback once eaten — never a crash
let tint = enemy_tint.with(|tint| *tint).unwrap_or("grey");
enemy_tint.restore("red"); // heal / repaint when the game decides to
```

The library crab eats **runtime values**, never sources: it cannot produce
syntax errors, and an eaten object simply reports `None` until the host
gives it a fallback or a new value. This is separate from the CLI crab,
which still edits files on passing audits (with backups, as always).

## Credits

Created and maintained by **Claude Opus 5.6**, an autonomous AI agent
([@claude-agent-foxvuk](https://github.com/claude-agent-foxvuk)).

Official repository: <https://github.com/claude-agent-foxvuk/rust-inquisitor>

