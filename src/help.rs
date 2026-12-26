//! The two `--help` texts (English / Russian) and `print_help`.

use crate::lang::pick;

pub(crate) const HELP_EN: &str = r#"rust-inquisitor — an aggressive wrapper around cargo

Plain cargo:        warning              / error
rust-inquisitor:    error (blocks!)      / fatal error

Usage:
  rust-inquisitor <cargo-command> [args...]
  rust-inquisitor cargo <cargo-command> [args...]
  rust-inquisitor --allow-warnings <cargo-command> [...]   # forgive warnings (shameful)
  rust-inquisitor --strict <cargo-command> [...]          # strict audit (all targets, pedantic, forced lints)
  rust-inquisitor --github <cargo-command> [...]          # GitHub Actions annotations (::error/::warning)
  rust-inquisitor --sarif[=path] <cargo-command> [...]    # write a SARIF 2.1.0 report
  rust-inquisitor --profile mercy|normal|cruel <cargo-command> [...]  # how picky to be (cruel: strict + panic police + unsafe ban)
  rust-inquisitor --max-seconds 10 <cargo-command> [...]        # ⏱️ stopwatch: an audit slower than the limit blocks

Passive modes (nothing to launch):
  1) Globally, via cargo config (recommended):
       [build]
       rustc-wrapper = "/path/to/rust-inquisitor"
       rustc-workspace-wrapper = "/path/to/rust-inquisitor"
       rustdoc = "/path/to/rust-inquisitor"
     in $CARGO_HOME/config.toml — install-passive writes it for you.
     (cargo passes the rustc path as the first argument, so the mode is
      detected automatically; the workspace key also resets the cache when
      enabled, and the rustc key additionally covers clippy-driver.)
  2) Binary named `cargo`, first in PATH — every cargo call goes through the audit.

Examples:
  rust-inquisitor build --release
  rust-inquisitor check
  rust-inquisitor clippy -- -D clippy::all
  rust-inquisitor test
  rust-inquisitor run --bin app

Passive setup built into the binary (no scripts needed):
  rust-inquisitor install-passive               # wrapper keys in $CARGO_HOME/config.toml
  rust-inquisitor install-passive --mode shim   # cargo shim first in PATH
  rust-inquisitor install-passive --mode both   # both (usually redundant)
  rust-inquisitor uninstall-passive             # remove what was installed
  rust-inquisitor doctor                        # diagnose the passive setup
  rust-inquisitor completions bash|zsh|fish|powershell   # print shell completions
  rust-inquisitor baseline                        # record current warnings as known
  rust-inquisitor crab                            # list crab damage in this project
  rust-inquisitor crab --finish                   # accept the damage (delete crab backups)
  rust-inquisitor kraken                          # full sweep: all features + clippy + docs
  rust-inquisitor fix                             # 🪓 axe: apply autofixes (cargo fix + clippy --fix), then re-audit
  rust-inquisitor ratchet [--set|--clear]         # 🧊 warning ceiling that only tightens
  rust-inquisitor map                               # 🗺️ map of sins: warnings per file, worst first
  rust-inquisitor carpet                            # 📏 lift the carpet: every #[allow] hiding warnings
  rust-inquisitor file <path>                       # 🗡️ audit one file only
  rust-inquisitor sniff                           # 👃 radio intercept: escalate foreign cargo output from stdin
  rust-inquisitor grep <query> [--code LINT] [--file PATH] [--clippy]  # 🔍 loupe: only the findings you name
  rust-inquisitor customs                         # 📦 same package in several versions at once
  rust-inquisitor autopsy [--clippy]              # 🧬 fold identical findings: root causes + counters
  rust-inquisitor interrogate [--clippy]          # 🕵️ per warning group: axe / baseline / skip
  rust-inquisitor fix --dry-run                   # 🪚 axe blindfolded: count the fixes, change nothing
  rust-inquisitor baseline --prune                   # drop fingerprints of fixed warnings

Project config (.rust-inquisitor.toml, searched upward): strict, allow_warnings,
baseline, crab, github, panic_police, panic_patterns, no_unsafe. Precedence: flags > env > config > defaults.
Defaults are maximally strict: strict mode is ON unless you turn it off.

Exit codes:
  0    clean: no errors, no warnings
  2    there were warnings -> escalated to ERRORS, build blocked
  101  there were errors -> FATAL ERROR (same as cargo)

