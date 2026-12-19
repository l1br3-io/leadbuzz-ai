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

[private]
_run-web-filter path:
    #!/usr/bin/env bash
    set -euo pipefail
    rel="${1#web/}"
    if [[ "$rel" != *.ts && "$rel" != *.tsx && "$rel" != *.js && "$rel" != *.jsx ]]; then
        echo "error: '$1' is not a frontend test file" >&2
        exit 1
    fi
    if [[ ! -f "web/$rel" ]]; then
        echo "error: test file '$1' does not exist" >&2
        exit 1
    fi
    just quietly pnpm --dir web exec vitest run "$rel"

check: fmt-check clippy test size-check docs-check

fmt path="":
    #!/usr/bin/env bash
    set -euo pipefail
    path="$1"
    if [[ -z "$path" ]]; then
        just quietly cargo fmt --manifest-path server/Cargo.toml --all
        just quietly pnpm --dir web run format
    elif [[ -f "$path" && "$path" == *.rs ]]; then
        just quietly rustfmt --edition 2024 "$path"
    elif [[ "$path" == "web" || "$path" == "web/"* ]]; then
        rel="${path#web}"
        rel="${rel#/}"
        if [[ -n "$rel" ]]; then
            if [[ ! -e "web/$rel" ]]; then
                echo "error: cannot format '$path' (path does not exist)" >&2
                exit 1
            fi
            just quietly pnpm --dir web exec biome format --write "$rel"
        else
            just quietly pnpm --dir web run format
        fi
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
        echo "error: cannot format '$path' (not a .rs file, web/ path, or directory)" >&2
        exit 1
    fi

fmt-check:
    just quietly cargo fmt --manifest-path server/Cargo.toml --all -- --check
    just quietly pnpm --dir web run format:check

clippy:
    just quietly cargo clippy --manifest-path server/Cargo.toml --all-targets --all-features -- -D warnings
    just quietly pnpm --dir web run typecheck
    just quietly pnpm --dir web run lint

test *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ $# -eq 0 ]]; then
        just quietly cargo test --manifest-path server/Cargo.toml
        just quietly pnpm --dir web test
    elif [[ "$1" == "--" ]]; then
        just quietly cargo test --manifest-path server/Cargo.toml "$@"
    elif [[ $# -eq 1 && "$1" == web/* ]]; then
        just _run-web-filter "$1"
    elif [[ $# -eq 1 ]]; then
        just _run-rust-filter "$1"
    else
        echo "error: expected 0 or 1 path argument (or -- <cargo test args>)" >&2
        exit 2
    fi

build:
    just quietly pnpm --dir web run build
    touch web/dist/.gitkeep
    just quietly cargo build --manifest-path server/Cargo.toml --release

run:
    #!/usr/bin/env bash
    set -euo pipefail
    bin="server/target/release/leadbuzz"
    if [[ ! -x "$bin" ]]; then
        echo "error: $bin not found; run 'just build' first" >&2
        exit 1
    fi
    exec "$bin"

dev:
    #!/usr/bin/env bash
    set -euo pipefail
    api_pid=""
    web_pid=""
    cleanup() {
        if [[ -n "$web_pid" ]]; then kill "$web_pid" 2>/dev/null || true; fi
        if [[ -n "$api_pid" ]]; then kill "$api_pid" 2>/dev/null || true; fi
        wait 2>/dev/null || true
    }
    trap cleanup EXIT INT TERM
    cargo run --manifest-path server/Cargo.toml &
    api_pid=$!
    pnpm --dir web run dev &
    web_pid=$!
    wait -n "$api_pid" "$web_pid"

size-check:
    just quietly scripts/size-check.sh

docs-check:
    just quietly node scripts/docs-check.mjs
