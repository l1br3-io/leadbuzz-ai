#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
    echo "usage: $0 <path-or-filter>" >&2
    exit 2
fi

raw=$1
path=${raw#./}
path=${path%/}

if [[ "$path" == "server/tests" ]]; then
    printf '%s\n' "--test *"
    exit 0
fi

if [[ "$path" =~ ^server/tests/([^/]+)\.rs$ ]]; then
    printf '%s\n' "--test ${BASH_REMATCH[1]}"
    exit 0
fi

if [[ "$path" =~ ^server/tests/([^/]+)/main\.rs$ ]]; then
    printf '%s\n' "--test ${BASH_REMATCH[1]}"
    exit 0
fi

if [[ "$path" == "server/src/lib.rs" ]]; then
    printf '%s\n' "--lib"
    exit 0
fi

if [[ "$path" == "server/src/main.rs" ]]; then
    printf '%s\n' "--bin leadbuzz"
    exit 0
fi

if [[ "$path" == server/src/* ]]; then
    rel=${path#server/src/}
    rel=${rel%.rs}
    rel=${rel%/mod}
    rel=${rel#/}
    rel=${rel%/}
    if [[ -z "$rel" ]]; then
        echo "error: cannot derive module filter from '$raw'" >&2
        exit 2
    fi
    module=${rel//\//::}
    printf '%s::\n' "$module"
    exit 0
fi

if [[ "$path" != */* && "$path" != *.rs ]]; then
    printf '%s\n' "$path"
    exit 0
fi

echo "error: unsupported Rust test path '$raw'" >&2
exit 2
