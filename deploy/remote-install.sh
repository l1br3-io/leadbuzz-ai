#!/usr/bin/env bash

# Runs on the server, as root: swaps leadbuzz.new in, restarts the service,
# and rolls back when the new binary does not answer its health check.
#
#   remote-install.sh [binary] [health-url]
#
# Every command it calls and every path it writes is a variable with its
# production default, overridable from the environment, so the self-test can
# run it against a throwaway tree with fake commands on PATH.
set -euo pipefail

BINARY="${1:-/opt/leadbuzz/leadbuzz}"
HEALTH_URL="${2:-http://127.0.0.1:8080/healthz}"
NEW="$BINARY.new"
PREV="$BINARY.prev"
LOCK="$BINARY.lock"
UNIT=leadbuzz.service
HEALTH_ATTEMPTS=30

FLOCK="${FLOCK:-flock}"
MV="${MV:-mv}"
SYSTEMCTL="${SYSTEMCTL:-systemctl}"
CURL="${CURL:-curl}"
SLEEP="${SLEEP:-sleep}"
JOURNALCTL="${JOURNALCTL:-journalctl}"

# Refuses while another deploy holds the lock. This process holds the lock
# until it exits.
take_lock() {
    exec 9>>"$LOCK"
    if ! "$FLOCK" -n 9; then
        echo "remote-install: another deploy holds $LOCK; nothing was changed" >&2
        exit 1
    fi
}

# Keeps the old binary as .prev and moves the new one into its place.
swap_binary() {
    "$MV" "$BINARY" "$PREV"
    "$MV" "$NEW" "$BINARY"
}

restart_app() {
    "$SYSTEMCTL" restart "$UNIT"
}

# Polls the health URL once a second, HEALTH_ATTEMPTS times at most.
wait_for_health() {
    local attempt
    for ((attempt = 1; attempt <= HEALTH_ATTEMPTS; attempt++)); do
        if "$CURL" -fsS -o /dev/null --max-time 2 "$HEALTH_URL"; then
            return 0
        fi
        "$SLEEP" 1
    done
    return 1
}

# Puts the previous binary back and restarts it first, so a failing journal
# lookup cannot leave the service down. Then prints the last 40 journal lines
# and exits non-zero.
roll_back() {
    echo "remote-install: the new binary did not answer $HEALTH_URL; rolling back" >&2
    "$MV" "$PREV" "$BINARY"
    restart_app
    "$JOURNALCTL" -u "$UNIT" -n 40 --no-pager
    exit 1
}

take_lock
swap_binary
restart_app
wait_for_health || roll_back
