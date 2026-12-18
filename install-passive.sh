#!/usr/bin/env bash
# install-passive.sh — enables rust-inquisitor passively, nothing to launch by hand.
#
# NOTE: the binary can do all of this itself (`rust-inquisitor install-passive`);
# this script is kept for repository clones and parity with it.
#
# Modes:
#   --mode wrapper (default)  Writes into $CARGO_HOME/config.toml:
#                               [build]
#                               rustc-wrapper = "<bin>"
#                               rustc-workspace-wrapper = "<bin>"
#                             Afterwards EVERY cargo call (build/test/run/clippy,
#                             from terminal, IDE, scripts) goes through the inquisitor.
#                             The workspace key resets the workspace cache when
#                             enabled; the rustc key additionally covers
#                             clippy-driver. Foreign wrappers (sccache etc.)
#                             are never clobbered: if a slot is taken, only the
#                             free key is installed, with a warning.
#   --mode shim               Symlink `cargo` -> rust-inquisitor in
#                             ~/.local/bin/rust-inquisitor-shim plus a PATH block in
#                             ~/.bashrc / ~/.zshrc. Every `cargo …` call gets the
#                             full audit (exit 2 on warnings, like explicit mode).
#                             Requires a shell restart.
#   --mode both               Both at once (redundant, but possible).
#
# Options:
#   --binary PATH   Explicit binary path. Default: rust-inquisitor from PATH,
#                   ../bin/rust-inquisitor, target/release/…
#   --build         Build/reinstall the binary from this repository first
#                   (`cargo install --path . --force`, toolchain pinned by
#                   rust-toolchain.toml).
#
# The config is backed up to *.rust-inquisitor.bak.<timestamp>.<pid> before editing.
# Undo: ./uninstall-passive.sh (or `rust-inquisitor uninstall-passive`)

set -euo pipefail

# --- language: system locale (en by default, ru on Russian systems) ---
inq_is_ru() {
  local v="${RUST_INQUISITOR_LANG:-}"
  if [ -z "$v" ]; then
    local list="${LANGUAGE:-${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}}"
    local tag
    local IFS=:
    for tag in $list; do
      case "$tag" in
        ru*|RU*) return 0 ;;
        en*|EN*) return 1 ;;
      esac
    done
    return 1
  fi
  case "$v" in
    ru*|RU*) return 0 ;;
    *) return 1 ;;
  esac
}
msg() {
  if inq_is_ru; then printf '%s\n' "$2"; else printf '%s\n' "$1"; fi
}

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
MARKER='# >>> rust-inquisitor passive (managed by install-passive.sh)'
SHIM_MARKER='# >>> rust-inquisitor cargo shim (managed by install-passive.sh)'
SHIM_END='# <<< rust-inquisitor cargo shim'

mode="wrapper"
binary=""
build=0
while [ $# -gt 0 ]; do
  case "$1" in
    --mode) mode="${2:?--mode requires a value}"; shift 2 ;;
    --mode=*) mode="${1#--mode=}"; shift ;;
    --binary) binary="${2:?--binary requires a value}"; shift 2 ;;
    --binary=*) binary="${1#--binary=}"; shift ;;
    --build) build=1; shift ;;
    -h|--help)
      if inq_is_ru; then
        cat <<'EOF'
install-passive.sh — включает rust-inquisitor пассивно, без запуска руками.
  --mode wrapper   (по умолчанию) ключи врапперов в $CARGO_HOME/config.toml
  --mode shim      симлинк cargo + PATH в ~/.bashrc / ~/.zshrc
  --mode both      оба режима сразу (избыточно)
  --binary PATH    явный путь к бинарю rust-inquisitor
  --build          сначала собрать бинарь из этого репозитория
Установка есть и в самом бинаре: rust-inquisitor install-passive [--mode ...]
Откат: ./uninstall-passive.sh или rust-inquisitor uninstall-passive
EOF
      else
        cat <<'EOF'
install-passive.sh — enables rust-inquisitor passively, nothing to launch by hand.
  --mode wrapper   (default) wrapper keys in $CARGO_HOME/config.toml
  --mode shim      cargo symlink + PATH in ~/.bashrc / ~/.zshrc
  --mode both      both modes at once (redundant)
  --binary PATH    explicit path to the rust-inquisitor binary
  --build          build the binary from this repository first
The binary can also set itself up: rust-inquisitor install-passive [--mode ...]
Undo: ./uninstall-passive.sh or rust-inquisitor uninstall-passive
EOF
      fi
      exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done
case "$mode" in wrapper|shim|both) ;; *) echo "unknown --mode: $mode" >&2; exit 2 ;; esac

cargo_home="${CARGO_HOME:-$HOME/.cargo}"
cfg="$cargo_home/config.toml"

