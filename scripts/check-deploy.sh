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

# Fails, naming $3, when the files $1 and $2 differ in any byte.
assert_same_file() {
    if ! cmp -s "$1" "$2"; then
        fail "$3:
$(diff -u "$2" "$1" 2>&1 || true)"
    fi
}

# Fails, naming $3, when the file $2 has no line that is $1 in full.
assert_line() {
    if ! grep -q -F -x -- "$1" "$2"; then
        fail "$3 the line '$1'"
    fi
}

# Counts the calls the fake commands logged to $2 that are $1 in full.
count_calls() {
    if [[ ! -f "$2" ]]; then
        echo 0
        return 0
    fi
    grep -c -F -x -- "$1" "$2" || true
}

work=$(mktemp -d /tmp/leadbuzz-check-deploy.XXXXXX)
trap 'rm -rf "$work"' EXIT

# 1. deploy/remote-install.sh: the unit, timer, and Caddyfile, then the binary

binary="$work/opt/leadbuzz/leadbuzz"
unit_dir="$work/etc/systemd/system"
caddyfile="$work/etc/caddy/Caddyfile"
health_url="http://127.0.0.1:8080/healthz"
domain="leadbuzz.example"
unit_files=(leadbuzz.service leadbuzz-backup.service leadbuzz-backup.timer)
old_build="the build that was running"
new_build="the build being deployed"
failed=0

# A tree as a first deploy finds it: the previous build in place, the new one
# beside it as .new, no unit, timer, or Caddyfile installed, and an empty log
# of what the fake commands were asked to do.
fresh_tree() {
    rm -rf "$work/opt" "$work/etc"
    mkdir -p "$work/opt/leadbuzz" "$unit_dir" "$(dirname "$caddyfile")"
    echo "$old_build" >"$binary"
    stage_new_build
    : >"$work/calls"
}

# A new build beside the installed one, as the next deploy delivers it.
stage_new_build() {
    echo "$new_build" >"$binary.new"
}

