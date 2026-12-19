set shell := ["bash", "-euo", "pipefail", "-c"]
set quiet
set positional-arguments

[private]
quietly *cmd:
    #!/usr/bin/env bash
    set -euo pipefail
    out=$(mktemp)
    trap 'rm -f "$out"' EXIT
    if "$@" >"$out" 2>&1; then
        exit 0
    else
        status=$?
        cat "$out" >&2
        exit "$status"
    fi

[private]
_run-rust-filter path:
    #!/usr/bin/env bash
    set -euo pipefail
    args=$(scripts/cargo-test-args.sh "$1")
    read -ra cargo_args <<< "$args"
    list_out=$(mktemp)
    trap 'rm -f "$list_out"' EXIT
    if ! cargo test --manifest-path server/Cargo.toml "${cargo_args[@]}" -- --list >"$list_out" 2>&1; then
        cat "$list_out" >&2
        echo "error: no tests matched '$1'" >&2
        exit 1
    fi
    if ! grep -q ': test$' "$list_out"; then
        echo "error: no tests matched '$1' (filter: $args)" >&2
        exit 1
    fi
    just quietly cargo test --manifest-path server/Cargo.toml "${cargo_args[@]}"

check: fmt-check clippy test size-check docs-check

fmt path="":
    #!/usr/bin/env bash
    set -euo pipefail
    path="$1"
    if [[ -z "$path" ]]; then
        just quietly cargo fmt --manifest-path server/Cargo.toml --all
    elif [[ -f "$path" && "$path" == *.rs ]]; then
        just quietly rustfmt --edition 2024 "$path"
    elif [[ -d "$path" ]]; then
        just quietly bash -euo pipefail -c '
            found=0
            while IFS= read -r -d "" f; do
                found=1
                rustfmt --edition 2024 "$f"
            done < <(find "$1" -name "*.rs" -type f -print0)
            if [[ "$found" -eq 0 ]]; then
                echo "error: no .rs files found under '\''$1'\''" >&2
                exit 1
            fi
        ' _ "$path"
    else
        echo "error: cannot format '$path' (not a .rs file or directory)" >&2
        exit 1
    fi

fmt-check:
    just quietly cargo fmt --manifest-path server/Cargo.toml --all -- --check

clippy:
    just quietly cargo clippy --manifest-path server/Cargo.toml --all-targets --all-features -- -D warnings

test *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ $# -eq 0 ]]; then
        just quietly cargo test --manifest-path server/Cargo.toml
    elif [[ "$1" == "--" ]]; then
        just quietly cargo test --manifest-path server/Cargo.toml "$@"
    elif [[ $# -eq 1 ]]; then
        just _run-rust-filter "$1"
    else
        echo "error: expected 0 or 1 path argument (or -- <cargo test args>)" >&2
        exit 2
    fi

size-check:
    just quietly scripts/size-check.sh

docs-check:
    just quietly node scripts/docs-check.mjs
