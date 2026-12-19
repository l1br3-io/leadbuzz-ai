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
mkdir -p "$tmp/server/src/leads" "$tmp/server/tests"
cp "$repo_root/server/Cargo.toml" "$tmp/server/Cargo.toml"
[[ -f "$repo_root/server/clippy.toml" ]] && cp "$repo_root/server/clippy.toml" "$tmp/server/clippy.toml"
cp "$repo_root/server/src/lib.rs" "$tmp/server/src/lib.rs"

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
# Actually declare jobs and leads under cfg(test) in the copy
python3 - "$tmp/server/src/lib.rs" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("mod jobs_stub {}", "mod jobs;\nmod leads;")
open(p, "w").write(s)
PY

(
    cd "$tmp"
    just test server/src/jobs.rs >/dev/null 2>&1 || fail "throwaway just test server/src/jobs.rs failed"
    just test server/src/leads/mod.rs >/dev/null 2>&1 || fail "throwaway just test server/src/leads/mod.rs failed"
    just test server/src/leads >/dev/null 2>&1 || fail "throwaway just test server/src/leads failed"
    just test server/tests/health.rs >/dev/null 2>&1 || fail "throwaway just test server/tests/health.rs failed"
    just test server/tests >/dev/null 2>&1 || fail "throwaway just test server/tests failed"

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

# 7. just fmt <path> formats a single .rs file and a directory of .rs files
printf 'fn   ugly( a:i32 )->i32{return a}\n' > "$tmp/server/src/ugly.rs"
mkdir -p "$tmp/server/src/ugly_dir"
printf 'fn   ugly_dir_fn( a:i32 )->i32{return a}\n' > "$tmp/server/src/ugly_dir/a.rs"
(
    cd "$tmp"
    just fmt server/src/ugly.rs
    just fmt server/src/ugly_dir
    just fmt-check
)
pass "just fmt <path> formats file and directory"

# 8. .gitignore checks
for ignored in SPEC.md SPEC-foundation.md tasks tasks/foundation.md .env server/target web/dist/index.html; do
    git check-ignore -q "$ignored" || fail ".gitignore must ignore '$ignored'"
done
pass ".gitignore ignores required paths"

echo "all check-recipes tests passed"