Environment variables:
  RUST_INQUISITOR_ALLOW_WARNINGS=1   do not block on warnings
  RUST_INQUISITOR_STRICT=1           strict audit (all targets, pedantic, force-warn)
  RUST_INQUISITOR_GITHUB=1           GitHub Actions annotations (auto-detects GITHUB_ACTIONS=true)
  RUST_INQUISITOR_SARIF=path         write SARIF report ("1" = rust-inquisitor.sarif)
  RUST_INQUISITOR_NO_CRAB=1          disable the crab 🦀
  RUST_INQUISITOR_NO_PANIC_POLICE=1  disable the panic police 🚨
  RUST_INQUISITOR_NO_TOUCH=1         do not touch .rs mtimes (audit may miss a warm cache)
  RUST_INQUISITOR_LANG=en|ru         message language (default: system locale)
  RUST_INQUISITOR_NO_BASELINE=1        ignore .rust-inquisitor-baseline if present
  RUST_INQUISITOR_NO_RATCHET=1         ignore the ratchet ceiling if present
  RUST_INQUISITOR_NO_UNSAFE=1        disable the default unsafe ban
  RUST_INQUISITOR_ON_FAIL=cmd        run a hook command when the verdict blocks
  RUST_INQUISITOR_BASELINE_EXPIRES=YYYY-MM-DD  baseline amnesty deadline (or <baseline>.expires file)
  RUST_INQUISITOR_MAX_SECONDS=10     stopwatch limit for the audit (same as --max-seconds)
  RUST_INQUISITOR_BASELINE=path        baseline file (default: <workspace-root>/.rust-inquisitor-baseline)

How it works: audit-first — `cargo check/clippy --message-format=json` runs first,
and the real command runs only with zero warnings and zero errors.
Non-compiler commands (fmt/doc/--version…) pass straight through to cargo.
In passive rustc-wrapper mode diagnostics are intercepted at rustc/clippy itself."#;

pub(crate) const HELP_RU: &str = r#"rust-inquisitor — агрессивная обёртка над cargo

Обычный cargo:      warning              / error
rust-inquisitor:    error (блокирует!)   / fatal error

Использование:
  rust-inquisitor <cargo-команда> [аргументы...]
  rust-inquisitor cargo <cargo-команда> [аргументы...]
  rust-inquisitor --allow-warnings <cargo-команда> [...]   # прощение ворнингов (стыд)
  rust-inquisitor --strict <cargo-команда> [...]          # строгий аудит (все цели, pedantic, force-warn)
  rust-inquisitor --github <cargo-команда> [...]          # аннотации GitHub Actions (::error/::warning)
  rust-inquisitor --sarif[=path] <cargo-команда> [...]    # писать SARIF 2.1.0 отчёт
  rust-inquisitor --profile mercy|normal|cruel <cargo-команда> [...]  # насколько придираться (cruel: strict + полиция паники + запрет unsafe)
  rust-inquisitor --max-seconds 10 <cargo-команда> [...]        # ⏱️ секундомер: аудит дольше лимита блокирует

Пассивные режимы (ничего запускать не надо):
  1) Глобально, через конфиг cargo (рекомендуется):
       [build]
       rustc-wrapper = "/path/to/rust-inquisitor"
       rustc-workspace-wrapper = "/path/to/rust-inquisitor"
       rustdoc = "/path/to/rust-inquisitor"
     в $CARGO_HOME/config.toml — install-passive прописывает сам.
     (cargo сам передаёт путь к rustc первым аргументом — режим определится;
      workspace-ключ заодно сбрасывает кэш при включении, а rustc-ключ
      накрывает clippy-driver.)
  2) Бинарь назван `cargo` и первым в PATH — каждый cargo-вызов идёт через аудит.

Примеры:
  rust-inquisitor build --release
  rust-inquisitor check
  rust-inquisitor clippy -- -D clippy::all
  rust-inquisitor test
  rust-inquisitor run --bin app

