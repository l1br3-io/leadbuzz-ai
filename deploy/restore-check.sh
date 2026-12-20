#!/usr/bin/env bash

# Runs on the server, as the backup user, right after backup.sh, from the same
# unit: restores the newest dump into a scratch database, compares it with the
# live database, and drops the scratch database. One line a comparison, as
# scripts/deploy.sh --verify prints its report; a line that differs starts with
# FAIL and makes the exit non-zero. The scratch database is dropped whatever
# ends the run.
#
# The setting arrives in the environment, from /etc/leadbuzz/backup.env by way
# of systemd, as for backup.sh:
#
#   LEADBUZZ_DATABASE_URL   the live database, as a URL. The scratch database
#                           is created on its server, on the same route.
#
# The commands are the real ones, called by name: the self-test runs this
# script for real. Only the dump directory is overridable, so that run can
# keep its files in a temporary directory.
set -euo pipefail

: "${LEADBUZZ_DATABASE_URL:?LEADBUZZ_DATABASE_URL must be set: the live database, as a URL}"

DUMP_DIR="${DUMP_DIR:-/var/backups/leadbuzz}"
SCRATCH_DB=leadbuzz_restore_check
URL_RE='^(postgres(ql)?)://([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$'

# 1 from when this run creates the scratch database until it drops it.
scratch_created=0

# Runs the SQL statement $2 on the database at URL $1 and prints what it
# returns. A statement that fails fails the call.
sql() {
    psql --no-password "$1" -At -q -v ON_ERROR_STOP=1 -c "$2"
}

# Drops the scratch database, then exits with the status the run ended on. A
# drop that fails turns a run that was exiting 0 into one that exits 1: the
# database must not stay.
# The EXIT trap alone runs finish, and shellcheck does not follow a trap when
# it decides which functions are reached.
# shellcheck disable=SC2317
finish() {
    local status=$?
    if [[ "$scratch_created" -eq 1 ]]; then
        if sql "$LEADBUZZ_DATABASE_URL" "drop database \"$SCRATCH_DB\" with (force)" >/dev/null; then
            scratch_created=0
        else
            echo "restore-check: the scratch database $SCRATCH_DB could not be dropped" >&2
            status=1
        fi
    fi
    exit "$status"
}
trap finish EXIT

# Prints "row" for 1 and "rows" for any other count.
row_word() {
    if [[ "$1" -eq 1 ]]; then echo row; else echo rows; fi
}

# Prints the URL of the scratch database: the live database's URL with
# SCRATCH_DB where it names the database. A dbname parameter is left out of the
# query, since libpq would prefer it to the path. The URL is read as
# scripts/e2e-pg-env.sh reads it; that script stays on the dev machine, so this
# one carries its own copy of the reading.
scratch_url() {
    local query param
    local -a params kept=()
    if ! [[ "$LEADBUZZ_DATABASE_URL" =~ $URL_RE ]]; then
        echo "restore-check: LEADBUZZ_DATABASE_URL is not a URL: it must start with postgres:// or postgresql://" >&2
        return 1
    fi
    query=${BASH_REMATCH[5]-}
    query=${query#\?}
    if [[ -n "$query" ]]; then
        IFS='&' read -r -a params <<<"$query"
        for param in "${params[@]}"; do
            if [[ -n "$param" && "$param" != dbname=* ]]; then kept+=("$param"); fi
        done
    fi
    query=''
    for param in "${kept[@]}"; do query+="&$param"; done
    query=${query#&}
    if [[ -n "$query" ]]; then query="?$query"; fi
    printf '%s://%s/%s%s\n' "${BASH_REMATCH[1]}" "${BASH_REMATCH[3]}" "$SCRATCH_DB" "$query"
}

# Prints, for the database at URL $1, a line a table in public: the table's
# name, a tab, and its row count. The first statement writes one count
# statement a table, and \gexec runs them.
counts() {
    psql --no-password "$1" -At -q -F "$(printf '\t')" -v ON_ERROR_STOP=1 <<'SQL'
select format('select %L, count(*) from %I.%I;', table_name, table_schema, table_name)
from information_schema.tables
where table_schema = 'public' and table_type = 'BASE TABLE'
order by table_name
\gexec
SQL
}

# 1. The newest dump, by modification time, as the server report picks it.
newest=$(find "$DUMP_DIR" -maxdepth 1 -type f -name 'leadbuzz-*.dump' -printf '%T@ %f\n' | sort -rn | head -n 1 | cut -d' ' -f2-)
if [[ -z "$newest" ]]; then
    echo "restore-check: no dump in $DUMP_DIR" >&2
    exit 1
fi
echo "restore-check: newest dump $newest"

# 2. The scratch database, from template0 so that it holds what the restore
#    puts there and nothing else, and the dump restored into it.
sql "$LEADBUZZ_DATABASE_URL" "create database \"$SCRATCH_DB\" template template0" >/dev/null
scratch_created=1
scratch=$(scratch_url)
pg_restore --no-password --no-owner --no-acl --exit-on-error --dbname="$scratch" "$DUMP_DIR/$newest"

# 3. The comparison with the live database. differences is the exit status.
differences=0
live_migration=$(sql "$LEADBUZZ_DATABASE_URL" 'select max(version) from _sqlx_migrations')
dump_migration=$(sql "$scratch" 'select max(version) from _sqlx_migrations')
if [[ "$dump_migration" == "$live_migration" ]]; then
    echo "ok   latest migration: $live_migration in the dump and live"
else
    echo "FAIL latest migration: the dump has $dump_migration, the live database has $live_migration"
    differences=1
fi

# The counts are read before any is compared, so a database that cannot be
# read ends the run instead of leaving a table out.
live_counts=$(counts "$LEADBUZZ_DATABASE_URL")
dump_counts=$(counts "$scratch")
declare -A live_rows dump_rows
while IFS=$'\t' read -r table rows; do live_rows[$table]=$rows; done <<<"$live_counts"
while IFS=$'\t' read -r table rows; do dump_rows[$table]=$rows; done <<<"$dump_counts"

if ((${#live_rows[@]} + ${#dump_rows[@]} > 0)); then
    while IFS= read -r table; do
        if [[ -z "${live_rows[$table]+x}" ]]; then
            echo "FAIL $table: in the dump, not in the live database"
            differences=1
        elif [[ -z "${dump_rows[$table]+x}" ]]; then
            echo "FAIL $table: in the live database, not in the dump"
            differences=1
        elif [[ "${live_rows[$table]}" != "${dump_rows[$table]}" ]]; then
            echo "FAIL $table: the dump has ${dump_rows[$table]} $(row_word "${dump_rows[$table]}"), the live database has ${live_rows[$table]} $(row_word "${live_rows[$table]}")"
            differences=1
        else
            echo "ok   $table: ${live_rows[$table]} $(row_word "${live_rows[$table]}") in the dump and live"
        fi
    done < <(printf '%s\n' "${!live_rows[@]}" "${!dump_rows[@]}" | sort -u)
fi

exit "$differences"
