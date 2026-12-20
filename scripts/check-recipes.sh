#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

pass() {
    echo "ok: $*"
}

assert_eq() {
    local actual=$1 expected=$2 label=$3
    if [[ "$actual" != "$expected" ]]; then
        fail "$label: expected '$expected', got '$actual'"
    fi
}

assert_contains() {
    local haystack=$1 needle=$2 label=$3
    if [[ "$haystack" != *"$needle"* ]]; then
        fail "$label: expected output to contain '$needle', got:
$haystack"
    fi
}

# 1. scripts/cargo-test-args.sh path mapping
[[ -x "$repo_root/scripts/cargo-test-args.sh" ]] || fail "scripts/cargo-test-args.sh missing or not executable"

assert_eq "$("$repo_root/scripts/cargo-test-args.sh" server/src/jobs.rs)" "jobs::" "Rust file mapping"
assert_eq "$("$repo_root/scripts/cargo-test-args.sh" server/src/leads/mod.rs)" "leads::" "Rust mod.rs mapping"
assert_eq "$("$repo_root/scripts/cargo-test-args.sh" server/src/leads)" "leads::" "Rust module directory mapping"
assert_eq "$("$repo_root/scripts/cargo-test-args.sh" server/src/leads/)" "leads::" "Rust module directory trailing slash"
assert_eq "$("$repo_root/scripts/cargo-test-args.sh" server/src/jobs/tests.rs)" "jobs::tests::" "Rust nested test file mapping"
assert_eq "$("$repo_root/scripts/cargo-test-args.sh" server/tests/health.rs)" "--test health" "Integration test mapping"
assert_eq "$("$repo_root/scripts/cargo-test-args.sh" server/tests)" "--test *" "Integration tests dir mapping"
assert_eq "$("$repo_root/scripts/cargo-test-args.sh" server/src/lib.rs)" "--lib" "lib.rs mapping"
assert_eq "$("$repo_root/scripts/cargo-test-args.sh" config)" "config" "Plain word filter"
pass "cargo-test-args mappings"

# 2. justfile exists and just check is green and silent
[[ -f "$repo_root/justfile" ]] || fail "justfile missing"

check_out=$(just check 2>&1) || fail "just check failed:
$check_out"
assert_eq "$check_out" "" "just check must be silent on success"
pass "just check silent on success"

# 3. just test <path> on real crate and missing path
lib_out=$(just test server/src/lib.rs 2>&1) || fail "just test server/src/lib.rs failed:
$lib_out"
assert_eq "$lib_out" "" "just test server/src/lib.rs must be silent on success"
pass "just test server/src/lib.rs"

if nope_out=$(just test server/src/nope.rs 2>&1); then
    fail "just test server/src/nope.rs should have failed, got: $nope_out"
fi
assert_contains "$nope_out" "server/src/nope.rs" "empty match error names path"
pass "just test server/src/nope.rs fails naming path"

# 4. Throwaway tree tests: Rust file, module dir, tests/*.rs, clippy failure, test failure, fmt <path>
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

cp "$repo_root/justfile" "$tmp/justfile"
cp -r "$repo_root/scripts" "$tmp/scripts"
cp -r "$repo_root/docs" "$tmp/docs"
ln -s "$repo_root/web" "$tmp/web"
mkdir -p "$tmp/server/src/leads" "$tmp/server/tests"
cp "$repo_root/server/Cargo.toml" "$tmp/server/Cargo.toml"
cp "$repo_root/server/Cargo.lock" "$tmp/server/Cargo.lock"
[[ -d "$repo_root/server/.sqlx" ]] && cp -r "$repo_root/server/.sqlx" "$tmp/server/.sqlx"
[[ -d "$repo_root/server/migrations" ]] && cp -r "$repo_root/server/migrations" "$tmp/server/migrations"
[[ -f "$repo_root/server/clippy.toml" ]] && cp "$repo_root/server/clippy.toml" "$tmp/server/clippy.toml"
for f in "$repo_root/server/src/"*.rs; do
    base=$(basename "$f")
    [[ "$base" == "jobs.rs" || "$base" == "main.rs" ]] && continue
    cp "$f" "$tmp/server/src/$base"
