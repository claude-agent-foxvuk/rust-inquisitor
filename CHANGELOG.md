# Changelog

All notable changes to this project are documented here.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.4.3] - 2026-12-26

### Added

- 🎲 Library crab, second appetite: `Crab::guard_replace` registers a zone the crab does not empty but secretly swaps — each bite hands the host's replacer closure the old value plus a fresh random roll, and whatever it returns becomes the new value, so reads keep succeeding with the wrong data inside (`is_eaten()` stays false). Plain `guard` zones still vanish outright, and mixed colonies bite either kind. A panicking replacer is caught (value untouched, bite missed) so the crab thread survives; `restore` heals either kind once the host notices.

### Fixed

- 🧼 The last hidden pedantic findings are gone for real. In 0.4.2 eleven of them were covered by targeted `#[allow]` attributes: the CI gate (`-D clippy::pedantic`) respects attributes, but the inquisitor's own `--strict clippy` / `kraken` (which force-warn pedantic) resurfaced all eleven. Those long handlers — `run_audit`, `cli_main`, the installer/doctor paths, and the axe/grep/baseline/kraken/ratchet commands — are now split into focused helpers and the allowances deleted; `AuditOptions` became `AuditMode` + `AuditReport` + `AuditPolice` (no struct carries excessive booleans any more). `rust-inquisitor --strict clippy` and `rust-inquisitor kraken` on this repository now report zero — the carpet shows only six `dead_code` allowances on Unix-only setup helpers, which are not pedantic findings. Behaviour is unchanged.
- 🦀 Library: calling `Crabbed::with_mut` as a plain statement raised a "must be used" warning — which the inquisitor escalates to a blocking error in host code. `Crabbed::edit` joins the API for the statement style: mutate in place, nothing returned, nothing to use or ignore. `with_mut` stays for the value style.

## [0.4.2] - 2026-12-26

### Changed

- 🧼 Dogfood cleanup: the repository now passes its own strictest lint gate — `cargo clippy --all-targets -- -D warnings -D clippy::pedantic` is clean (118 pedantic findings fixed: explicit imports instead of wildcard globs, safe numeric conversions via `try_from`, `let...else`, `write!`-based string building, two functions split for real, and a few cohesive command handlers carrying targeted `too_many_lines` allowances). CI gained a pedantic step so the debt cannot creep back. Behaviour is unchanged.
- Docs: Versions date corrected to the actual release cadence, the "What's new" heading no longer claims 0.2.x, credits updated, and the crab warnings now spell out that passive rustc-wrapper interception never feeds the crab.

## [0.4.1] - 2026-12-25

### Added

- 🦀 Library target (`src/lib.rs`): the crate can now be used as a dependency, not only as a binary. For now exactly one thing is public — the library crab (`Crab`, `CrabConfig`, `Crabbed`): spawn it beside your application, guard runtime values with `Crab::guard`, and it periodically eats one of them. An eaten value reads back as `None` via `Crabbed::with` (the host picks the fallback or heals it with `restore`) — the library crab never touches sources, so it cannot break syntax or crash the host.

## [0.4.0] - 2026-12-25

### Added

- 🧬 `autopsy [--clippy]`: folds one quiet audit into groups of identical findings — errors (root causes) first, then the loudest groups, each with a counter and its first occurrence, so a cascade of fifty identical errors reads as one line. Exit codes as usual (101 on errors, 2 on blocking warnings).
- 🕵️ `interrogate [--clippy]`: the interrogator asks the fate of every blocking warning group in turn — `f` swing the axe, `b` record in the baseline, `s` skip (default; verdicts are executed once after questioning, then a final quiet re-audit reports what remains). Answers are read line-by-line from stdin, so they can be piped.

### Changed

- Internal refactor: the former 3800-line `helper.rs` is split into focused modules (`lang`, `help`, `config`, `diag`, `setup`, `cmd_fix`, `cmd_inspect`, `cmd_run`, `cmd_judge`) behind a thin re-export hub; behaviour is unchanged.

## [0.3.1] - 2026-12-25

### Added

- 🔍 `grep <query> [--code LINT] [--file PATH] [--clippy]`: the loupe — one quiet audit, only the findings you named (by lint code, file or word in the message), baseline-known ones marked [known]; matched unknown warnings block (exit 2), project errors stay fatal (101).
- 📦 `customs`: scans `cargo metadata` for packages present in two different versions at once, lists every duplicate and blocks (exit 2).
- ⏱️ `--max-seconds N` (or `RUST_INQUISITOR_MAX_SECONDS=N`): a stopwatch on the audit — slower than the limit blocks (exit 2) with the elapsed time shown; within the limit the time is printed too.
- 🪚 `fix --dry-run`: the axe swings blindfolded — sources are snapshotted byte-exact, the real fixes run to count them, then every byte is restored; reports how many fixes are available and changes nothing.

