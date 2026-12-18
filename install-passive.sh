#!/usr/bin/env bash
# install-passive.sh — включает rust-inquisitor пассивно, без запуска руками.
#
# Режимы:
#   --mode wrapper (по умолчанию)  Прописывает в $CARGO_HOME/config.toml:
#                                    [build]
#                                    rustc-wrapper = "<bin>"
#                                    rustc-workspace-wrapper = "<bin>"
#                                  После этого КАЖДЫЙ cargo-вызов (build/test/run/clippy,
#                                  из терминала, IDE, скриптов) идёт через инквизитор.
#                                  workspace-ключ при включении сам сбрасывает кэш
#                                  воркспейса, rustc-ключ дополнительно накрывает
#                                  clippy-driver. Чужие врапперы (sccache и т.п.)
#                                  не затираются: если слот занят — ставим только
#                                  свободный ключ и предупреждаем.
#   --mode shim                    Кладёт симлинк `cargo` -> rust-inquisitor в
#                                  ~/.local/bin/rust-inquisitor-shim и дописывает
#                                  PATH в ~/.bashrc / ~/.zshrc. Каждый `cargo …`
#                                  проходит полный аудит (exit 2 на варнингах, как
#                                  в явном режиме). Нужен перезапуск шелла.
#   --mode both                    Оба сразу (избыточно, но можно).
#
# Прочее:
#   --binary PATH   Явный путь к бинарю. По умолчанию: rust-inquisitor из PATH,
#                   ../bin/rust-inquisitor, target/release/…
#   --build         Сначала собрать/переустановить бинарь из этого репозитория
#                   (`cargo install --path . --force`, с пином тулчейна 1.100.1).
#
# Перед правкой конфига делается бэкап *.rust-inquisitor.bak.<дата-время>.
# Откат: ./uninstall-passive.sh

set -euo pipefail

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
      sed -n '2,30p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done
case "$mode" in wrapper|shim|both) ;; *) echo "unknown --mode: $mode" >&2; exit 2 ;; esac

cargo_home="${CARGO_HOME:-$HOME/.cargo}"
cfg="$cargo_home/config.toml"

# --- найти/собрать бинарь ---------------------------------------------------
if [ "$build" = 1 ]; then
  echo "[rust-inquisitor] собираю бинарь из $SCRIPT_DIR …"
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
    echo "error: не нашёл бинарь rust-inquisitor. Собери: cargo install --path $SCRIPT_DIR" >&2
    echo "       или запусти установщик с --build, или укажи --binary PATH" >&2
    exit 1
  fi