# --- locate/build the binary ---------------------------------------------------
if [ "$build" = 1 ]; then
  msg "[rust-inquisitor] building the binary from $SCRIPT_DIR …" "[rust-inquisitor] собираю бинарь из $SCRIPT_DIR …"
  cargo install --path "$SCRIPT_DIR" --force
  binary="$cargo_home/bin/rust-inquisitor"
fi
if [ -z "$binary" ]; then
  if command -v rust-inquisitor >/dev/null 2>&1; then
    binary="$(command -v rust-inquisitor)"
  elif [ -x "$SCRIPT_DIR/../bin/rust-inquisitor" ]; then
    binary="$SCRIPT_DIR/../bin/rust-inquisitor"
  elif [ -x "$SCRIPT_DIR/target/release/rust-inquisitor" ]; then
    binary="$SCRIPT_DIR/target/release/rust-inquisitor"
  else
    msg "error: rust-inquisitor binary not found. Build it: cargo install --path $SCRIPT_DIR" "error: не нашёл бинарь rust-inquisitor. Собери: cargo install --path $SCRIPT_DIR" >&2
    msg "       or run the installer with --build, or pass --binary PATH" "       или запусти установщик с --build, или укажи --binary PATH" >&2
    exit 1
  fi
fi
case "$binary" in
  /*) ;;
  *) binary="$PWD/$binary" ;;
esac
[ -x "$binary" ] || { msg "error: $binary is not executable" "error: $binary не исполняемый" >&2; exit 1; }
BIN_ABS="$(cd "$(dirname -- "$binary")" && pwd)/$(basename -- "$binary")"
msg "[rust-inquisitor] binary: $BIN_ABS" "[rust-inquisitor] бинарь: $BIN_ABS"

toml_escape() {
  printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g'
}

# --- wrapper mode: editing $CARGO_HOME/config.toml -------------------------
cfg_get() {
  # value of a key in the config (plain rustc-wrapper or dotted build.rustc-wrapper)
  local line value
  line="$(grep -E "^[[:space:]]*($1)[[:space:]]*=" "$cfg" 2>/dev/null | grep -vE '^[[:space:]]*#' | head -n 1 || true)"
  [ -n "$line" ] || return 0
  value="$(printf '%s' "$line" | sed -E 's/^[^=]*=[[:space:]]*//; s/[[:space:]]+$//' | sed -E 's/^"(.*)"$/\1/')"
  printf '%s' "$value"
}
classify() {
  if [ -z "$1" ]; then echo free;
  elif [ "$1" = "$BIN_ABS" ]; then echo ours;
  else echo other; fi
}

install_wrapper() {
  mkdir -p "$cargo_home"
  [ -f "$cfg" ] || touch "$cfg"
  cp "$cfg" "$cfg.rust-inquisitor.bak.$(date +%Y%m%d%H%M%S).$$"
  msg "[rust-inquisitor] backup: $cfg.rust-inquisitor.bak.*" "[rust-inquisitor] бэкап: $cfg.rust-inquisitor.bak.*"

  local rustc_state ws_state
  rustc_state="$(classify "$(cfg_get 'rustc-wrapper|build\.rustc-wrapper')")"
  ws_state="$(classify "$(cfg_get 'rustc-workspace-wrapper|build\.rustc-workspace-wrapper')")"

  local keys=()
  if [ "$rustc_state" = other ] && [ "$ws_state" = other ]; then
    msg "error: both slots (rustc-wrapper and rustc-workspace-wrapper) are already taken by other wrappers:" "error: оба слота (rustc-wrapper и rustc-workspace-wrapper) уже заняты чужими врапперами:" >&2
    echo "       rustc-wrapper = $(cfg_get 'rustc-wrapper|build\.rustc-wrapper')" >&2
    echo "       rustc-workspace-wrapper = $(cfg_get 'rustc-workspace-wrapper|build\.rustc-workspace-wrapper')" >&2
    msg "       Free one slot manually, or chain the inquisitor into the wrapper chain yourself." "       Освободи один вручную или встрой инквизитора в цепочку врапперов сам." >&2
    exit 1
  elif [ "$rustc_state" = other ]; then
    msg "warning: rustc-wrapper is already taken ($(cfg_get 'rustc-wrapper|build\.rustc-wrapper')) — installing only rustc-workspace-wrapper." "warning: rustc-wrapper уже занят ($(cfg_get 'rustc-wrapper|build\.rustc-wrapper')) — ставлю только workspace-wrapper." >&2
    msg "         Note: cargo clippy will not inherit the inquisitor in this mode (clippy-driver overwrites the workspace slot)." "         Учти: cargo clippy в этом случае инквизитора не унаследует (clippy-driver перезаписывает workspace-слот)." >&2
    keys=(rustc-workspace-wrapper)
  elif [ "$ws_state" = other ]; then
    msg "warning: rustc-workspace-wrapper is already taken ($(cfg_get 'rustc-workspace-wrapper|build\.rustc-workspace-wrapper')) — installing only rustc-wrapper." "warning: rustc-workspace-wrapper уже занят ($(cfg_get 'rustc-workspace-wrapper|build\.rustc-workspace-wrapper')) — ставлю только rustc-wrapper." >&2
    msg "         Note: run \`cargo clean\` once per project when enabling — already-built artifacts with warnings will not rebuild on their own." "         Учти: при включении разово сделай \`cargo clean\` в проектах — иначе уже собранные артефакты с варнингами не пересоберутся сами." >&2
    keys=(rustc-wrapper)
  else
    keys=(rustc-wrapper rustc-workspace-wrapper)
  fi

  # Keep only the keys that are not set yet (ours/free without a value means: no line)
  local todo=()
  local k v
  for k in "${keys[@]}"; do
    v="$(cfg_get "${k}|build\.${k}")"
    [ -n "$v" ] || todo+=("$k")
  done

  if [ "${#todo[@]}" -eq 0 ]; then
    msg "[rust-inquisitor] wrapper keys already present — nothing to change." "[rust-inquisitor] ключи уже прописаны — ничего не меняю."
    return 0
  fi

  local block="$MARKER" line
  for k in "${todo[@]}"; do
    printf -v line '%s = "%s"' "$k" "$(toml_escape "$BIN_ABS")"
    block+=$'\n'"$line"
  done
  export INQ_INSERT="$block"
  local tmp
  tmp="$(mktemp)"
  awk '
    BEGIN { ins = ENVIRON["INQ_INSERT"]; done = 0 }
    { print }
    !done && $0 ~ /^[[:space:]]*\[build\][[:space:]]*$/ { print ins; done = 1 }
    END { if (!done) { print "[build]"; print ins } }
  ' "$cfg" > "$tmp"
  mv "$tmp" "$cfg"
  msg "[rust-inquisitor] written to $cfg: ${todo[*]}" "[rust-inquisitor] в $cfg прописано: ${todo[*]}"

  msg "[rust-inquisitor] wrapper keys in the config now:" "[rust-inquisitor] в конфиге теперь:"
  grep -E '^[[:space:]]*(rustc-wrapper|rustc-workspace-wrapper)[[:space:]]*=' "$cfg" | sed 's/^/    /' || true
}