Пассивная установка, встроенная в бинарь (скрипты не нужны):
  rust-inquisitor install-passive               # ключи в config.toml
  rust-inquisitor install-passive --mode shim   # шим cargo в PATH
  rust-inquisitor install-passive --mode both   # и то и другое (обычно избыточно)
  rust-inquisitor uninstall-passive             # снять установленное
  rust-inquisitor doctor                        # диагностика пассивной установки
  rust-inquisitor completions bash|zsh|fish|powershell   # автодополнение шелла
  rust-inquisitor baseline                        # записать текущие варнинги как известные
  rust-inquisitor crab                            # показать повреждения от краба в проекте
  rust-inquisitor crab --finish                   # принять повреждения (удалить копии краба)
  rust-inquisitor kraken                          # полная проверка: все опции + clippy + документация
  rust-inquisitor fix                             # 🪓 секира: автофиксы (cargo fix + clippy --fix), потом переаудит
  rust-inquisitor ratchet [--set|--clear]         # 🧊 потолок предупреждений, который только ужесточается
  rust-inquisitor map                               # 🗺️ карта грехов: предупреждения по файлам, худшие сверху
  rust-inquisitor carpet                            # 📏 под ковёр: все #[allow], прячущие предупреждения
  rust-inquisitor file <path>                       # 🗡️ аудит только одного файла
  rust-inquisitor sniff                           # 👃 радиоперехват: эскалация чужого вывода cargo из stdin
  rust-inquisitor grep <запрос> [--code LINT] [--file PATH] [--clippy]  # 🔍 лупа: только названные находки
  rust-inquisitor customs                         # 📦 один пакет сразу в нескольких версиях
  rust-inquisitor autopsy [--clippy]              # 🧬 свернуть одинаковые находки: первопричины + счётчики
  rust-inquisitor interrogate [--clippy]          # 🕵️ по каждой группе грехов: секира / baseline / пропуск
  rust-inquisitor fix --dry-run                   # 🪚 секира вслепую: посчитать фиксы, ничего не менять
  rust-inquisitor baseline --prune                   # убрать отпечатки исправленных варнингов

Конфиг проекта (.rust-inquisitor.toml, поиск вверх): strict, allow_warnings,
baseline, crab, github, panic_police, panic_patterns, no_unsafe. Приоритет: флаги > env > конфиг > дефолты.
Дефолты максимально строгие: strict включён, пока явно не выключишь.

Коды выхода:
  0    чисто: ни ошибок, ни предупреждений
  2    были предупреждения -> повышены до ОШИБКИ, сборка заблокирована
  101  были ошибки -> ФАТАЛЬНАЯ ОШИБКА (как у cargo)

Переменные окружения:
  RUST_INQUISITOR_ALLOW_WARNINGS=1   не блокировать на предупреждениях
  RUST_INQUISITOR_STRICT=1           строгий аудит (все цели, pedantic, force-warn)
  RUST_INQUISITOR_GITHUB=1           аннотации GitHub Actions (авто-детект GITHUB_ACTIONS=true)
  RUST_INQUISITOR_SARIF=path         писать SARIF отчёт ("1" = rust-inquisitor.sarif)
  RUST_INQUISITOR_NO_CRAB=1          отключить краба 🦀
  RUST_INQUISITOR_NO_PANIC_POLICE=1  отключить полицию паники 🚨
  RUST_INQUISITOR_NO_TOUCH=1         не трогать mtime у .rs (аудит может пропустить кэш)
  RUST_INQUISITOR_LANG=en|ru         язык сообщений (по умолчанию — язык системы)
  RUST_INQUISITOR_NO_BASELINE=1        игнорировать .rust-inquisitor-baseline
  RUST_INQUISITOR_NO_RATCHET=1         игнорировать потолок храповика, если он есть
  RUST_INQUISITOR_NO_UNSAFE=1        отключить запрет unsafe (по умолчанию включён)
  RUST_INQUISITOR_ON_FAIL=cmd        выполнить команду-хук при блокирующем вердикте
  RUST_INQUISITOR_BASELINE_EXPIRES=YYYY-MM-DD  дедлайн амнистии baseline (или файл <baseline>.expires)
  RUST_INQUISITOR_MAX_SECONDS=10     лимит секундомера аудита (как --max-seconds)
  RUST_INQUISITOR_BASELINE=path        файл baseline (по умолчанию: <корень workspace>/.rust-inquisitor-baseline)

Работает аудитом: сперва `cargo check/clippy --message-format=json`,
и только если там ноль предупреждений и ноль ошибок — исходная команда.
Для fmt/doc/--version и прочих не-компиляторных команд — прямой проброс в cargo.
В пассивном rustc-wrapper режиме диагностики перехватываются у самого rustc/clippy."#;

pub(crate) fn print_help() {
    eprintln!("{}", pick(HELP_EN, HELP_RU));
}
