#!/usr/bin/env bash
# Hearth installer — companion to the Omarchy plugin.
#
# Omarchy's plugin manager never runs hooks. This script is the one command
# that installs prebuilt `hearth`/`hearthd` from GitHub Releases, the user
# systemd unit, and (if `omarchy` is on PATH) the bar plugin itself.
#
# Usage:
#   ./install.sh                 # parent laptop (default)
#   ./install.sh --child         # kid laptop
#   ./install.sh --role child
#
# Repo is private: uses `gh` (GitHub CLI) for release download + plugin clone.
set -euo pipefail

REPO="${HEARTH_REPO:-jtwolfe/hearth}"
VERSION="${HEARTH_VERSION:-latest}"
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
  --version vX.Y.Z   Pin a release (default: latest)
  --prefix DIR       Install prefix (default: ~/.local)
  --skip-plugin      Do not run omarchy plugin add
  --from-source      Build with cargo instead of downloading a release
  -h, --help         This help
EOF
}

SKIP_PLUGIN=0
FROM_SOURCE=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --child) ROLE="child"; shift ;;
    --role) ROLE="${2:?}"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --prefix) PREFIX="$2"; BIN_DIR="$PREFIX/bin"; shift 2 ;;
    --skip-plugin) SKIP_PLUGIN=1; shift ;;
    --from-source) FROM_SOURCE=1; shift ;;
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

arch_triple() {
  local m
  m="$(uname -m)"
  case "$m" in
    x86_64|amd64) echo "x86_64-unknown-linux-gnu" ;;
    aarch64|arm64) echo "aarch64-unknown-linux-gnu" ;;
    *)
      echo "unsupported architecture: $m" >&2
      exit 1
      ;;
  esac
}

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

install_bins_from_release() {
  need gh
  local triple asset tmp
  triple="$(arch_triple)"
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' RETURN

  echo "→ downloading $REPO $VERSION ($triple)"
  if [[ "$VERSION" == "latest" ]]; then
    gh release download --repo "$REPO" --pattern "hearth-*-${triple}.tar.gz" --dir "$tmp"
  else
    gh release download "$VERSION" --repo "$REPO" --pattern "hearth-*-${triple}.tar.gz" --dir "$tmp"
  fi

  asset="$(find "$tmp" -name 'hearth-*.tar.gz' | head -n1)"
  if [[ -z "$asset" ]]; then
    echo "no release tarball for $triple. Tag a release or pass --from-source." >&2
    exit 1
  fi
  tar -xzf "$asset" -C "$tmp"
  mkdir -p "$BIN_DIR"
  install -m 0755 "$tmp/hearth" "$tmp/hearthd" "$BIN_DIR/"
  echo "→ installed $BIN_DIR/hearth and $BIN_DIR/hearthd"
}

install_bins_from_source() {
  need cargo
  echo "→ cargo build --release (daemon/)"
  cargo build --release --manifest-path "$HERE/daemon/Cargo.toml" --bins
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
Environment=PATH=${BIN_DIR}:/usr/bin:/usr/local/bin

[Install]
WantedBy=default.target
EOF
  echo "→ wrote $unit (role=$ROLE)"

  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload
    systemctl --user enable --now hearthd.service
    echo "→ hearthd.service enabled"
  else
    echo "note: systemctl not found; start hearthd yourself from $BIN_DIR"
  fi
}

install_plugin() {
  if [[ "$SKIP_PLUGIN" -eq 1 ]]; then
    return
  fi
  if ! command -v omarchy >/dev/null 2>&1; then
    echo "note: \`omarchy\` not on PATH — skip plugin add"
    echo "      later: omarchy plugin add git@github.com:${REPO}.git --enable"
    return
  fi

  local url="git@github.com:${REPO}.git"
  if omarchy plugin list 2>/dev/null | grep -q "$PLUGIN_ID"; then
    echo "→ plugin $PLUGIN_ID already installed, updating"
    omarchy plugin update "$PLUGIN_ID" || true
  else
    echo "→ omarchy plugin add $url --enable"
    omarchy plugin add "$url" --enable
  fi
  omarchy bar move "$PLUGIN_ID" --section right --index 0 2>/dev/null || true
}

echo "Hearth $VERSION  role=$ROLE  prefix=$PREFIX"
if [[ "$FROM_SOURCE" -eq 1 ]]; then
  install_bins_from_source
else
  install_bins_from_release
fi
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
  echo "  hearth pair create     # then join from the kid laptop"
fi