done

cat > "$tmp/server/src/jobs.rs" <<'EOF'
#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(2 + 2, 4);
    }
}
EOF

cat > "$tmp/server/src/leads/mod.rs" <<'EOF'
#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(1 + 1, 2);
    }
}
EOF

cat > "$tmp/server/tests/health.rs" <<'EOF'
#[test]
fn health_smoke() {
    assert_eq!("ok", "ok");
}
EOF

echo "// wire modules for throwaway test" >> "$tmp/server/src/lib.rs"
cat >> "$tmp/server/src/lib.rs" <<'EOF'
#[cfg(test)]
mod jobs_stub {}
EOF
# Actually declare leads under cfg(test) in the copy (jobs is already declared in lib.rs)
python3 - "$tmp/server/src/lib.rs" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("mod jobs_stub {}", "mod leads;")
open(p, "w").write(s)
PY

(
    cd "$tmp"
    just test server/src/jobs.rs || fail "throwaway just test server/src/jobs.rs failed"
    just test server/src/leads/mod.rs || fail "throwaway just test server/src/leads/mod.rs failed"
    just test server/src/leads || fail "throwaway just test server/src/leads failed"
    just test server/tests/health.rs || fail "throwaway just test server/tests/health.rs failed"
    just test server/tests || fail "throwaway just test server/tests failed"

    if missing_int=$(just test server/tests/nope.rs 2>&1); then
        fail "throwaway just test server/tests/nope.rs should have failed"
    fi
    assert_contains "$missing_int" "server/tests/nope.rs" "missing integration test names path"

    # Empty module file with no tests must fail
    printf 'pub fn empty() {}\n' > "$tmp/server/src/empty.rs"
    if empty_out=$(just test server/src/empty.rs 2>&1); then
        fail "just test on module with no tests should have failed"
    fi
    assert_contains "$empty_out" "server/src/empty.rs" "no-test module names path"
)
pass "just test <path> variants and empty-match failures"

# 5. Deliberate clippy warning makes just check exit non-zero and print captured output
cp "$tmp/server/src/lib.rs" "$tmp/server/src/lib.rs.bak"
cat >> "$tmp/server/src/lib.rs" <<'EOF'
#[cfg(test)]
fn _clippy_trigger(x: i32) -> i32 {
    return x;
}
EOF
if clippy_out=$(cd "$tmp" && just check 2>&1); then
    fail "just check should fail on deliberate clippy warning"
fi
assert_contains "$clippy_out" "needless_return" "clippy warning output is printed on failure"
mv "$tmp/server/src/lib.rs.bak" "$tmp/server/src/lib.rs"
pass "just check prints captured output on clippy failure"

# 6. Deliberate failing test makes just check exit non-zero and print captured output
cat > "$tmp/server/tests/health.rs" <<'EOF'
#[test]
fn deliberate_failure() {
    assert_eq!(1, 2, "boom from deliberate failure");
}
EOF
if test_fail_out=$(cd "$tmp" && just check 2>&1); then
    fail "just check should fail on deliberate test failure"
fi
assert_contains "$test_fail_out" "boom from deliberate failure" "test failure output is printed on failure"
pass "just check prints captured output on test failure"

# 7. just fmt <path> formats a single .rs file, a directory of .rs files, and a web/ file
printf 'fn   ugly( a:i32 )->i32{return a}\n' > "$tmp/server/src/ugly.rs"
mkdir -p "$tmp/server/src/ugly_dir"
printf 'fn   ugly_dir_fn( a:i32 )->i32{return a}\n' > "$tmp/server/src/ugly_dir/a.rs"
printf 'export const   ugly=(x:number)=>{return x+1}\n' > "$tmp/web/src/ugly_fmt.ts"
(
    cd "$tmp"
    just fmt server/src/ugly.rs
    just fmt server/src/ugly_dir
    just fmt web/src/ugly_fmt.ts
    rm -f "$tmp/web/src/ugly_fmt.ts"
    just fmt-check
)
pass "just fmt <path> formats Rust file/dir and web/ file"