# Runs remote-install.sh with the fakes on PATH and the server's paths pointed
# into the throwaway tree. $1 is the new binary's health: "ok" answers the
# health URL, anything else never does. $2, when given, is where the fakes log
# their calls. Afterwards STATUS holds the exit code and $work/output what the
# script printed.
run_install() {
    local status=0
    PATH="$work/bin:$PATH" FAKE_CALLS="${2:-$work/calls}" FAKE_HEALTH="$1" \
        DOMAIN="$domain" UNIT_DIR="$unit_dir" CADDYFILE="$caddyfile" \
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

# (d) The Caddyfile, rendered for the domain, is the spec's site block, byte
# for byte.
case_caddyfile_rendered() {
    local expected="$work/expected-Caddyfile"
    fresh_tree
    run_install ok
    assert_eq "$STATUS" 0 "the install"
    cat >"$expected" <<'EOF'
leadbuzz.example {
	request_body {
		max_size 64KB
	}
	header Strict-Transport-Security "max-age=31536000; includeSubDomains"
	reverse_proxy 127.0.0.1:8080
}
EOF
    assert_same_file "$caddyfile" "$expected" "the rendered Caddyfile is not the spec's site block"
}

# (e) The first install installs the unit, timer, and Caddyfile and reloads
# what they configure. A second one, with nothing changed, reloads none of
# them and leaves no .new file behind.
case_install_twice() {
    local first="$work/calls.first" second="$work/calls.second" name
    fresh_tree
    run_install ok "$first"
    assert_eq "$STATUS" 0 "the first install"
    for name in "${unit_files[@]}"; do
        assert_same_file "$unit_dir/$name" "$repo_root/deploy/$name" "the first install does not install, as shipped,"
    done
    assert_eq "$(count_calls 'systemctl daemon-reload' "$first")" 1 "the first install reloads the daemon"
    assert_eq "$(count_calls "caddy validate --config $caddyfile.new --adapter caddyfile" "$first")" 1 "the first install validates the Caddyfile"
    assert_eq "$(count_calls "caddy reload --config $caddyfile --adapter caddyfile" "$first")" 1 "the first install reloads Caddy"

    stage_new_build
    run_install ok "$second"
    assert_eq "$STATUS" 0 "the second install"
    for name in "${unit_files[@]}"; do
        assert_same_file "$unit_dir/$name" "$repo_root/deploy/$name" "the second install leaves, other than shipped,"
    done
    assert_eq "$(count_calls 'systemctl daemon-reload' "$second")" 0 "the second install reloads the daemon"
    assert_eq "$(count_calls "caddy validate --config $caddyfile.new --adapter caddyfile" "$second")" 0 "the second install validates the Caddyfile"
    assert_eq "$(count_calls "caddy reload --config $caddyfile --adapter caddyfile" "$second")" 0 "the second install reloads Caddy"
    assert_eq "$(find "$work/etc" -name '*.new' | wc -l)" 0 ".new files are left beside installed ones"
}

# (f) The three unit files say what the spec says, and systemd-analyze verify
# reports nothing on them. Their executables exist only on the server, so the
# copies it reads point them at true.
case_units_verify() {
    local unit="$repo_root/deploy/leadbuzz.service"
    local backup_unit="$repo_root/deploy/leadbuzz-backup.service"
    local timer="$repo_root/deploy/leadbuzz-backup.timer"
    local verify_dir="$work/verify" name line status=0 report
    for line in 'DynamicUser=yes' 'EnvironmentFile=/etc/leadbuzz/leadbuzz.env' \
        'ExecStart=/opt/leadbuzz/leadbuzz' 'Restart=always' 'RestartSec=3' \
        'NoNewPrivileges=yes' 'ProtectSystem=strict' 'ProtectHome=yes' \
        'PrivateTmp=yes' 'PrivateDevices=yes' 'ProtectKernelTunables=yes' \
        'ProtectKernelModules=yes' 'ProtectControlGroups=yes' 'ProtectClock=yes' \
        'ProtectProc=invisible' 'RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX' \
        'RestrictNamespaces=yes' 'RestrictRealtime=yes' 'RestrictSUIDSGID=yes' \
        'LockPersonality=yes' 'SystemCallArchitectures=native' \
        'SystemCallFilter=@system-service' 'CapabilityBoundingSet=' 'UMask=0077'; do
        assert_line "$line" "$unit" "deploy/leadbuzz.service must carry"
    done
    if grep -q '^MemoryDenyWriteExecute=' "$unit"; then
        fail "deploy/leadbuzz.service must not carry MemoryDenyWriteExecute until W8 says it can"
    fi
    for line in 'Type=oneshot' 'ExecStart=/opt/leadbuzz/deploy/backup.sh' \
        'ExecStartPost=/opt/leadbuzz/deploy/restore-check.sh'; do
        assert_line "$line" "$backup_unit" "deploy/leadbuzz-backup.service must carry"
    done
    for line in 'OnCalendar=*-*-* 03:15:00' 'RandomizedDelaySec=30min' 'Persistent=true'; do
        assert_line "$line" "$timer" "deploy/leadbuzz-backup.timer must carry"
    done

    mkdir -p "$verify_dir"
    for name in "${unit_files[@]}"; do
        sed -E "s|^(ExecStart(Post)?=)/opt/leadbuzz/[^ ]+|\1$(command -v true)|" \
            "$repo_root/deploy/$name" >"$verify_dir/$name"
    done
    report=$(systemd-analyze verify "$verify_dir/leadbuzz.service" \
        "$verify_dir/leadbuzz-backup.service" "$verify_dir/leadbuzz-backup.timer" 2>&1) || status=$?
    assert_eq "$status" 0 "systemd-analyze verify's exit"
    assert_eq "$report" "" "systemd-analyze verify reports"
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
cat >"$work/bin/caddy" <<'EOF'
#!/usr/bin/env bash
echo "caddy $*" >>"$FAKE_CALLS"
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
run_case case_caddyfile_rendered "(d) the Caddyfile renders to the spec's site block"
run_case case_install_twice "(e) a second install reloads nothing"
run_case case_units_verify "(f) the three unit files verify"

# 2. Nothing is left behind: no process from the tree, and not the tree

# The pattern is the tree's own random path, which no process started before
# this test can have in its command line.
assert_eq "$(pgrep -f "$work/" || true)" "" "a process from the throwaway tree is still running"
rm -rf "$work"
[[ ! -e "$work" ]] || fail "the temporary directory $work is still there"

[[ "$failed" -eq 0 ]] || fail "$failed case(s) failed"
echo "all check-deploy tests passed"
