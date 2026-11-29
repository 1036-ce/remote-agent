#!/usr/bin/env bash

set -euo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT_DIR"

if [[ -f "$ROOT_DIR/.env" ]]; then
  set -a
  # shellcheck disable=SC1091
  source "$ROOT_DIR/.env"
  set +a
fi

: "${REMOTE_AGENT_SSH_HOST:?Set REMOTE_AGENT_SSH_HOST to the SSH host}"
: "${REMOTE_AGENT_SSH_USER:?Set REMOTE_AGENT_SSH_USER to the SSH user}"
: "${REMOTE_AGENT_SSH_KEY:?Set REMOTE_AGENT_SSH_KEY to the private key path}"

HOST="$REMOTE_AGENT_SSH_HOST"
PORT="${REMOTE_AGENT_SSH_PORT:-22}"
KEY_PATH="$REMOTE_AGENT_SSH_KEY"
KNOWN_HOSTS_PATH="${REMOTE_AGENT_SSH_KNOWN_HOSTS:-$HOME/.ssh/known_hosts}"

if [[ ! -f "$KEY_PATH" ]]; then
  echo "Private key not found: $KEY_PATH" >&2
  exit 1
fi

if [[ ! -f "$KNOWN_HOSTS_PATH" ]]; then
  echo "known_hosts not found: $KNOWN_HOSTS_PATH" >&2
  exit 1
fi

KNOWN_HOSTS_ENTRY="$HOST"
if [[ "$PORT" != "22" ]]; then
  KNOWN_HOSTS_ENTRY="[$HOST]:$PORT"
fi

if ! ssh-keygen -F "$KNOWN_HOSTS_ENTRY" -f "$KNOWN_HOSTS_PATH" >/dev/null 2>&1; then
  echo "No known_hosts entry for $KNOWN_HOSTS_ENTRY." >&2
  echo "Verify the host key, then add it to $KNOWN_HOSTS_PATH." >&2
  exit 1
fi

export REMOTE_AGENT_SSH_HOST="$HOST"
export REMOTE_AGENT_SSH_USER
export REMOTE_AGENT_SSH_KEY="$KEY_PATH"
export REMOTE_AGENT_SSH_PORT="$PORT"
export REMOTE_AGENT_SSH_KNOWN_HOSTS="$KNOWN_HOSTS_PATH"

cargo test -p ssh-core --test vps -- --ignored --nocapture
cargo test -p task-manager --test vps_tasks -- --ignored --nocapture
cargo test -p remote-mcp --test vps_mcp -- --ignored --nocapture