# 7b. just test web/<path> runs only that file and fails on missing path
web_test_out=$(just test web/src/app/App.test.tsx 2>&1) || fail "just test web/src/app/App.test.tsx failed:
$web_test_out"
assert_eq "$web_test_out" "" "just test web/src/app/App.test.tsx must be silent on success"

if web_missing_out=$(just test web/src/app/does_not_exist.test.tsx 2>&1); then
    fail "just test web/src/app/does_not_exist.test.tsx should have failed"
fi
assert_contains "$web_missing_out" "web/src/app/does_not_exist.test.tsx" "missing web test names path"
pass "just test web/<path> single-file and missing-path checks"

# 8. .gitignore checks
for ignored in SPEC.md SPEC-foundation.md tasks tasks/foundation.md .env server/target web/node_modules web/dist/index.html; do
    git check-ignore -q "$ignored" || fail ".gitignore must ignore '$ignored'"
done
pass ".gitignore ignores required paths"

# 9. size-check and docs-check gates exist and pass silently via just check
[[ -x "$repo_root/scripts/size-check.sh" ]] || fail "scripts/size-check.sh missing or not executable"
[[ -f "$repo_root/scripts/file-size-allowlist.txt" ]] || fail "scripts/file-size-allowlist.txt missing"
[[ -f "$repo_root/scripts/docs-check.mjs" ]] || fail "scripts/docs-check.mjs missing"

size_out=$(just size-check 2>&1) || fail "just size-check failed:
$size_out"
assert_eq "$size_out" "" "just size-check must be silent on success"

docs_out=$(just docs-check 2>&1) || fail "just docs-check failed:
$docs_out"
assert_eq "$docs_out" "" "just docs-check must be silent on success"
pass "size-check and docs-check recipes silent on success"

# 10. Throwaway tree tests for size-check
size_tmp=$(mktemp -d)
trap 'rm -rf "$tmp" "$size_tmp"' EXIT
mkdir -p "$size_tmp/scripts" "$size_tmp/server/src"
cp "$repo_root/scripts/size-check.sh" "$size_tmp/scripts/size-check.sh"
cp "$repo_root/scripts/file-size-allowlist.txt" "$size_tmp/scripts/file-size-allowlist.txt"

seq 1 3000 > "$size_tmp/server/src/at_cap.rs"
"$size_tmp/scripts/size-check.sh" >/dev/null 2>&1 || fail "3,000-line file should pass size-check"

seq 1 3001 > "$size_tmp/server/src/over_cap.rs"
if over_out=$("$size_tmp/scripts/size-check.sh" 2>&1); then
    fail "3,001-line unpinned file should fail size-check"
fi
assert_contains "$over_out" "server/src/over_cap.rs" "size-check names unpinned file"

printf 'server/src/over_cap.rs 3001\n' > "$size_tmp/scripts/file-size-allowlist.txt"
"$size_tmp/scripts/size-check.sh" >/dev/null 2>&1 || fail "3,001-line pinned file should pass size-check"

seq 1 3002 > "$size_tmp/server/src/over_cap.rs"
if grown_out=$("$size_tmp/scripts/size-check.sh" 2>&1); then
    fail "3,002-line file exceeding its pin should fail size-check"
fi
assert_contains "$grown_out" "server/src/over_cap.rs" "size-check names file exceeding pin"

seq 1 3000 > "$size_tmp/server/src/over_cap.rs"
if stale_out=$("$size_tmp/scripts/size-check.sh" 2>&1); then
    fail "allowlist entry at or below 3,000 lines should fail size-check"
fi
assert_contains "$stale_out" "server/src/over_cap.rs" "size-check names stale allowlist entry"
pass "size-check cap, pin, growth, and stale-entry enforcement"

