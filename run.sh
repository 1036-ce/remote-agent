#!/usr/bin/env bash
# Remote Agent desktop launcher.
#
# Usage:
#   ./run.sh           Build if needed, then launch the app.
#   ./run.sh --build   Force a fresh debug build, then launch.
#   ./run.sh --dev     Run in Tauri development mode with hot reload.
#   ./run.sh --help    Show this help.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DESKTOP_DIR="$ROOT_DIR/apps/desktop"
BIN="$ROOT_DIR/target/debug/remote-agent-desktop"
MODE="run"

usage() {
  cat <<'EOF'
Usage: ./run.sh [--build|--dev]

  (no option)  Build the app if the debug binary is missing, then launch it.
  --build      Force a debug build, then launch it.
  --dev        Launch through `npm run tauri dev` with hot reload.
  --help       Show this help.
EOF
}

require_display() {
  if [[ -z "${DISPLAY:-}" && -z "${WAYLAND_DISPLAY:-}" ]]; then
    echo "No graphical display detected (DISPLAY / WAYLAND_DISPLAY are unset)." >&2
    exit 1
  fi
}

for arg in "$@"; do
  case "$arg" in
    --build) MODE="build" ;;
    --dev) MODE="dev" ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if ! command -v npm >/dev/null 2>&1; then
  echo "npm is required but was not found in PATH." >&2
  exit 1
fi

if [[ ! -d "$DESKTOP_DIR/node_modules" ]]; then
  echo "Installing frontend dependencies..."
  if [[ -f "$DESKTOP_DIR/package-lock.json" ]]; then
    (cd "$DESKTOP_DIR" && npm ci)
  else
    (cd "$DESKTOP_DIR" && npm install)
  fi
fi

# Work around blank-window issues on some Linux/X11 WebKit setups.
export WEBKIT_DISABLE_COMPOSITING_MODE="${WEBKIT_DISABLE_COMPOSITING_MODE:-1}"
export WEBKIT_DISABLE_DMABUF_RENDERER="${WEBKIT_DISABLE_DMABUF_RENDERER:-1}"

if [[ "$MODE" == "dev" ]]; then
  require_display
  echo "Starting Remote Agent in Tauri dev mode..."
  cd "$DESKTOP_DIR"
  exec npm run tauri dev
fi

if [[ "$MODE" == "build" || ! -x "$BIN" ]]; then
  echo "Building Remote Agent (debug)..."
  (cd "$DESKTOP_DIR" && npm run tauri build -- --debug --no-bundle)
fi

if [[ ! -x "$BIN" ]]; then
  echo "Build succeeded but the binary was not found: $BIN" >&2
  exit 1
fi

require_display
echo "Launching Remote Agent..."
cd "$ROOT_DIR"
exec "$BIN"
