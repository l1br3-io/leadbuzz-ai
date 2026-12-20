#!/usr/bin/env bash

# The connection target of `just e2e`, from DATABASE_URL.
#
# `just e2e` creates a scratch database with psql and starts the server on a
# URL of its own. Against the local socket psql needs nothing; against any
# other server psql and the server must be told the same target. Sourced, this
# script exports each of PGHOST, PGPORT, PGUSER, and PGPASSWORD that
# DATABASE_URL names and leaves the rest alone, so psql keeps its own default
# for them. Run directly, it prints the same assignments on one line; with
# --database NAME, it prints the URL of that database on DATABASE_URL's route.
#
# The URL is read as libpq reads it (checked against libpq 18.7): either
# scheme; an authority of user[:password]@host[:port], cut at the first @,
# with an IPv6 address in brackets; and a query whose host, port, user, and
# password parameters take the place of the authority's values, an empty one
# included, while a later duplicate takes the place of an earlier one. Every
# part is percent-decoded; an invalid escape is refused, as libpq refuses it.
#
# The script sets no shell options: the recipe that sources it keeps its own.

# Where the server runs with DATABASE_URL unset: the dev machine's socket.
DEFAULT_URL='postgres:///leadbuzz_dev?host=/var/run/postgresql'
URL_RE='^(postgres(ql)?)://([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$'

refuse() {
    printf 'scripts/e2e-pg-env.sh: %s\n' "$*" >&2
    return 1
}

# Sets $decoded to $1 with its percent-escapes decoded. Fails on an invalid one.
decode() {
    local rest=$1 part
    decoded=''
    while [[ "$rest" == *%* ]]; do
        part=${rest%%%*}
        decoded+=${part//\\/\\\\}
        rest=${rest:${#part}}
        rest=${rest#%}
        [[ "$rest" =~ ^([0-9A-Fa-f]{2})(.*)$ ]] || return 1
        printf -v part '\\x%s' "${BASH_REMATCH[1]}"
        decoded+=$part
        rest=${BASH_REMATCH[2]}
    done
    decoded+=${rest//\\/\\\\}
    printf -v decoded '%b' "$decoded"
}

# Splits $1 into scheme, authority, and query (without its ?). Fails when it
# is not a connection URL.
split_url() {
    [[ "$1" =~ $URL_RE ]] || return 1
    scheme=${BASH_REMATCH[1]}
    authority=${BASH_REMATCH[3]}
    query=${BASH_REMATCH[5]-}
    query=${query#\?}
}

# Sets pg_host, pg_port, pg_user, and pg_password: each is empty when
# DATABASE_URL names nothing for it.
derive() {
    local url userinfo hostport rest params param name
    pg_host='' pg_port='' pg_user='' pg_password=''
    url=${DATABASE_URL:-}
    if [[ -z "$url" ]]; then return 0; fi
    split_url "$url" ||
        refuse 'DATABASE_URL is not a URL: it must start with postgres:// or postgresql://' || return

    userinfo=''
    if [[ "$authority" == *@* ]]; then
        userinfo=${authority%%@*}
        hostport=${authority#*@}
    else
        hostport=$authority
    fi
    pg_user=${userinfo%%:*}
    if [[ "$userinfo" == *:* ]]; then pg_password=${userinfo#*:}; fi
    if [[ "$hostport" == \[*\]* ]]; then
        pg_host=${hostport#\[}
        pg_host=${pg_host%%\]*}
        rest=${hostport#*\]}
        pg_port=${rest#:}
    else
        pg_host=${hostport%%:*}
        if [[ "$hostport" == *:* ]]; then pg_port=${hostport#*:}; fi
    fi

    if [[ -n "$query" ]]; then
        IFS='&' read -r -a params <<<"$query"
        for param in "${params[@]}"; do
            [[ -n "$param" && "$param" == *=* ]] ||
                refuse 'DATABASE_URL has an empty query parameter, or one without a value' || return
            name=${param%%=*}
            case $name in
                host) pg_host=${param#*=} ;;
                port) pg_port=${param#*=} ;;
                user) pg_user=${param#*=} ;;
                password) pg_password=${param#*=} ;;
            esac
        done
    fi

    for name in pg_host pg_port pg_user pg_password; do
        decode "${!name}" || refuse 'DATABASE_URL carries an invalid percent escape' || return
        printf -v "$name" '%s' "$decoded"
    done
}

# Prints the URL of database $1 on DATABASE_URL's route: the same scheme,
# authority, and query, with the database named in the path. A dbname
# parameter is left out of the query: libpq would prefer it to the path.
url_for() {
    local param
    local -a kept=()
    split_url "${DATABASE_URL:-$DEFAULT_URL}" ||
        refuse 'DATABASE_URL is not a URL: it must start with postgres:// or postgresql://' || return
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
    printf '%s://%s/%s%s\n' "$scheme" "$authority" "$1" "$query"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    case "${1:-}" in
        --database)
            [[ "${2:-}" =~ ^[A-Za-z0-9_]+$ ]] ||
                refuse 'usage: scripts/e2e-pg-env.sh [--database NAME], NAME of letters, digits, and underscores' || exit $?
            url_for "$2" || exit $?
            ;;
        '')
            derive || exit $?
            line=''
            if [[ -n "$pg_host" ]]; then line+="PGHOST=$pg_host "; fi
            if [[ -n "$pg_port" ]]; then line+="PGPORT=$pg_port "; fi
            if [[ -n "$pg_user" ]]; then line+="PGUSER=$pg_user "; fi
            if [[ -n "$pg_password" ]]; then line+="PGPASSWORD=$pg_password "; fi
            [[ -z "$line" ]] || printf '%s\n' "${line% }"
            ;;
        *)
            refuse "unknown argument '$1': only --database is allowed" || exit $?
            ;;
    esac
else
    derive || return $?
    if [[ -n "$pg_host" ]]; then export PGHOST="$pg_host"; fi
    if [[ -n "$pg_port" ]]; then export PGPORT="$pg_port"; fi
    if [[ -n "$pg_user" ]]; then export PGUSER="$pg_user"; fi
    if [[ -n "$pg_password" ]]; then export PGPASSWORD="$pg_password"; fi
    return 0
fi
