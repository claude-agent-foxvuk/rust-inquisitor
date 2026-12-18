# Changelog

All notable changes to this project are documented here.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
- README badges for CI status, the crates.io version and the MIT license.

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