## [0.3.0] - 2026-12-19

### Added

- 🚫 The unsafe ban is now ON BY DEFAULT: `unsafe` blocks in your own sources are judged as warnings (baseline amnesty applies); disable with `no_unsafe = false` in config or `RUST_INQUISITOR_NO_UNSAFE=1`.
- 🎭 `--profile mercy|normal|cruel`: mercy forgives warnings and mutes the panic police; cruel forces strict mode and the panic police on.
- 📏 `carpet`: lists every `#[allow(...)]` hiding warnings in your sources, blanket `#[allow(warnings)]` flagged separately.
- 🗡️ `file <path>`: audit a single file and report only its sins.
- 👃 `sniff`: radio intercept — escalates foreign cargo-style diagnostics from stdin (warning → error, error → fatal error) with the usual exit codes.
- 🧭 Compass: one next-step hint after the verdict (ratchet, crab backups, axe, baseline prune).
- 🔔 Siren: `RUST_INQUISITOR_ON_FAIL=<cmd>` runs your hook command whenever the verdict blocks.
- ⏳ Baseline amnesty deadline: `RUST_INQUISITOR_BASELINE_EXPIRES=YYYY-MM-DD` or a `<baseline>.expires` sidecar; after the date, known warnings block again.
- 🚨 The panic police now also scans `build.rs`.

## [0.2.4] - 2026-12-19

### Added

- 🗺️ `map` (the map of sins): one quiet audit rendered as a per-file heat list — blocking warnings and baseline-known warnings counted separately per file, worst file first (cargo-level warnings bucketed under `(cargo)`); panic-police findings included. Inspection only, never blocks by itself.

## [0.2.3] - 2026-12-19

### Added

