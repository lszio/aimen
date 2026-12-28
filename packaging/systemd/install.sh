#!/bin/sh
set -eu

# Universal Linux systemd installer for Aimen (Ubuntu, Debian, UOS, Arch, etc.)
ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
BIN_PATH="${1:-$ROOT_DIR/target/release/aimen}"

if [ ! -f "$BIN_PATH" ]; then
  echo "Binary not found at $BIN_PATH. Build first with 'cargo build --release'." >&2
  exit 1
fi

install -Dm755 "$BIN_PATH" /usr/local/bin/aimen
mkdir -p /etc/aimen /var/lib/aimen/manifests
cp -rn "$ROOT_DIR/manifests/"* /var/lib/aimen/manifests/ 2>/dev/null || true
if [ ! -f /etc/aimen/config.toml ]; then
  sed 's|manifests_dir = "./manifests"|manifests_dir = "/var/lib/aimen/manifests"|' \
    "$ROOT_DIR/config.example.toml" > /etc/aimen/config.toml
fi
install -Dm644 "$ROOT_DIR/packaging/systemd/aimen.service" /etc/systemd/system/aimen.service
systemctl daemon-reload
systemctl enable --now aimen
echo "Aimen installed and started via systemd (http://127.0.0.1:18780)"
