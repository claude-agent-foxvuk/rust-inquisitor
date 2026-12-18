#!/usr/bin/env bash
# uninstall-passive.sh — снимает пассивный rust-inquisitor (см. install-passive.sh).
# Убирает прописанные им строки из $CARGO_HOME/config.toml (с бэкапом),
# удаляет cargo-шим и его блок из rc-файлов. Чужие настройки не трогает.
#
#   --binary PATH   снимать строки только с этим путём к бинарю
#                   (по умолчанию: с любым путём, заканчивающимся на rust-inquisitor)

set -euo pipefail

binary=""
while [ $# -gt 0 ]; do
  case "$1" in
    --binary) binary="${2:?--binary requires a value}"; shift 2 ;;
    --binary=*) binary="${1#--binary=}"; shift ;;
    -h|--help) sed -n '2,9p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

cargo_home="${CARGO_HOME:-$HOME/.cargo}"
cfg="$cargo_home/config.toml"
marker='# >>> rust-inquisitor passive (managed by install-passive.sh)'
shim_marker='# >>> rust-inquisitor cargo shim (managed by install-passive.sh)'
shim_end='# <<< rust-inquisitor cargo shim'

# --- config.toml -------------------------------------------------------------
if [ -f "$cfg" ]; then
  cp "$cfg" "$cfg.rust-inquisitor.bak.$(date +%Y%m%d%H%M%S).$$"
  tmp="$(mktemp)"
  if [ -n "$binary" ]; then
    grep -vF "$marker" "$cfg" | grep -vF "$binary" > "$tmp" || true
  else
    grep -vF "$marker" "$cfg" \
      | grep -vE '^[[:space:]]*(build\.)?rustc(-workspace)?-wrapper[[:space:]]*=.*rust-inquisitor' > "$tmp" || true
  fi
  if cmp -s "$cfg" "$tmp"; then
    echo "[rust-inquisitor] в $cfg наших строк не нашлось — без изменений."
  else
    mv "$tmp" "$cfg"
    echo "[rust-inquisitor] строки в $cfg убраны (бэкап: $cfg.rust-inquisitor.bak.*)."
    echo "warning: в проектах артефакты пересоберутся при следующем изменении враппера; при желании — cargo clean." >&2
  fi
  rm -f "$tmp"
else
  echo "[rust-inquisitor] $cfg нет — пропускаю."
fi

# --- cargo-шим ---------------------------------------------------------------
shim_dir="${RUST_INQUISITOR_SHIM_DIR:-$HOME/.local/bin/rust-inquisitor-shim}"
if [ -L "$shim_dir/cargo" ]; then
  rm -rf "$shim_dir"
  echo "[rust-inquisitor] шим удалён: $shim_dir"
fi
for rc in "$HOME/.bashrc" "$HOME/.zshrc" "$HOME/.profile"; do
  [ -f "$rc" ] || continue
  if grep -qF "$shim_marker" "$rc"; then
    tmp="$(mktemp)"
    awk -v s="$shim_marker" -v e="$shim_end" '
      $0 == s { skip = 1; next }
      $0 == e { skip = 0; next }
      !skip { print }
    ' "$rc" > "$tmp" && mv "$tmp" "$rc"
    echo "[rust-inquisitor] блок шима убран из $rc"
  fi
done

echo "[rust-inquisitor] ✅ пассивный режим снят. Перезапусти шелл (для режима shim)."