fi
case "$binary" in
  /*) ;;
  *) binary="$PWD/$binary" ;;
esac
[ -x "$binary" ] || { echo "error: $binary не исполняемый" >&2; exit 1; }
BIN_ABS="$(cd "$(dirname -- "$binary")" && pwd)/$(basename -- "$binary")"
echo "[rust-inquisitor] бинарь: $BIN_ABS"

toml_escape() {
  printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g'
}

# --- режим wrapper: правка $CARGO_HOME/config.toml -------------------------
cfg_get() {
  # значение ключа из конфига (plain rustc-wrapper или dotted build.rustc-wrapper)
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
  echo "[rust-inquisitor] бэкап: $cfg.rust-inquisitor.bak.*"

  local rustc_state ws_state
  rustc_state="$(classify "$(cfg_get 'rustc-wrapper|build\.rustc-wrapper')")"
  ws_state="$(classify "$(cfg_get 'rustc-workspace-wrapper|build\.rustc-workspace-wrapper')")"

  local keys=()
  if [ "$rustc_state" = other ] && [ "$ws_state" = other ]; then
    echo "error: оба слота (rustc-wrapper и rustc-workspace-wrapper) уже заняты чужими врапперами:" >&2
    echo "       rustc-wrapper = $(cfg_get 'rustc-wrapper|build\.rustc-wrapper')" >&2
    echo "       rustc-workspace-wrapper = $(cfg_get 'rustc-workspace-wrapper|build\.rustc-workspace-wrapper')" >&2
    echo "       Освободи один вручную или встрой инквизитора в цепочку врапперов сам." >&2
    exit 1
  elif [ "$rustc_state" = other ]; then
    echo "warning: rustc-wrapper уже занят ($(cfg_get 'rustc-wrapper|build\.rustc-wrapper')) — ставлю только workspace-wrapper." >&2
    echo "         Учти: cargo clippy в этом случае инквизитора не унаследует (clippy-driver перезаписывает workspace-слот)." >&2
    keys=(rustc-workspace-wrapper)
  elif [ "$ws_state" = other ]; then
    echo "warning: rustc-workspace-wrapper уже занят ($(cfg_get 'rustc-workspace-wrapper|build\.rustc-workspace-wrapper')) — ставлю только rustc-wrapper." >&2
    echo "         Учти: при включении разово сделай \`cargo clean\` в проектах — иначе уже собранные артефакты с варнингами не пересоберутся сами." >&2
    keys=(rustc-wrapper)
  else
    keys=(rustc-wrapper rustc-workspace-wrapper)
  fi

  # Оставляем только те ключи, которых ещё нет (ours/free без значения = нет строки)
  local todo=()
  local k v
  for k in "${keys[@]}"; do
    v="$(cfg_get "${k}|build\.${k}")"
    [ -n "$v" ] || todo+=("$k")
  done

  if [ "${#todo[@]}" -eq 0 ]; then
    echo "[rust-inquisitor] ключи уже прописаны — ничего не меняю."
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
  echo "[rust-inquisitor] в $cfg прописано: ${todo[*]}"

  echo "[rust-inquisitor] в конфиге теперь:"
  grep -E '^[[:space:]]*(rustc-wrapper|rustc-workspace-wrapper)[[:space:]]*=' "$cfg" | sed 's/^/    /' || true
}

# --- режим shim: симлинк cargo + PATH в rc ----------------------------------
install_shim() {
  local shim_dir="${RUST_INQUISITOR_SHIM_DIR:-$HOME/.local/bin/rust-inquisitor-shim}"
  mkdir -p "$shim_dir"
  ln -sfn "$BIN_ABS" "$shim_dir/cargo"
  echo "[rust-inquisitor] шим: $shim_dir/cargo -> $BIN_ABS"

  local rc touched=0
  for rc in "$HOME/.bashrc" "$HOME/.zshrc"; do
    [ -f "$rc" ] || continue
    if grep -qF "$SHIM_MARKER" "$rc"; then
      echo "[rust-inquisitor] $rc уже содержит блок шима."
      touched=1
      continue
    fi
    {
      printf '\n%s\n' "$SHIM_MARKER"
      printf 'export PATH="%s:$PATH"\n' "$shim_dir"
      printf '%s\n' "$SHIM_END"
    } >> "$rc"
    echo "[rust-inquisitor] блок PATH добавлен в $rc"
    touched=1
  done
  if [ "$touched" = 0 ]; then
    {
      printf '\n%s\n' "$SHIM_MARKER"
      printf 'export PATH="%s:$PATH"\n' "$shim_dir"
      printf '%s\n' "$SHIM_END"
    } >> "$HOME/.profile"
    echo "[rust-inquisitor] блок PATH добавлен в $HOME/.profile (ни .bashrc, ни .zshrc не нашлось)"
  fi
  echo "warning: перезапусти шелл (или source rc-файл), чтобы шим встал первым в PATH." >&2
}

case "$mode" in
  wrapper) install_wrapper ;;
  shim) install_shim ;;
  both)
    echo "warning: режим both — аудит шима плюс враппер: двойная работа, обычно достаточно одного." >&2
    install_wrapper
    install_shim
    ;;
esac
echo "[rust-inquisitor] ✅ пассивный режим включён. Откат: $SCRIPT_DIR/uninstall-passive.sh"
