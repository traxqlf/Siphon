#!/bin/bash
# Checks that the packaged app really carries the files Tauri must copy into it:
# the notices, the GPL text, the source archive of aria2, and whatever else
# "bundle.resources" lists. Run it after `tauri build`, or use `npm run release`,
# which builds and then runs this check.
#
# Usage: scripts/check-bundle.sh [folder]
#   macOS, no argument: the newest .app built in src-tauri/target
#   Windows: the folder that holds Siphon.exe (the install folder)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONFIG="$ROOT/src-tauri/tauri.conf.json"

# The expected files come from the configuration, not from this script: a
# renamed resource or a new aria2 version needs no change here.
resources() {
  node -e '
    const conf = require(process.argv[1]);
    const res = (conf.bundle && conf.bundle.resources) || {};
    for (const dest of Array.isArray(res) ? res : Object.values(res)) {
      console.log(dest);
    }
  ' "$CONFIG"
}

APP=""
if [ $# -ge 1 ]; then
  DIR="${1%/}"
  if [ -d "$DIR/Contents/Resources" ]; then
    APP="$DIR"
    DIR="$DIR/Contents/Resources" # an installed macOS app
  fi
elif [ "$(uname -s)" = "Darwin" ]; then
  APP="$(ls -dt "$ROOT"/src-tauri/target/*/bundle/macos/*.app 2>/dev/null | head -1)"
  if [ -z "$APP" ]; then
    echo "aucune app construite : lancez d'abord npx tauri build" >&2
    exit 1
  fi
  DIR="$APP/Contents/Resources"
else
  echo "sous ce système, indiquez le dossier de Siphon.exe :" >&2
  echo "  scripts/check-bundle.sh <dossier>" >&2
  exit 1
fi

echo "==> paquet : $DIR"
missing=0
count=0
while IFS= read -r file; do
  [ -n "$file" ] || continue
  count=$((count + 1))
  target="$DIR/$file"
  if [ -s "$target" ]; then
    echo "ok : $file ($(($(wc -c < "$target") / 1024)) Ko)"
  else
    echo "MANQUE ou vide : $file" >&2
    missing=1
  fi
done < <(resources)

if [ "$count" -eq 0 ]; then
  echo "échec : \"bundle.resources\" ne liste aucun fichier dans $CONFIG" >&2
  exit 1
fi
if [ "$missing" -ne 0 ]; then
  echo "échec : le paquet ne contient pas les fichiers de licence" >&2
  exit 1
fi
echo "==> paquet conforme ($count fichiers)"

if [ "$(uname -s)" = "Darwin" ] && [ -n "$APP" ] && command -v codesign >/dev/null 2>&1; then
  echo "==> signature : $APP"
  if ! codesign --verify --deep --strict "$APP"; then
    echo "échec : la signature de l'app n'est pas valide" >&2
    exit 1
  fi
  echo "ok : signature valide"
fi
