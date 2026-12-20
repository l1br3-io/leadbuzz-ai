#!/usr/bin/env bash

# Runs on the server, as root: installs the unit, timer, and Caddyfile it
# ships with, swaps leadbuzz.new in, restarts the service, and rolls back
# when the new binary does not answer its health check.
#
#   DOMAIN=<domain> remote-install.sh [binary] [health-url]
#
# The unit files and the Caddyfile template are read from the directory this
# script sits in. Every command it calls and every path it writes is a variable
# with its production default, overridable from the environment, so the
# self-test can run it against a throwaway tree with fake commands on PATH.
set -euo pipefail

BINARY="${1:-/opt/leadbuzz/leadbuzz}"
HEALTH_URL="${2:-http://127.0.0.1:8080/healthz}"
NEW="$BINARY.new"
PREV="$BINARY.prev"
LOCK="$BINARY.lock"
UNIT=leadbuzz.service
UNIT_FILES=(leadbuzz.service leadbuzz-backup.service leadbuzz-backup.timer)
HEALTH_ATTEMPTS=30

STAGING_DIR="${STAGING_DIR:-$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")}"
UNIT_DIR="${UNIT_DIR:-/etc/systemd/system}"
CADDYFILE="${CADDYFILE:-/etc/caddy/Caddyfile}"
: "${DOMAIN:?DOMAIN must be set: the name the Caddyfile is rendered for}"

FLOCK="${FLOCK:-flock}"
MV="${MV:-mv}"
RM="${RM:-rm}"
SYSTEMCTL="${SYSTEMCTL:-systemctl}"
INSTALL="${INSTALL:-install}"
CMP="${CMP:-cmp}"
CADDY="${CADDY:-caddy}"
CURL="${CURL:-curl}"
SLEEP="${SLEEP:-sleep}"
JOURNALCTL="${JOURNALCTL:-journalctl}"

# 1 when the last install step replaced its file, and 0 when it found the
# same bytes already there.
CHANGED=0

# Refuses while another deploy holds the lock. This process holds the lock
# until it exits.
take_lock() {
    exec 9>>"$LOCK"
    if ! "$FLOCK" -n 9; then
        echo "remote-install: another deploy holds $LOCK; nothing was changed" >&2
        exit 1
    fi
}

# Copies $1 to $2 with mode $3, unless $2 already holds the same bytes. The
# copy lands beside $2 first, so $2 is only ever replaced whole.
install_unless_unchanged() {
    local src=$1 dest=$2 mode=$3
    "$INSTALL" -m "$mode" "$src" "$dest.new"
    CHANGED=1
    if "$CMP" -s "$dest.new" "$dest"; then
        "$RM" -f "$dest.new"
        CHANGED=0
    else
        "$MV" -f "$dest.new" "$dest"
    fi
}

# Installs the unit and timer files, and has systemd read them again when one
# of them changed.
install_units() {
    local name changed=0
    for name in "${UNIT_FILES[@]}"; do
        install_unless_unchanged "$STAGING_DIR/$name" "$UNIT_DIR/$name" 0644
        changed=$((changed + CHANGED))
    done
    if [[ "$changed" -gt 0 ]]; then
        "$SYSTEMCTL" daemon-reload
    fi
}

# Renders the template for $DOMAIN beside the Caddyfile as its .new, and
# removes that again when the installed Caddyfile already holds those bytes.
render_caddyfile() {
    local content
    content=$(<"$STAGING_DIR/Caddyfile.template")
    "$INSTALL" -m 0644 /dev/null "$CADDYFILE.new"
    printf '%s\n' "${content//__DOMAIN__/$DOMAIN}" >"$CADDYFILE.new"
    CHANGED=1
    if "$CMP" -s "$CADDYFILE.new" "$CADDYFILE"; then
        "$RM" -f "$CADDYFILE.new"
        CHANGED=0
    fi
}

# Installs the Caddyfile rendered for $DOMAIN when it differs from the
# installed one. A rendering that does not validate is not installed.
install_caddyfile() {
    render_caddyfile
    if [[ "$CHANGED" -eq 0 ]]; then
        return 0
    fi
    if ! "$CADDY" validate --config "$CADDYFILE.new" --adapter caddyfile; then
        echo "remote-install: the Caddyfile rendered for $DOMAIN failed caddy validate; it was not installed" >&2
        "$RM" -f "$CADDYFILE.new"
        exit 1
    fi
    "$MV" -f "$CADDYFILE.new" "$CADDYFILE"
    "$CADDY" reload --config "$CADDYFILE" --adapter caddyfile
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
install_units
install_caddyfile
swap_binary
restart_app
wait_for_health || roll_back
