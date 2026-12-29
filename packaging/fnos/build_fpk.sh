#!/bin/sh
set -eu

# Build an fnOS-compliant `.fpk` package for Aimen.
ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
CALLER_DIR="$(pwd)"
VERSION="${1:-0.1.0}"
BIN_PATH="${2:-$ROOT_DIR/target/release/aimen}"
OUT_FPK="${3:-$ROOT_DIR/aimen-${VERSION}.fpk}"

# Resolve relative paths against the caller's cwd (OUT_FPK is used after `cd` into the staging dir).
case "$BIN_PATH" in /*) ;; *) BIN_PATH="$CALLER_DIR/$BIN_PATH" ;; esac
case "$OUT_FPK" in /*) ;; *) OUT_FPK="$CALLER_DIR/$OUT_FPK" ;; esac
mkdir -p "$(dirname "$OUT_FPK")"

if [ ! -f "$BIN_PATH" ]; then
  echo "Binary not found at $BIN_PATH. Run 'cargo build --release' first." >&2
  exit 1
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

mkdir -p "$STAGE/app/bin" "$STAGE/app/manifests" "$STAGE/app/ui/images"
cp "$BIN_PATH" "$STAGE/app/bin/aimen"
chmod 755 "$STAGE/app/bin/aimen"
cp -r "$ROOT_DIR/manifests/"* "$STAGE/app/manifests/"
cp "$ROOT_DIR/config.example.toml" "$STAGE/app/config.example.toml"

python3 - <<'PY' "$STAGE/app/ui/images/icon_64.png" "$STAGE/app/ui/images/icon_256.png"
import sys
png = bytes([
    0x89,0x50,0x4E,0x47,0x0D,0x0A,0x1A,0x0A,0x00,0x00,0x00,0x0D,0x49,0x48,0x44,0x52,
    0x00,0x00,0x00,0x01,0x00,0x00,0x00,0x01,0x08,0x02,0x00,0x00,0x00,0x90,0x77,0x53,
    0xDE,0x00,0x00,0x00,0x0C,0x49,0x44,0x41,0x54,0x08,0xD7,0x63,0x38,0x53,0x9E,0x00,
    0x00,0x01,0x33,0x00,0xAE,0x99,0x3F,0x4A,0x78,0x00,0x00,0x00,0x00,0x49,0x45,0x4E,
    0x44,0xAE,0x42,0x60,0x82
])
for p in sys.argv[1:]:
    with open(p, "wb") as f:
        f.write(png)
PY

cat > "$STAGE/app/ui/config" <<'JSON'
{
  ".url": {
    "aimen.Application": {
      "title": "Aimen",
      "icon": "images/icon_{0}.png",
      "type": "iframe",
      "protocol": "http",
      "port": "18780",
      "url": "/",
      "allUsers": false
    }
  }
}
JSON

(cd "$STAGE/app" && tar -czf "$STAGE/app.tgz" bin manifests ui config.example.toml)
CHECKSUM="$(md5sum "$STAGE/app.tgz" | awk '{print $1}')"

mkdir -p "$STAGE/pkg/config" "$STAGE/pkg/cmd"
cp "$STAGE/app.tgz" "$STAGE/pkg/app.tgz"
cp "$STAGE/app/ui/images/icon_64.png" "$STAGE/pkg/ICON.PNG"
cp "$STAGE/app/ui/images/icon_256.png" "$STAGE/pkg/ICON_256.PNG"

cat > "$STAGE/pkg/manifest" <<EOF
appname = aimen
version = ${VERSION}
display_name = Aimen
desc = Modular AI Harness, Herdr, Guix/Nix, Dokploy & VNC Desktop Gateway
platform = x86
source = thirdparty
maintainer = aimen
desktop_uidir = ui
desktop_applaunchname = aimen.Application
checksum = ${CHECKSUM}
EOF

cat > "$STAGE/pkg/config/privilege" <<'JSON'
{
  "defaults": {
    "run-as": "package"
  }
}
JSON

printf '{}\n' > "$STAGE/pkg/config/resource"

cat > "$STAGE/pkg/cmd/main" <<'SH'
#!/bin/sh
PID_FILE="${TRIM_PKGVAR:-/tmp}/aimen.pid"
CFG_FILE="${TRIM_PKGVAR:-/tmp}/config.toml"
APP_DIR="${TRIM_APPDEST:-$(dirname "$0")/..}"

start() {
  [ -f "$CFG_FILE" ] || cp "$APP_DIR/config.example.toml" "$CFG_FILE"
  AIMEN_CONFIG="$CFG_FILE" nohup "$APP_DIR/bin/aimen" --config "$CFG_FILE" >/tmp/aimen.log 2>&1 &
  echo $! > "$PID_FILE"
}

stop() {
  if [ -f "$PID_FILE" ]; then
    kill "$(cat "$PID_FILE")" 2>/dev/null || true
    rm -f "$PID_FILE"
  fi
}

status() {
  if [ -f "$PID_FILE" ] && kill -0 "$(cat "$PID_FILE")" 2>/dev/null; then
    exit 0
  fi
  exit 3
}

case "$1" in
  start) start ;;
  stop) stop ;;
  status) status ;;
  *) exit 0 ;;
esac
SH

for script in install_init install_callback uninstall_init uninstall_callback upgrade_init upgrade_callback config_init config_callback; do
  printf '#!/bin/sh\nexit 0\n' > "$STAGE/pkg/cmd/$script"
done
chmod 755 "$STAGE/pkg/cmd/"*

(cd "$STAGE/pkg" && tar -czf "$OUT_FPK" manifest app.tgz ICON.PNG ICON_256.PNG config cmd)
echo "Built fnOS package: $OUT_FPK (app.tgz md5=$CHECKSUM)"
