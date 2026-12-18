# Changelog

All notable changes to this project are documented here.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Built-in `install-passive` / `uninstall-passive` commands: the binary writes
  (and removes) the passive wrapper keys in `$CARGO_HOME/config.toml`, or sets
  up the `cargo` PATH shim — no repository clone or shell scripts needed.
- GitHub Actions workflows: CI (`fmt`/`clippy`/`test`/`build`) and publishing
  to crates.io via trusted publishing (OIDC) on `v*` tag pushes.
- Shell installers now print English or Russian following the system locale.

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