# --- shim mode: cargo symlink + PATH in rc files ----------------------------------
install_shim() {
  local shim_dir="${RUST_INQUISITOR_SHIM_DIR:-$HOME/.local/bin/rust-inquisitor-shim}"
  mkdir -p "$shim_dir"
  ln -sfn "$BIN_ABS" "$shim_dir/cargo"
  msg "[rust-inquisitor] shim: $shim_dir/cargo -> $BIN_ABS" "[rust-inquisitor] шим: $shim_dir/cargo -> $BIN_ABS"

  local rc touched=0
  for rc in "$HOME/.bashrc" "$HOME/.zshrc"; do
    [ -f "$rc" ] || continue
    if grep -qF "$SHIM_MARKER" "$rc"; then
      msg "[rust-inquisitor] $rc already contains the shim block." "[rust-inquisitor] $rc уже содержит блок шима."
      touched=1
      continue
    fi
    {
      printf '\n%s\n' "$SHIM_MARKER"
      printf 'export PATH="%s:$PATH"\n' "$shim_dir"
      printf '%s\n' "$SHIM_END"
    } >> "$rc"
    msg "[rust-inquisitor] PATH block added to $rc" "[rust-inquisitor] блок PATH добавлен в $rc"
    touched=1
  done
  if [ "$touched" = 0 ]; then
    {
      printf '\n%s\n' "$SHIM_MARKER"
      printf 'export PATH="%s:$PATH"\n' "$shim_dir"
      printf '%s\n' "$SHIM_END"
    } >> "$HOME/.profile"
    msg "[rust-inquisitor] PATH block added to $HOME/.profile (no .bashrc or .zshrc found)" "[rust-inquisitor] блок PATH добавлен в $HOME/.profile (ни .bashrc, ни .zshrc не нашлось)"
  fi
  msg "warning: restart your shell (or source the rc file) so the shim lands first in PATH." "warning: перезапусти шелл (или source rc-файл), чтобы шим встал первым в PATH." >&2
}

case "$mode" in
  wrapper) install_wrapper ;;
  shim) install_shim ;;
  both)
    msg "warning: mode both — shim audit plus wrapper: duplicated work, one mode is usually enough." "warning: режим both — аудит шима плюс враппер: двойная работа, обычно достаточно одного." >&2
    install_wrapper
    install_shim
    ;;
esac
msg "[rust-inquisitor] ✅ passive mode enabled. Undo: rust-inquisitor uninstall-passive (or $SCRIPT_DIR/uninstall-passive.sh)" "[rust-inquisitor] ✅ пассивный режим включён. Откат: rust-inquisitor uninstall-passive (или $SCRIPT_DIR/uninstall-passive.sh)"
