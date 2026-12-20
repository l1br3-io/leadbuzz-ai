#!/usr/bin/env bash
set -euo pipefail

# Self-test for the deploy scripts. Every case runs against a throwaway tree
# in a temporary directory with fake commands on PATH: no root, no systemd,
# no network, and no real server.

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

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

work=$(mktemp -d /tmp/leadbuzz-check-deploy.XXXXXX)
trap 'rm -rf "$work"' EXIT

# 1. deploy/remote-install.sh: swap the new binary in, roll back a failed start

binary="$work/opt/leadbuzz/leadbuzz"
health_url="http://127.0.0.1:8080/healthz"
old_build="the build that was running"
new_build="the build being deployed"
failed=0

# The previous build in place, the new one beside it as .new, and an empty
# log of what the fake commands were asked to do.
fresh_tree() {
    rm -rf "$work/opt"
    mkdir -p "$work/opt/leadbuzz"
    echo "$old_build" >"$binary"
    echo "$new_build" >"$binary.new"
    : >"$work/calls"
}

# Runs remote-install.sh with the fakes on PATH. $1 is the new binary's
# health: "ok" answers the health URL, anything else never does. Afterwards
# STATUS holds the exit code and $work/output what it printed.
run_install() {
    local status=0
    PATH="$work/bin:$PATH" FAKE_CALLS="$work/calls" FAKE_HEALTH="$1" \
        "$repo_root/deploy/remote-install.sh" "$binary" "$health_url" >"$work/output" 2>&1 || status=$?
    STATUS=$status
}

# (a) The new binary exits at once: the previous binary is back, the restart
# ran twice, the journal tail was printed, and the exit is non-zero.
case_rollback() {
    fresh_tree
    run_install down
    [[ "$STATUS" -ne 0 ]] || fail "the exit must be non-zero"
    assert_eq "$(cat "$binary")" "$old_build" "the previous binary is back"
    assert_eq "$(grep -c '^systemctl restart leadbuzz.service$' "$work/calls" || true)" 2 "the restart ran twice"
    assert_contains "$(cat "$work/output")" "journal line from the failed start" "the journal tail was printed"
}

# (b) The new binary answers the health URL: the swap holds, .prev is the old
# file, and the exit is 0.
case_swap_holds() {
    fresh_tree
    run_install ok
    assert_eq "$STATUS" 0 "the exit"
    [[ ! -e "$binary.new" ]] || fail "$binary.new must be gone"
    assert_eq "$(cat "$binary")" "$new_build" "the swap holds"
    assert_eq "$(cat "$binary.prev")" "$old_build" ".prev holds the previous file"
}

# (c) The lock is held by this test: the run refuses and touches neither file.
case_lock_held() {
    fresh_tree
    exec 8>>"$binary.lock"
    flock -n 8 || fail "the case could not take the lock itself"
    run_install ok
    exec 8>&-
    [[ "$STATUS" -ne 0 ]] || fail "the exit must be non-zero"
    assert_contains "$(cat "$work/output")" "another deploy holds" "the run refuses, naming the lock"
    assert_eq "$(cat "$binary")" "$old_build" "the binary in place is untouched"
    assert_eq "$(cat "$binary.new")" "$new_build" "the new binary is untouched"
}

mkdir -p "$work/bin"
cat >"$work/bin/systemctl" <<'EOF'
#!/usr/bin/env bash
echo "systemctl $*" >>"$FAKE_CALLS"
EOF
cat >"$work/bin/curl" <<'EOF'
#!/usr/bin/env bash
echo "curl $*" >>"$FAKE_CALLS"
[[ "$FAKE_HEALTH" == "ok" ]]
EOF
cat >"$work/bin/journalctl" <<'EOF'
#!/usr/bin/env bash
echo "journalctl $*" >>"$FAKE_CALLS"
echo "journal line from the failed start"
EOF
cat >"$work/bin/sleep" <<'EOF'
#!/usr/bin/env bash
echo "sleep $*" >>"$FAKE_CALLS"
EOF
chmod +x "$work/bin/"*

# Runs one case in a subshell, so a failed assertion ends that case only,
# and shows what the script under test printed last.
run_case() {
    if ( "$1" ); then
        pass "$2"
    else
        cat "$work/output" >&2 || true
        failed=$((failed + 1))
    fi
}

run_case case_rollback "(a) a failed start is rolled back"
run_case case_swap_holds "(b) a healthy new binary holds"
run_case case_lock_held "(c) a held lock refuses the run"

# 2. Nothing is left behind: no process from the tree, and not the tree

# The pattern is the tree's own random path, which no process started before
# this test can have in its command line.
assert_eq "$(pgrep -f "$work/" || true)" "" "a process from the throwaway tree is still running"
rm -rf "$work"
[[ ! -e "$work" ]] || fail "the temporary directory $work is still there"

[[ "$failed" -eq 0 ]] || fail "$failed case(s) failed"
echo "all check-deploy tests passed"
