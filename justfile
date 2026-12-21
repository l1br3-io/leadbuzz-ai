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

check: fmt-check clippy test size-check docs-check types-check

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
    stop_group() {
        local pid="$1"
        kill -TERM -- "-$pid" 2>/dev/null || kill -TERM "$pid" 2>/dev/null || true
    }
    cleanup() {
        if [[ -n "$web_pid" ]]; then stop_group "$web_pid"; fi
        if [[ -n "$api_pid" ]]; then stop_group "$api_pid"; fi
        wait 2>/dev/null || true
    }
    trap 'cleanup; exit 0' INT TERM
    trap cleanup EXIT
    setsid cargo run --manifest-path server/Cargo.toml &
    api_pid=$!
    setsid pnpm --dir web run dev &
    web_pid=$!
    wait -n "$api_pid" "$web_pid"

migrate:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -z "${LEADBUZZ_DATABASE_URL:-}" && -f .env ]]; then
        set -a
        # shellcheck disable=SC1091
        source .env
        set +a
    fi
    if [[ -z "${LEADBUZZ_DATABASE_URL:-}" ]]; then
        echo "error: LEADBUZZ_DATABASE_URL must be set (in the environment or .env)" >&2
        exit 1
    fi
    just quietly sqlx migrate run --source server/migrations --database-url "$LEADBUZZ_DATABASE_URL"

e2e:
    #!/usr/bin/env bash
    set -euo pipefail
    just build

    # psql and the server must reach the same server, and both take it from
    # DATABASE_URL: psql through its PG* variables, the server through the URL
    # of the scratch database. Nothing left in the environment sends psql
    # somewhere else.
    unset PGHOST PGPORT PGUSER PGPASSWORD
    source scripts/e2e-pg-env.sh

    scratch_db="leadbuzz_e2e_${$}_${RANDOM}"
    scratch_url=$(scripts/e2e-pg-env.sh --database "$scratch_db")
    server_log=$(mktemp)
    server_pid=""
    port=""

    cleanup() {
        if [[ -n "$server_pid" ]]; then
            kill "$server_pid" 2>/dev/null || true
            wait "$server_pid" 2>/dev/null || true
        fi
        psql -d postgres -v ON_ERROR_STOP=1 -c "DROP DATABASE IF EXISTS \"${scratch_db}\" WITH (FORCE)" >/dev/null 2>&1 || true
        rm -f "$server_log"
    }
    trap cleanup EXIT INT TERM

    psql -d postgres -v ON_ERROR_STOP=1 -c "CREATE DATABASE \"${scratch_db}\"" >/dev/null
    port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
    bind_addr="127.0.0.1:${port}"

    LEADBUZZ_DATABASE_URL="$scratch_url" \
        LEADBUZZ_BIND_ADDR="$bind_addr" \
        LEADBUZZ_PUBLIC_ORIGIN="http://${bind_addr}" \
        LEADBUZZ_ENV="development" \
        LEADBUZZ_LOG_FORMAT="pretty" \
        ./server/target/release/leadbuzz >"$server_log" 2>&1 &
    server_pid=$!

    ready=0
    for _ in $(seq 1 100); do
        if ! kill -0 "$server_pid" 2>/dev/null; then
            echo "error: release binary exited before becoming healthy; log tail:" >&2
            tail -n 40 "$server_log" >&2 || true
            exit 1
        fi
        if curl -fsS "http://${bind_addr}/healthz" >/dev/null 2>&1; then
            ready=1
            break
        fi
        sleep 0.1
    done

    if [[ "$ready" -ne 1 ]]; then
        echo "error: release binary did not answer 200 on http://${bind_addr}/healthz; log tail:" >&2
        tail -n 40 "$server_log" >&2 || true
        exit 1
    fi

    # In development the mailer writes each sign-in mail to the log in place of
    # sending it, and the sign-in spec reads its link from there, as a seller
    # would read it from their mail. The leads spec puts its leads on the
    # scratch database itself, through psql and the database's URL.
    if ! PLAYWRIGHT_BASE_URL="http://${bind_addr}" E2E_SERVER_LOG="$server_log" \
        E2E_DATABASE_URL="$scratch_url" pnpm --dir web run e2e; then
        echo "--- release binary log tail ---" >&2
        tail -n 40 "$server_log" >&2 || true
        exit 1
    fi

deploy:
    scripts/deploy.sh

deploy-check:
    scripts/deploy.sh --verify

size-check:
    just quietly scripts/size-check.sh

docs-check:
    just quietly node scripts/docs-check.mjs

types:
    just quietly cargo test --manifest-path server/Cargo.toml --lib export_typescript_bindings -- --ignored

[private]
types-check:
    #!/usr/bin/env bash
    set -euo pipefail
    just types
    if ! git diff --quiet -- web/src/api/types; then
        echo "error: generated TypeScript types are out of date; run 'just types' and commit:" >&2
        git diff --name-only -- web/src/api/types | sed 's/^/  /' >&2
        exit 1
    fi
    untracked=$(git ls-files --others --exclude-standard -- web/src/api/types)
    if [[ -n "$untracked" ]]; then
        echo "error: untracked generated TypeScript types; run 'just types' and commit:" >&2
        printf '  %s\n' "$untracked" >&2
        exit 1
    fi