# 11. Throwaway tree tests for docs-check
docs_tmp=$(mktemp -d)
trap 'rm -rf "$tmp" "$size_tmp" "$docs_tmp"' EXIT
mkdir -p "$docs_tmp/scripts" "$docs_tmp/docs/guides" "$docs_tmp/images"
cp "$repo_root/justfile" "$docs_tmp/justfile"
cp "$repo_root/scripts/docs-check.mjs" "$docs_tmp/scripts/docs-check.mjs"

printf '# leadbuzz\n\nSee [missing](docs/missing.md).\n' > "$docs_tmp/README.md"
printf '# Guide\n\n![Logo](../images/logo.png)\n' > "$docs_tmp/docs/guides/intro.md"
if broken_docs=$(cd "$docs_tmp" && just docs-check 2>&1); then
    fail "docs-check should fail on broken README link"
fi
assert_contains "$broken_docs" "docs/missing.md" "docs-check names missing README link"
assert_contains "$broken_docs" "../images/logo.png" "docs-check names missing image"

printf 'ok\n' > "$docs_tmp/docs/target.md"
printf 'png' > "$docs_tmp/images/logo.png"
printf '# leadbuzz\n\nSee [target](docs/target.md).\n' > "$docs_tmp/README.md"
printf '# Guide\n\nSee [target](../target.md#section) and [home](../../README.md).\n' > "$docs_tmp/docs/guides/intro.md"
node "$docs_tmp/scripts/docs-check.mjs" >/dev/null 2>&1 || fail "docs-check should pass when all relative links resolve"
pass "docs-check relative links and images"

# 12. scripts/e2e-pg-env.sh: psql's connection variables, from DATABASE_URL
pg_env_script="$repo_root/scripts/e2e-pg-env.sh"
[[ -x "$pg_env_script" ]] || fail "scripts/e2e-pg-env.sh missing or not executable"

# (p) Run directly, the script prints what it derives, in this order and on one
# line. What the URL leaves out is left out, so psql keeps its default for it.
assert_eq "$(DATABASE_URL='postgres://user:secret@db.example:5432/postgres' "$pg_env_script")" \
    "PGHOST=db.example PGPORT=5432 PGUSER=user PGPASSWORD=secret" "the derivation of a URL with everything named"
assert_eq "$(DATABASE_URL='postgres://user@db.example/postgres' "$pg_env_script")" \
    "PGHOST=db.example PGUSER=user" "a URL without a password or port leaves both to psql's defaults"
assert_eq "$(env -u DATABASE_URL "$pg_env_script")" "" "an unset DATABASE_URL prints nothing"
assert_eq "$(DATABASE_URL='postgres:///leadbuzz_dev?host=/var/run/postgresql' "$pg_env_script")" \
    "PGHOST=/var/run/postgresql" "the dev machine's socket URL"
assert_eq "$(DATABASE_URL='postgresql://user:p%40ss%3Aword@[::1]:5433/postgres' "$pg_env_script")" \
    "PGHOST=::1 PGPORT=5433 PGUSER=user PGPASSWORD=p@ss:word" "the other scheme, an IPv6 address, and percent-encoding"
assert_eq "$(DATABASE_URL='postgres://user@/postgres?host=db.example&port=5433&password=secret' "$pg_env_script")" \
    "PGHOST=db.example PGPORT=5433 PGUSER=user PGPASSWORD=secret" "named parameters in the query"
assert_eq "$(DATABASE_URL='postgres://user:secret@127.0.0.1:5999/postgres?host=/var/run/postgresql&user=other' "$pg_env_script")" \
    "PGHOST=/var/run/postgresql PGPORT=5999 PGUSER=other PGPASSWORD=secret" "a named parameter overrides the authority and leaves the rest"

