#!/bin/bash
# Rebuilds the bundled aria2c sidecar for macOS from the official aria2 source.
#
# The result uses the macOS system libraries only (zlib, libc++, AppleTLS), so
# the app runs on any Mac, with no file installed by Homebrew.
#
# Usage: scripts/build-aria2.sh [version]      (default: 1.37.0)
# Then rebuild the app with: npx tauri build
set -euo pipefail

VERSION="${1:-1.37.0}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

case "$(uname -m)" in
  arm64) TRIPLE=aarch64-apple-darwin ;;
  x86_64) TRIPLE=x86_64-apple-darwin ;;
  *)
    echo "Architecture non prise en charge : $(uname -m)" >&2
    exit 1
    ;;
esac

echo "==> aria2 $VERSION pour $TRIPLE"
URL="https://github.com/aria2/aria2/releases/download/release-$VERSION/aria2-$VERSION.tar.bz2"
curl -sSL --fail -o "$WORK/aria2.tar.bz2" "$URL"
tar xjf "$WORK/aria2.tar.bz2" -C "$WORK"
cd "$WORK/aria2-$VERSION"

# No Homebrew library and no translation: the options below are the ones
# written in THIRD-PARTY.md. Keep the two in sync.
./configure \
  --disable-nls \
  --without-openssl \
  --without-libssh2 \
  --without-libcares \
  --without-sqlite3 \
  --without-libxml2 \
  --without-gnutls \
  --without-libnettle \
  --without-libgmp \
  --without-libgcrypt

make -j"$(sysctl -n hw.ncpu)"

[ -x src/aria2c ] || { echo "échec : src/aria2c n'a pas été produit" >&2; exit 1; }

# A Homebrew path here means the app would not start on another Mac.
if otool -L src/aria2c | grep -q /opt/homebrew; then
  echo "échec : le binaire dépend encore de Homebrew" >&2
  otool -L src/aria2c >&2
  exit 1
fi

BINARIES="$ROOT/src-tauri/binaries"
mkdir -p "$BINARIES"
install -m 755 src/aria2c "$BINARIES/aria2c-$TRIPLE"
echo "==> écrit : src-tauri/binaries/aria2c-$TRIPLE"
otool -L "$BINARIES/aria2c-$TRIPLE" | tail -n +2
"$BINARIES/aria2c-$TRIPLE" --version | sed -n '1p;/^Libraries/p'
