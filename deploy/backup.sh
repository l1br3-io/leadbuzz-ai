#!/usr/bin/env bash

# Runs on the server, as the backup user, from leadbuzz-backup.service every
# night: dumps the database, copies the dump to the offsite remote, prunes the
# local dumps, and, when a dead man's URL is set, requests it. The first step
# that fails ends the run with a non-zero exit; nothing after it runs, and the
# dead man hears nothing.
#
# The settings arrive in the environment. systemd reads /etc/leadbuzz/backup.env
# as root, since that file is root-only, and hands its lines to this script. No
# script opens that file.
#
#   LEADBUZZ_DATABASE_URL   the database to dump, as a URL
#   BACKUP_RCLONE_REMOTE    the offsite remote, as named in rclone.conf
#   BACKUP_PING_URL         optional: requested once after a successful run
#
# The commands are the real ones, called by name: the self-test runs this
# script for real against the dev database. Only the two paths below are
# overridable, so that run can keep its files in a temporary directory.
set -euo pipefail

: "${LEADBUZZ_DATABASE_URL:?LEADBUZZ_DATABASE_URL must be set: the database to dump, as a URL}"
: "${BACKUP_RCLONE_REMOTE:?BACKUP_RCLONE_REMOTE must be set: the offsite remote, as named in rclone.conf}"

DUMP_DIR="${DUMP_DIR:-/var/backups/leadbuzz}"
RCLONE_CONF="${RCLONE_CONF:-/var/lib/leadbuzz-backup/rclone.conf}"
KEEP_DAYS=7

# Set by dump: the file name of this run's dump.
dump_name=''

# A dump holds the whole database.
umask 077

# Dumps the database to a file named for the moment of the run, in UTC. A
# pg_dump that cannot connect leaves an empty file behind, so a failed dump is
# removed: the directory holds readable dumps only.
dump() {
    dump_name="leadbuzz-$(date -u +%Y%m%d-%H%M%S).dump"
    if ! pg_dump --no-password --format=custom --file="$DUMP_DIR/$dump_name" "$LEADBUZZ_DATABASE_URL"; then
        rm -f "${DUMP_DIR:?}/$dump_name"
        return 1
    fi
}

# Copies the dump to the root of the offsite remote and reads the listing
# back, which has to name it.
copy_offsite() {
    local listed
    rclone --config "$RCLONE_CONF" copy "$DUMP_DIR/$dump_name" "$BACKUP_RCLONE_REMOTE:"
    listed=$(rclone --config "$RCLONE_CONF" lsf "$BACKUP_RCLONE_REMOTE:")
    grep -qxF -- "$dump_name" <<<"$listed" || {
        echo "backup: the remote '$BACKUP_RCLONE_REMOTE' does not list $dump_name" >&2
        return 1
    }
}

# Deletes the local dumps older than KEEP_DAYS, and nothing else: not a newer
# dump, not a file that is not a dump. find counts whole 24-hour periods, so
# +7 deletes a dump from its eighth day on. The offsite copies are kept by the
# bucket's own lifecycle rule.
prune() {
    find "$DUMP_DIR" -maxdepth 1 -type f -name 'leadbuzz-*.dump' -mtime +"$KEEP_DAYS" -delete
}

# Requests the dead man's URL, once. A URL that is not set, or is empty, means
# no monitoring is wanted: nothing is requested.
ping() {
    [[ -n "${BACKUP_PING_URL:-}" ]] || return 0
    curl --silent --show-error --fail --output /dev/null --max-time 10 "$BACKUP_PING_URL"
}

dump
copy_offsite
prune
ping

echo "backup: $dump_name copied to '$BACKUP_RCLONE_REMOTE'"