# Sourced, as the e2e recipe sources it, under the recipe's own options, it
# exports what it derives. With DATABASE_URL unset it changes nothing, and
# sourcing it still ends well.
sourced=$(DATABASE_URL='postgres://user:secret@db.example:5432/postgres' bash -c 'set -euo pipefail; source "$1"; env' _ "$pg_env_script" |
    grep -E '^PG(HOST|PORT|USER|PASSWORD)=' | sort | tr '\n' ' ')
assert_eq "$sourced" "PGHOST=db.example PGPASSWORD=secret PGPORT=5432 PGUSER=user " "sourced, it exports the variables"
# $PGHOST below is the inner bash's to expand, so it stays in single quotes.
# shellcheck disable=SC2016
sourced=$(env -u DATABASE_URL bash -c 'set -euo pipefail; PGHOST=kept; source "$1"; echo "PGHOST=$PGHOST"' _ "$pg_env_script")
assert_eq "$sourced" "PGHOST=kept" "sourced with DATABASE_URL unset, it changes nothing"
if not_url=$(DATABASE_URL='host=/var/run/postgresql dbname=leadbuzz_dev' "$pg_env_script" 2>&1); then
    fail "scripts/e2e-pg-env.sh must refuse a DATABASE_URL that is not a URL"
fi
assert_contains "$not_url" "DATABASE_URL" "the refusal names DATABASE_URL"

# With --database, it prints that database's URL on DATABASE_URL's route: what
# the server is started on. The query comes along, except a dbname parameter,
# which libpq would prefer to the name in the path.
assert_eq "$(DATABASE_URL='postgres://postgres:postgres@127.0.0.1:5432/postgres' "$pg_env_script" --database leadbuzz_e2e_1)" \
    "postgres://postgres:postgres@127.0.0.1:5432/leadbuzz_e2e_1" "the scratch URL keeps the server's route"
assert_eq "$(DATABASE_URL='postgres://u:p@db.example:5432/postgres?sslmode=require' "$pg_env_script" --database leadbuzz_e2e_1)" \
    "postgres://u:p@db.example:5432/leadbuzz_e2e_1?sslmode=require" "the scratch URL keeps the query"
assert_eq "$(DATABASE_URL='postgres://postgres@127.0.0.1:5432/postgres?a=1&dbname=postgres&sslmode=require' "$pg_env_script" --database leadbuzz_e2e_1)" \
    "postgres://postgres@127.0.0.1:5432/leadbuzz_e2e_1?a=1&sslmode=require" "a dbname parameter in the middle is dropped"
assert_eq "$(DATABASE_URL='postgres://postgres@127.0.0.1:5432/postgres?dbname=postgres&sslmode=require' "$pg_env_script" --database leadbuzz_e2e_1)" \
    "postgres://postgres@127.0.0.1:5432/leadbuzz_e2e_1?sslmode=require" "a dbname parameter at the start is dropped"
assert_eq "$(DATABASE_URL='postgres://postgres@127.0.0.1:5432/postgres?sslmode=require&dbname=postgres' "$pg_env_script" --database leadbuzz_e2e_1)" \
    "postgres://postgres@127.0.0.1:5432/leadbuzz_e2e_1?sslmode=require" "a dbname parameter at the end is dropped"
assert_eq "$(DATABASE_URL='postgres://postgres@127.0.0.1:5432/postgres?dbname=postgres' "$pg_env_script" --database leadbuzz_e2e_1)" \
    "postgres://postgres@127.0.0.1:5432/leadbuzz_e2e_1" "a query of nothing but dbname leaves no query"
assert_eq "$(DATABASE_URL='postgres://[::1]/postgres' "$pg_env_script" --database leadbuzz_e2e_1)" \
    "postgres://[::1]/leadbuzz_e2e_1" "an IPv6 host keeps its brackets"
assert_eq "$(env -u DATABASE_URL "$pg_env_script" --database leadbuzz_e2e_1)" \
    "postgres:///leadbuzz_e2e_1?host=/var/run/postgresql" "with DATABASE_URL unset, the dev machine's socket"
if "$pg_env_script" --database >/dev/null 2>&1; then
    fail "scripts/e2e-pg-env.sh --database must refuse a missing database name"
