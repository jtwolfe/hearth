#!/usr/bin/env bash
# Retired Hearth source installer. Omarchy does not run plugin install hooks.
set -euo pipefail

PREFIX="${HEARTH_PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
PLUGIN_ID="wolfe.hearth"
ROLE="parent"

usage() {
  cat <<EOF
Hearth installer for Omarchy

  ./install.sh [options]

Options:
  --child            Set HEARTH_ROLE=child on the daemon
  --role parent|child
  --prefix DIR       Install prefix (default: ~/.local)
  --skip-plugin      Do not install (or uninstall) the bar plugin
  --from-source      Build with Cargo (default, retained for compatibility)
  --uninstall        Remove plugin, user unit, and bins
                     Child uninstall requests release and clears local pairing.
  -h, --help         This help
EOF
}

SKIP_PLUGIN=0
UNINSTALL=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --child) ROLE="child"; shift ;;
    --role) ROLE="${2:?}"; shift 2 ;;
    --prefix) PREFIX="$2"; BIN_DIR="$PREFIX/bin"; shift 2 ;;
    --skip-plugin) SKIP_PLUGIN=1; shift ;;
    --from-source) shift ;;
    --uninstall) UNINSTALL=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown arg: $1" >&2; usage; exit 2 ;;
  esac
done

case "$ROLE" in
  parent|child) ;;
  *) echo "role must be parent or child" >&2; exit 2 ;;
esac

need() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "need \`$1\` on PATH" >&2
    exit 1
  }
}

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

PLUGIN_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/plugins/$PLUGIN_ID"
if [[ "$SKIP_PLUGIN" -eq 0 && ( "$HERE" == "$PLUGIN_DIR" || "$HERE" == "$PLUGIN_DIR/"* || -e "$PLUGIN_DIR/.git" ) ]]; then
  echo "Refusing to replace or remove a source checkout. Use --skip-plugin." >&2
  exit 1
fi

PLUGIN_FILES=(
  manifest.json
  HearthBar.qml
  Panel.qml
  HearthIcon.qml
  Model.js
  Service.qml
  LockOverlay.qml
)

install_bins_from_source() {
  need cargo
  echo "→ cargo build --release (daemon/)"
  cargo build --release --locked --target-dir "$HERE/daemon/target" --manifest-path "$HERE/daemon/Cargo.toml" --bins
  mkdir -p "$BIN_DIR"
  install -m 0755 "$HERE/daemon/target/release/hearth" "$HERE/daemon/target/release/hearthd" "$BIN_DIR/"
  echo "→ installed $BIN_DIR/hearth and $BIN_DIR/hearthd"
}

install_unit() {
  mkdir -p "$UNIT_DIR"
  local unit="$UNIT_DIR/hearthd.service"
  cat >"$unit" <<EOF
[Unit]
Description=Hearth household mesh for Omarchy
After=network-online.target graphical-session.target

[Service]
ExecStart=${BIN_DIR}/hearthd
Restart=on-failure
RestartSec=2
Environment=RUST_LOG=hearth=info
Environment=HEARTH_ROLE=${ROLE}
# omarchy-update-available / omarchy-update / omarchy-notification-send
Environment=PATH=${BIN_DIR}:/usr/share/omarchy/bin:/usr/bin:/usr/local/bin

[Install]
WantedBy=default.target
EOF
  echo "→ wrote $unit (role=$ROLE)"

  if ! command -v systemctl >/dev/null 2>&1; then
    echo "note: systemctl not found; start hearthd yourself from $BIN_DIR"
    return
  fi
  if [[ -z "${XDG_RUNTIME_DIR:-}" || ! -S "${XDG_RUNTIME_DIR}/bus" ]]; then
    echo "note: no user systemd bus — unit is installed but not enabled"
    echo "      after login: systemctl --user daemon-reload && systemctl --user enable --now hearthd.service"
    return
  fi
  systemctl --user daemon-reload
  if ! systemctl --user enable --now hearthd.service; then
    echo "error: could not enable hearthd as a *user* unit" >&2
    echo "       systemctl --user enable --now hearthd.service" >&2
    exit 1
  fi
  # enable --now will not restart an already-running unit after a binary replace
  systemctl --user restart hearthd.service
  echo "→ hearthd.service enabled and running"
}

