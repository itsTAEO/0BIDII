#!/usr/bin/env bash
# Build the ZimaOS bundle: dist/0bidii-zima.zip with 0bidii/app/0bidii-zima (a static Linux
# binary, web app built in) plus the compose file and README.
#
#   ./zimaos/package.sh              x86_64 (XNAS2 and most NAS boxes)
#   ./zimaos/package.sh aarch64      ARM boards (needs Docker with QEMU/binfmt, or a native ARM box)
#
# Uses a local musl toolchain if you have one (rustup target add x86_64-unknown-linux-musl,
# plus musl-gcc), otherwise builds inside the rust:alpine container with Docker or Podman.
set -euo pipefail

ARCH="${1:-x86_64}"
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
TARGET="$ARCH-unknown-linux-musl"
OUT="$ROOT/dist"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
cd "$ROOT"

BIN=""
if rustup target list --installed 2>/dev/null | grep -qx "$TARGET" && command -v musl-gcc >/dev/null; then
  echo "Building with the local $TARGET toolchain..."
  CC_x86_64_unknown_linux_musl=musl-gcc cargo build --release --locked -p obidii-zima --target "$TARGET"
  BIN="target/$TARGET/release/0bidii-zima"
else
  ENGINE="$(command -v docker || command -v podman || true)"
  if [ -z "$ENGINE" ]; then
    echo "Need either the $TARGET Rust target + musl-gcc, or Docker/Podman." >&2
    exit 1
  fi
  PLATFORM=linux/amd64
  [ "$ARCH" = "aarch64" ] && PLATFORM=linux/arm64
  echo "Building inside rust:alpine ($PLATFORM) with $(basename "$ENGINE")..."
  "$ENGINE" run --rm --platform "$PLATFORM" -v "$ROOT":/src:Z -w /src \
    -e CARGO_TARGET_DIR=/src/target/zima-$ARCH \
    docker.io/library/rust:1-alpine sh -c "apk add --no-cache musl-dev >/dev/null && cargo build --release --locked -p obidii-zima"
  BIN="target/zima-$ARCH/release/0bidii-zima"
fi

mkdir -p "$STAGE/0bidii/app" "$STAGE/0bidii/data" "$OUT"
install -m 0755 "$BIN" "$STAGE/0bidii/app/0bidii-zima"
cp "$HERE/docker-compose.yml" "$HERE/README.md" "$STAGE/0bidii/"
NAME="0bidii-zima.zip"
[ "$ARCH" != "x86_64" ] && NAME="0bidii-zima-$ARCH.zip"
rm -f "$OUT/$NAME"
command -v zip >/dev/null || { echo "Need zip (Fedora: sudo dnf install zip)." >&2; exit 1; }
(cd "$STAGE" && zip -qr "$OUT/$NAME" 0bidii)
echo "Built: $OUT/$NAME  ($(du -h "$BIN" | cut -f1) binary)"