fi
if "$pg_env_script" --elsewhere >/dev/null 2>&1; then
    fail "scripts/e2e-pg-env.sh must refuse an unknown argument"
fi

# The recipe sources it before its first psql, and takes the scratch URL from it.
e2e_recipe=$(sed -n '/^e2e:$/,/^[a-z-]*:$/p' "$repo_root/justfile")
# The needle is the justfile's own text, $ and quotes included.
# shellcheck disable=SC2016
assert_contains "$e2e_recipe" 'scripts/e2e-pg-env.sh --database "$scratch_db"' "the e2e recipe takes its scratch URL from scripts/e2e-pg-env.sh"
assert_contains "$e2e_recipe" "source scripts/e2e-pg-env.sh" "the e2e recipe sources scripts/e2e-pg-env.sh"
[[ "$e2e_recipe" =~ source\ scripts/e2e-pg-env.sh.*psql ]] || fail "the e2e recipe must source scripts/e2e-pg-env.sh before its first psql"
pass "(p) scripts/e2e-pg-env.sh derives psql's connection variables from DATABASE_URL"

# 13. .github/workflows/ci.yml: one job, the six steps of the spec
workflow="$repo_root/.github/workflows/ci.yml"
[[ -f "$workflow" ]] || fail ".github/workflows/ci.yml is missing"

# (q) The workflow parses as YAML, runs on every push and every pull request,
# and names what the spec's six steps name.
workflow_facts=$(python3 - "$workflow" <<'PY'
import sys, yaml

doc = yaml.safe_load(open(sys.argv[1]))
on = doc.get("on", doc.get(True))
print("triggers:", " ".join(sorted(on)))
print("jobs:", " ".join(sorted(doc["jobs"])))
for job in doc["jobs"].values():
    print("runs-on:", job["runs-on"])
    for service in sorted(job.get("services", {}).values()):
        print("service:", service["image"])
    for name, value in sorted(job.get("env", {}).items()):
        print("env:", name + "=" + str(value))
    for step in job["steps"]:
        if "uses" in step:
            print("uses:", step["uses"])
        if "run" in step:
            print("run:", step["run"])
    last = job["steps"][-1]
    print("last-run:", last.get("run"))
    for name, value in sorted(last.get("env", {}).items()):
        print("last-env:", name + "=" + str(value))
PY
) || fail ".github/workflows/ci.yml does not parse as YAML"
assert_contains "$workflow_facts" "triggers: pull_request push" "ci.yml runs on every push and every pull request"
assert_contains "$workflow_facts" "jobs: ci" "ci.yml has one job"
assert_contains "$workflow_facts" "runs-on: ubuntu-24.04" "the runner the spec names"
assert_contains "$workflow_facts" "service: postgres:18" "the service image"
assert_contains "$workflow_facts" "env: DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres" "DATABASE_URL points at the service container"
assert_contains "$workflow_facts" "run: pnpm --dir web install --frozen-lockfile" "the web install"
assert_contains "$workflow_facts" "run: pnpm --dir web exec playwright install --with-deps chromium" "the browser install"
assert_contains "$workflow_facts" "run: shellcheck deploy/*.sh scripts/*.sh" "the shellcheck step"
assert_contains "$workflow_facts" "run: SQLX_OFFLINE=true just check" "the check step, offline"
grep -q -x -F -- 'last-run: just e2e' <<<"$workflow_facts" || fail "ci.yml must run just e2e, and run it last"
# With DATABASE_URL set, the sqlx macros check every query against that
# database, and the service container's has no tables: the build inside `just
# e2e` must read the committed query cache instead.
grep -q -x -F -- 'last-env: SQLX_OFFLINE=true' <<<"$workflow_facts" ||
    fail "ci.yml must run just e2e with SQLX_OFFLINE=true, or its build checks the queries against a database that was never migrated"
pass "(q) ci.yml runs the six steps of the spec on every push and pull request"

echo "all check-recipes tests passed"
