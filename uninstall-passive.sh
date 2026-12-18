#!/usr/bin/env bash
# uninstall-passive.sh — removes the passive rust-inquisitor (see install-passive.sh).
# Removes the lines it wrote from $CARGO_HOME/config.toml (with a backup),
# deletes the cargo shim and its rc blocks. Foreign settings are untouched.
#
#   --binary PATH   remove only lines with this exact binary path
#                   (default: any wrapper value mentioning rust-inquisitor)
#
# The binary can also undo itself: `rust-inquisitor uninstall-passive`.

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

binary=""
while [ $# -gt 0 ]; do
  case "$1" in
    --binary) binary="${2:?--binary requires a value}"; shift 2 ;;
    --binary=*) binary="${1#--binary=}"; shift ;;
    -h|--help)
      if inq_is_ru; then
        cat <<'EOF'
uninstall-passive.sh — снимает пассивный rust-inquisitor.
  --binary PATH   снимать строки только с этим путём к бинарю
Откат есть и в самом бинаре: rust-inquisitor uninstall-passive
EOF
      else
        cat <<'EOF'
uninstall-passive.sh — removes the passive rust-inquisitor.
  --binary PATH   remove only lines with this exact binary path
The binary can also undo itself: rust-inquisitor uninstall-passive
EOF
      fi
      exit 0 ;;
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
    msg "[rust-inquisitor] no inquisitor lines found in $cfg — unchanged." "[rust-inquisitor] в $cfg наших строк не нашлось — без изменений."
  else
    mv "$tmp" "$cfg"
    msg "[rust-inquisitor] lines removed from $cfg (backup: $cfg.rust-inquisitor.bak.*)." "[rust-inquisitor] строки в $cfg убраны (бэкап: $cfg.rust-inquisitor.bak.*)."
    msg "warning: project artifacts will rebuild on the next wrapper change; run \`cargo clean\` if you want it now." "warning: в проектах артефакты пересоберутся при следующем изменении враппера; при желании — cargo clean." >&2
  fi
  rm -f "$tmp"
else
  msg "[rust-inquisitor] $cfg does not exist — skipping." "[rust-inquisitor] $cfg нет — пропускаю."
fi

# --- cargo shim ---------------------------------------------------------------
shim_dir="${RUST_INQUISITOR_SHIM_DIR:-$HOME/.local/bin/rust-inquisitor-shim}"
if [ -L "$shim_dir/cargo" ]; then
  rm -rf "$shim_dir"
  msg "[rust-inquisitor] shim removed: $shim_dir" "[rust-inquisitor] шим удалён: $shim_dir"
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
    msg "[rust-inquisitor] shim block removed from $rc" "[rust-inquisitor] блок шима убран из $rc"
  fi
done

msg "[rust-inquisitor] ✅ passive mode removed. Restart your shell (shim mode)." "[rust-inquisitor] ✅ пассивный режим снят. Перезапусти шелл (для режима shim)."