install_plugin() {
  if [[ "$SKIP_PLUGIN" -eq 1 ]]; then
    return
  fi

  local dest="$PLUGIN_DIR"
  echo "→ installing plugin $PLUGIN_ID into $dest"
  # Stage then replace the plugin dir so the shell sees one change, not one
  # reload per file (that flicker made the bar look like it crashed).
  local tmp stage f
  tmp="$(mktemp -d)"
  stage="$tmp/$PLUGIN_ID"
  mkdir -p "$stage"
  for f in "${PLUGIN_FILES[@]}"; do
    if [[ ! -f "$HERE/$f" ]]; then
      rm -rf "$tmp"
      echo "missing plugin file: $HERE/$f" >&2
      exit 1
    fi
    install -m 0644 "$HERE/$f" "$stage/"
  done
  install -m 0644 "$HERE/LICENSE" "$stage/"
  mkdir -p "$(dirname "$dest")"
  rm -rf "$dest"
  mv "$stage" "$dest"
  rm -rf "$tmp"

  if ! command -v omarchy >/dev/null 2>&1; then
    echo "note: \`omarchy\` not on PATH — plugin files are in place"
    echo "      later: omarchy-shell shell rescanPlugins"
    echo "             omarchy plugin enable $PLUGIN_ID --section right"
    return
  fi

  omarchy-shell shell rescanPlugins >/dev/null 2>&1 || true
  if ! omarchy plugin enable "$PLUGIN_ID" --section right --index 0; then
    echo "note: plugin files installed; enable with:"
    echo "      omarchy plugin enable $PLUGIN_ID --section right"
    return
  fi
  omarchy bar move "$PLUGIN_ID" --section right --index 0 || {
    echo "note: enabled $PLUGIN_ID but could not pin it on the right of the bar"
  }
}

uninstall_plugin() {
  if [[ "$SKIP_PLUGIN" -eq 1 ]]; then
    return
  fi
  local dest="$PLUGIN_DIR"
  if command -v omarchy >/dev/null 2>&1; then
    echo "→ removing plugin $PLUGIN_ID"
    omarchy plugin remove "$PLUGIN_ID" --yes || true
    omarchy-shell shell rescanPlugins >/dev/null 2>&1 || true
  fi
  if [[ -d "$dest" ]]; then
    echo "→ removing $dest"
    rm -rf "$dest"
  fi
}

uninstall_unit() {
  local unit="$UNIT_DIR/hearthd.service"
  if command -v systemctl >/dev/null 2>&1 && [[ -n "${XDG_RUNTIME_DIR:-}" && -S "${XDG_RUNTIME_DIR}/bus" ]]; then
    systemctl --user disable --now hearthd.service 2>/dev/null || true
    systemctl --user daemon-reload || true
  fi
  if [[ -f "$unit" ]]; then
    rm -f "$unit"
    echo "→ removed $unit"
  fi
}

uninstall_bins() {
  rm -f "$BIN_DIR/hearth" "$BIN_DIR/hearthd"
  echo "→ removed $BIN_DIR/hearth and $BIN_DIR/hearthd"
}

DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/hearth"

household_role() {
  local f="$DATA_DIR/household.json"
  [[ -f "$f" ]] || { echo ""; return; }
  python3 - "$f" <<'PY'
import json, sys
try:
    print(json.load(open(sys.argv[1])).get("role") or "")
except Exception:
    print("")
PY
}

leave_child_household() {
  local bin=""
  if command -v hearth >/dev/null 2>&1; then
    bin="$(command -v hearth)"
  elif [[ -x "$BIN_DIR/hearth" ]]; then
    bin="$BIN_DIR/hearth"
  fi
  [[ -n "$bin" ]] || return 0
  echo "→ asking parent to allow leave"
  if command -v timeout >/dev/null 2>&1; then
    timeout 8 "$bin" leave || true
  else
    "$bin" leave || true
  fi
}

wipe_child_state() {
  echo "→ removing child household associations"
  rm -f "$DATA_DIR/household.json" "$DATA_DIR/household.json.bak-v1"
}

if [[ "$UNINSTALL" -eq 1 ]]; then
  echo "Hearth uninstall  prefix=$PREFIX"
  stored_role="$(household_role)"
  child_uninstall=0
  if [[ "$ROLE" == "child" || "$stored_role" == "child" ]]; then
    child_uninstall=1
  fi
  if [[ "$child_uninstall" -eq 1 ]]; then
    leave_child_household
  fi
  uninstall_plugin
  uninstall_unit
  if [[ "$child_uninstall" -eq 1 ]]; then
    wipe_child_state
  fi
  uninstall_bins
  echo
  echo "done."
  if [[ "$child_uninstall" -eq 1 ]]; then
    echo "local child pairing cleared; parent must Allow leave (or Remove) if they still list this system"
  else
    echo "pairing and policy left at $DATA_DIR"
  fi
  echo "plugin backups (if any): ${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/plugins/.${PLUGIN_ID}.bak.*"
  exit 0
fi

echo "Hearth source install  role=$ROLE  prefix=$PREFIX"
install_bins_from_source
install_unit
install_plugin

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    echo
    echo "add to your shell rc if \`hearth\` is not found:"
    echo "  export PATH=\"$BIN_DIR:\$PATH\""
    ;;
esac

echo
echo "done."
echo "  hearth status"
if [[ "$ROLE" == "parent" ]]; then
  echo "  hearth pair create     # then join from the child system"
fi
