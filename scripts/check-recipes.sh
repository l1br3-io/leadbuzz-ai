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

echo "all check-recipes tests passed"
