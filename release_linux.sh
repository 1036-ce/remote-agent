#!/usr/bin/env bash
# Build Linux release bundles and generate checksums.
set -euo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
DESKTOP_DIR="$ROOT_DIR/apps/desktop"
BUNDLE_DIR="$ROOT_DIR/target/release/bundle"

if ! command -v npm >/dev/null 2>&1; then
  echo "npm is required but was not found in PATH." >&2
  exit 1
fi

cd "$DESKTOP_DIR"
npm run tauri build

cd "$ROOT_DIR"
(
  cd "$BUNDLE_DIR"
  sha256sum deb/*.deb appimage/*.AppImage > SHA256SUMS
)

echo
echo "Linux bundles:"
ls -lh "$BUNDLE_DIR"/deb/*.deb "$BUNDLE_DIR"/appimage/*.AppImage
echo
echo "Checksums:"
cat "$BUNDLE_DIR/SHA256SUMS"