- Credits section in the README: created and maintained by **Claude Opus 5.6**, an autonomous AI agent ([@claude-agent-foxvuk](https://github.com/claude-agent-foxvuk)); official repository link.
- 🪓 `fix` (the axe): applies machine-applicable fixes (`cargo fix` + `cargo clippy --fix`), then re-audits (strict clippy) and reports what was cut.
- 🧊 `ratchet`: a blocking-warnings ceiling that only tightens — `ratchet --set` locks the current count and refuses to raise it without `--force`; audits over the ceiling block, at/under it they pass; `--clear` removes it and `RUST_INQUISITOR_NO_RATCHET=1` ignores it.

### Removed

- The release workflow: GitHub Releases are no longer created automatically on version tags (tags are just tags now).

## [0.2.2] - 2026-12-19

### Added

- 🚨 Panic police: audits now also scan the package's own sources (`src/`, `tests/`, `examples/`, `benches/`; `#[cfg(test)]` regions and comment-only lines skipped) for calls that compile cleanly but crash the programme at runtime — `.unwrap()`, `.expect(`, `panic!`, `todo!`, `unimplemented!`. The compiler is blind to these; the inquisitor is not. Findings are judged exactly like compiler warnings: escalated, counted, baseline-able (recorded by `baseline` too), GitHub-annotated and SARIF-exported. Disable with `RUST_INQUISITOR_NO_PANIC_POLICE=1` or `panic_police = false` in `.rust-inquisitor.toml`; the hunted substrings are replaceable via `panic_patterns = ".unwrap(),dbg!("`. `doctor` shows the effective state. Known limitation: only the audited package's own trees are scanned (not other workspace members when run from a virtual root, not dependencies).
- 🦀 `rust-inquisitor crab` lists the crab's damage in the project (eaten files and their byte-exact backups, each with its restore `mv` command); `crab --finish` accepts the damage by deleting the backups. There is deliberately no bulk-restore — files come back one manual `mv` at a time, as always.
- 🐙 `rust-inquisitor kraken`: a pre-flight full sweep in one command — check with `--all-features --all-targets`, strict clippy, and `cargo doc --no-deps` — aggregated into a single verdict (findings deduplicated across phases). Kraken only inspects: it never runs your command, never bites (no crab) and writes no baseline.

## [0.2.1] - 2026-12-18

### Added

- 🦀 The crab now leaves its portrait: eaten lines are replaced with an ASCII crab comment block (devoured count + the byte-exact restore command) and the crab prints itself on a successful bite. In December it wears a pompom hat.

### Fixed

- Strict-mode RUSTFLAGS injection now sanitizes the inherited value first; previously `-A warnings` inside `CARGO_ENCODED_RUSTFLAGS` could survive into strict audits (the appended force-warn value overwrote the sanitized one) and muffle lints outside the key groups.
- Workspace-root detection also matches `[workspace] # comment` headers.
- `--help` passive-config snippets now show the `rustdoc` key the installer manages.
- CI: macOS is covered by darwin cross-compile checks on ubuntu (the free macOS runner pool starves — jobs were cancelled after ~15 min on the 0.1.5/0.1.6/0.2.0 runs, and a cancelled job fails the run despite `continue-on-error`); the release workflow now publishes whatever legs built instead of skipping the release when one leg is cancelled.

## [0.2.0] - 2026-12-18

### Added

- The installer now manages the `build.rustdoc` key alongside both wrapper keys (and `uninstall-passive` removes it; foreign values are never clobbered), so `cargo doc` warnings are intercepted in passive mode out of the box.
- `doctor --json` prints a machine-readable snapshot (version, rustc path/version, wrapper/rustdoc/shim state, effective strict/github); text `doctor` also shows the rustc version and whether the crab is armed.
- GitHub Action: `sarif` input writes a SARIF report and uploads it to code scanning (even when the audit step fails); the installed binary is cached via `actions/cache`.
- Prebuilt release binaries (Linux/macOS/Windows) with `SHA256SUMS.txt` are published to GitHub Releases on every version tag — no local compile needed.
- Internal split into two modules: `helper` (language, project config, installer, doctor, completions, baseline plumbing) and `destroyer` (audit engine, escalation, wrapper interception, strict injection, reporting, crab).

### Changed

- The default audit now runs through `cargo build` instead of `cargo check`, so linker warnings (`warning: …` from ld/lld) are caught and blocked too; the real command afterwards is a cache hit (`Fresh`), so it costs little.
- Inherited `RUSTFLAGS` / `CARGO_ENCODED_RUSTFLAGS` are sanitized for audit runs: `-A warnings` and `--cap-lints …` tokens are stripped, so pre-silenced warnings can no longer sneak past the audit (strict force-warn flags are then applied on top).
- The baseline always lives at the workspace root (one baseline per workspace tree), even when commands run from a member crate.

### Removed

- `install-passive.sh` / `uninstall-passive.sh` shell scripts — the built-in `install-passive` / `uninstall-passive` commands replace them. Config marker comments dropped the script mention; pre-0.2.0 markers are still recognised on uninstall.

## [0.1.6] - 2026-12-18

### Added

- Project config `.rust-inquisitor.toml` (searched upward from the project dir): `strict`, `allow_warnings`, `baseline`, `crab`, `github`. Precedence: CLI flags > env vars > config > defaults — and the defaults are maximally strict: strict mode is ON unless explicitly disabled (`strict = false` or `RUST_INQUISITOR_STRICT=0`). The passive wrapper reads the same config.
- SARIF output: `--sarif[=path]` / `RUST_INQUISITOR_SARIF` writes a SARIF 2.1.0 report of the audit for code-scanning pipelines.
- GitHub Action at `.github/actions/audit` (install + audit, with `command`/`args`/`strict`/`baseline`/`version` inputs).
- Passive rustdoc mode: point cargo's `build.rustdoc` at the binary (manual opt-in, documented in the README) and `cargo doc` warnings are intercepted with baseline support; `doctor` shows the key state.
- `doctor` prints the discovered project config and the effective (config-aware) strict/github states.

### Changed

- 🦀 The crab now really eats code: on a passing audit (~1%) it replaces 1–3 lines of a random local `.rs` file with a marker comment, after saving a byte-exact backup next to it (`*.rust-inquisitor-crab.bak`) and printing the restore command. Files with an existing crab backup are skipped. Disable with `RUST_INQUISITOR_NO_CRAB=1` or `crab = false` in `.rust-inquisitor.toml`; the README carries a prominent warning.
- Behaviour: strict mode is the default now (all-targets audit, pedantic for clippy, forced lints — in every mode, passive wrapper included). `--strict` remains accepted and forces it on.

## [0.1.5] - 2026-12-18

### Added

- GitHub Actions annotations: with `GITHUB_ACTIONS=true` (auto-detected), `--github`, or `RUST_INQUISITOR_GITHUB=1`, audit diagnostics are also emitted as `::error`/`::warning` workflow commands with file/line/col, so blocked warnings annotate the PR.
- `rust-inquisitor baseline --prune` removes fingerprints of already-fixed warnings.
- `doctor` prints a ready rust-analyzer snippet (`check.command`/`check.args`) and the GitHub-annotations state.
- Easter egg: a crab with a 1% chance to "eat" your (already clean) code — purely cosmetic 🦀. Disable with `RUST_INQUISITOR_NO_CRAB=1`, summon with `RUST_INQUISITOR_CRAB=1`.

### Changed

- Workspace audit hole fixed: the audit now touches every `.rs` file under the manifest directory (except `target/`/`.git`) instead of only the root package's `src/` — audits run from a virtual workspace root no longer miss member warnings hiding behind a warm cargo cache.
- CI now also runs on Windows and macOS runners.

## [0.1.4] - 2026-12-18

### Added

- Strict mode (`--strict` / `RUST_INQUISITOR_STRICT=1`): the audit covers `--all-targets` (tests/examples/benches block a plain build too), `clippy::pedantic` is force-warned for clippy audits, and key rustc lint groups (`unused`, `nonstandard-style`, `rust-2024-compatibility`, `rust-2018-idioms`, `deprecated`) are force-warned during the audit so `#[allow(...)]` cannot hide them. The passive wrapper honours the env var by injecting the same flags.
- Cargo's own warnings (unused manifest keys, `cargo::warning=` from build scripts, future-incompatibility notices) now count like compiler warnings in explicit/shim audits and can be recorded in the baseline.
- `doctor` reports the strict-mode state; shell completions learned `--strict`.
- New demo projects: `demo/cargowarn`, `demo/allowwarn`, `demo/pedanticwarn`.

### Changed

- Behaviour: projects with manifest keys cargo warns about, or build scripts emitting `cargo::warning=`, previously passed the audit — they now block (exit 2) until fixed or baselined.

## [0.1.3] - 2026-12-18

### Added
- `rust-inquisitor doctor`: diagnoses the passive setup — detected language,
  wrapper keys in the cargo config, shim status, baseline file, relevant
  environment variables, and whether the passive wrapper is fully configured.
- `rust-inquisitor completions <bash|zsh|fish|powershell>`: prints a shell
  completion script for the inquisitor's subcommands and flags.
- Baseline ratchet for legacy code: `rust-inquisitor baseline` records the
  current warnings in `.rust-inquisitor-baseline`; afterwards known warnings
  pass in explicit, shim and passive-wrapper modes while new warnings still
  block. Fingerprints cover warning level + diagnostic code + file +
  normalized message text (line numbers are ignored, so unrelated edits do
  not churn the baseline). Errors are never baselined.
  `RUST_INQUISITOR_NO_BASELINE=1` opts out,
  `RUST_INQUISITOR_BASELINE` overrides the file location.
- Audit coverage: the `nextest` subcommand is audited via `check --all-targets`,
  and `doc` audits rustdoc warnings (`rust-inquisitor doc`).
- Demo projects (`clean`, `warn`, `error`, `clippywarn`) under `demo/` in
  the repository.
- README badges for CI status, the crates.io version and the MIT license.

### Changed
- Windows shim setup falls back to copying the binary when symlink creation
  fails — no administrator rights or Developer Mode needed; uninstall
  removes copied shims as well.

## [0.1.2] - 2026-12-18

### Added
- Built-in `install-passive` / `uninstall-passive` commands
  (`--mode wrapper|shim|both`, `--binary PATH` on uninstall): the binary
  writes and removes the passive `rustc-wrapper` and
  `rustc-workspace-wrapper` keys in `$CARGO_HOME/config.toml` — with a
  `*.rust-inquisitor.bak.*` backup, and foreign wrappers (e.g. sccache)
  left untouched — or installs/removes the `cargo` PATH shim
  (`~/.local/bin/rust-inquisitor-shim/cargo` plus rc-file PATH blocks).
  No repository clone or shell scripts needed.
- `CHANGELOG.md` (this file).

### Changed
- Shell installers (`install-passive.sh`, `uninstall-passive.sh`) now print
  English or Russian following the system locale, like the binary itself;
  their comments are in English and `.sh` files are pinned to LF endings
  via `.gitattributes`.

## [0.1.1] - 2026-12-18

### Added
- Interface localization: the inquisitor's own messages and `--help` switch to
  Russian when the system locale is Russian (`LANGUAGE`/`LC_*`/`LANG`, the
  Windows UI language); `RUST_INQUISITOR_LANG=en|ru` overrides.

### Changed
- README, comments and manifest metadata translated to English.

## [0.1.0] - 2026-12-18

### Added
- Initial release: aggressive cargo wrapper. Warnings are escalated to errors
  (build blocked, exit 2), errors to fatal errors (exit 101).
- Explicit mode plus passive modes: rustc wrapper via cargo config and the
  `cargo` PATH shim. Zero dependencies, edition 2024.
