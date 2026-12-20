#!/usr/bin/env bash
set -euo pipefail

# Self-test for the deploy scripts. Every case runs against a throwaway tree
# in a temporary directory: no root, no systemd, no network, and no real
# server. Most put fake commands on PATH. The backup and restore cases run for
# real instead: pg_dump reads the dev database and writes nothing to it, and
# the dump, its offsite copy, and the dead man's listener live in the temporary
# directory and on loopback. The restore check's scratch database, and the
# throwaway database that stands in for the live one where a case has to
# change it, are dropped before the run ends.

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

# Removes each of $work's children named in $@, and nothing else: every path
# is under $work, and an empty $work is an error rather than the root.
wipe() {
    local path
    for path in "$@"; do
        rm -rf "${work:?}/${path:?}"
    done
}

# Drops the throwaway database of section 6, if a case left it behind. Quiet:
# at exit there is nothing left to report to, and the next case's own
# assertions see a database that stayed.
drop_source_db() {
    [[ -n "${source_db:-}" ]] || return 0
    psql "${dev_url:-postgres:///leadbuzz_dev?host=/var/run/postgresql}" -At -q -v ON_ERROR_STOP=1 \
        -c "drop database if exists \"$source_db\" with (force)" >/dev/null 2>&1 || true
}

work=$(mktemp -d /tmp/leadbuzz-check-deploy.XXXXXX)
# The dead man's listener of section 5, from when it is started until it is
# stopped; a run that fails in between must not leave it running.
ping_pid=''
# The throwaway database of section 6, named here so the exit trap can drop it
# after a case that failed before its own end.
source_db="leadbuzz_check_source_${work##*.}"
trap 'drop_source_db; [[ -z "$ping_pid" ]] || kill "$ping_pid" 2>/dev/null || true; rm -rf "$work"' EXIT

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
    rm -rf "${work:?}/opt" "${work:?}/etc"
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

# 3. scripts/deploy.sh: preflight, build, copy, install, prove

# A throwaway repository as `just deploy` runs from it: scripts/deploy.sh,
# deploy/, and the real .gitignore in place, a deploy.env, on main, clean, and
# pushed. A bare repository beside it stands in for the remote, so "pushed" is
# real git state; nothing leaves the machine. $fake_bin holds the commands the
# script calls, each of which logs its calls to $deploy_calls; the fake curl
# answers 200.
deploy_repo="$work/deploy-repo"
deploy_remote="$work/deploy-remote.git"
deploy_calls="$work/deploy-calls"
fake_bin="$work/deploy-bin"

# Runs git in the throwaway repository, whatever the developer's own git
# configuration says about identity and signing.
repo_git() {
    git -C "$deploy_repo" -c user.name=selftest -c user.email=selftest@leadbuzz.invalid \
        -c commit.gpgsign=false "$@"
}

make_deploy_repo() {
    local fake
    rm -rf "$deploy_repo" "$deploy_remote" "$fake_bin"
    mkdir -p "$deploy_repo/scripts" "$fake_bin"
    cp "$repo_root/scripts/deploy.sh" "$deploy_repo/scripts/"
    cp -r "$repo_root/deploy" "$deploy_repo/deploy"
    cp "$repo_root/.gitignore" "$deploy_repo/.gitignore"
    cat >"$deploy_repo/deploy.env" <<'EOF'
DEPLOY_HOST=203.0.113.10
DEPLOY_SSH_USER=deploy
DEPLOY_DOMAIN=leadbuzz.example
EOF
    for fake in just rsync ssh; do
        cat >"$fake_bin/$fake" <<EOF
#!/usr/bin/env bash
echo "$fake \$*" >>"\$FAKE_CALLS"
EOF
    done
    cat >"$fake_bin/curl" <<'EOF'
#!/usr/bin/env bash
echo "curl $*" >>"$FAKE_CALLS"
echo 200
EOF
    chmod +x "$fake_bin/"*

    git init -q -b main "$deploy_repo"
    git init -q --bare "$deploy_remote"
    repo_git remote add origin "$deploy_remote"
    repo_git add -A
    repo_git commit -q -m "the build being deployed"
    repo_git push -q -u origin main
    : >"$deploy_calls"
}

# Runs scripts/deploy.sh from the throwaway repository with the fakes on
# PATH. Afterwards STATUS holds the exit code, $deploy_calls what the fakes
# were asked to do, and $work/output what the script printed.
run_deploy() {
    local status=0
    PATH="$fake_bin:$PATH" FAKE_CALLS="$deploy_calls" \
        "$deploy_repo/scripts/deploy.sh" >"$work/output" 2>&1 || status=$?
    STATUS=$status
}

# A refusal of case (g): the exit is non-zero, the message names the check,
# and none of the commands the script calls ran.
assert_refused() {
    [[ "$STATUS" -ne 0 ]] || fail "the $1 check must refuse"
    assert_contains "$(cat "$work/output")" "$1" "the refusal must name the $1 check"
    assert_eq "$(cat "$deploy_calls")" "" "a command ran although the $1 check refused"
}

# (g) Each failed preflight check refuses, names the check, and runs nothing
# after it: a branch other than main, a dirty tree, an unpushed commit, and
# a missing deploy.env.
case_preflight_refuses() {
    make_deploy_repo
    repo_git checkout -q -b feature/elsewhere
    run_deploy
    assert_refused branch

    make_deploy_repo
    echo "uncommitted" >"$deploy_repo/uncommitted.txt"
    run_deploy
    assert_refused clean

    make_deploy_repo
    repo_git commit -q --allow-empty -m "not pushed"
    run_deploy
    assert_refused pushed

    make_deploy_repo
    rm "$deploy_repo/deploy.env"
    run_deploy
    assert_refused deploy.env
}

# (h) With the checks passing, build, copy, install, and prove run in order,
# with the paths of the spec, and the last line names the commit.
case_deploy_runs() {
    local commit expected
    local target=deploy@203.0.113.10
    make_deploy_repo
    commit=$(repo_git rev-parse HEAD)
    run_deploy
    assert_eq "$STATUS" 0 "the deploy"
    expected=$(printf '%s\n' \
        "just build" \
        "rsync -a $deploy_repo/server/target/release/leadbuzz $target:/opt/leadbuzz/leadbuzz.new" \
        "rsync -a $deploy_repo/deploy/ $target:/opt/leadbuzz/deploy/" \
        "ssh $target sudo env DOMAIN=leadbuzz.example /opt/leadbuzz/deploy/remote-install.sh" \
        "curl -sS -o /dev/null -w %{http_code} --max-time 2 https://leadbuzz.example/healthz")
    assert_eq "$(cat "$deploy_calls")" "$expected" "the steps, in order, with the paths of the spec"
    assert_contains "$(tail -n 1 "$work/output")" "$commit" "the last line names the deployed commit"
    assert_contains "$(tail -n 1 "$work/output")" "200" "the last line carries the answer from /healthz"
}

run_case case_preflight_refuses "(g) each failed preflight check refuses"
run_case case_deploy_runs "(h) a passing preflight deploys in order"

# 4. scripts/deploy.sh --verify: the server report

# The fake ssh runs the command it is given, so the script the report sends
# over SSH runs in a bash on this machine: systemctl, ss, and rclone are fakes
# answering from $server_state, sudo only drops to the user it is named, and
# stat, find, and date read a throwaway "server" tree of real files with real
# modes. The fake commands log their calls to $verify_calls.
verify_bin="$work/verify-bin"
server="$work/server"
server_env="$server/etc/leadbuzz"
dump_dir="$server/var/backups/leadbuzz"
server_state="$work/server-state"
verify_calls="$work/verify-calls"
unit_copy="$deploy_repo/deploy/leadbuzz.service"
dump="leadbuzz-20261219-031500.dump"

# A healthy server: both environment files 0600, a dump three hours old that
# the offsite remote lists, and every fact the fakes answer as a deploy leaves
# it. Values are as systemctl show prints them: RestrictAddressFamilies comes
# back in another order than the unit file writes it, SystemCallFilter as the
# names of the syscalls it allows, CapabilityBoundingSet as nothing.
make_server() {
    rm -rf "$server" "$server_state"
    mkdir -p "$server_env" "$dump_dir" "$server_state"
    : >"$server_env/leadbuzz.env"
    printf 'BACKUP_RCLONE_REMOTE=offsite\n' >"$server_env/backup.env"
    chmod 600 "$server_env/leadbuzz.env" "$server_env/backup.env"
    touch -d '3 hours ago' "$dump_dir/$dump"
    cat >"$server_state/app.props" <<'EOF'
UnitFileState=enabled
Restart=always
DynamicUser=yes
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectProc=invisible
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
SystemCallArchitectures=native
SystemCallFilter=read write openat
CapabilityBoundingSet=
UMask=0077
ProtectHostname=no
EOF
    printf 'UnitFileState=enabled\n' >"$server_state/timer"
    cat >"$server_state/backup.props" <<'EOF'
ExecMainStatus=0
Result=success
ExecMainExitTimestamp=Sun 2026-12-20 03:41:02 UTC
EOF
    cat >"$server_state/listen" <<'EOF'
tcp LISTEN 0 4096 [::]:80 [::]:* users:(("caddy",pid=812,fd=7))
tcp LISTEN 0 4096 [::]:443 [::]:* users:(("caddy",pid=812,fd=9))
udp UNCONN 0 0 [::]:443 [::]:* users:(("caddy",pid=812,fd=10))
tcp LISTEN 0 4096 *:22 *:* users:(("sshd",pid=700,fd=3),("systemd",pid=1,fd=58))
tcp LISTEN 0 128 127.0.0.1:8080 0.0.0.0:* users:(("leadbuzz",pid=901,fd=3))
tcp LISTEN 0 244 127.0.0.1:5432 0.0.0.0:* users:(("postgres",pid=921,fd=5))
EOF
    echo "$dump" >"$server_state/offsite"
    : >"$verify_calls"
}

# The commands the report calls. just, rsync, and curl are the deploy path's
# fakes, so a report that ran the deploy by mistake would still touch nothing.
make_verify_bin() {
    local name
    rm -rf "$verify_bin"
    mkdir -p "$verify_bin"
    for name in just rsync curl; do
        cp "$fake_bin/$name" "$verify_bin/"
    done
    cat >"$verify_bin/ssh" <<'EOF'
#!/usr/bin/env bash
echo "ssh $*" >>"$FAKE_CALLS"
exec bash -c "$2"
EOF
    cat >"$verify_bin/sudo" <<'EOF'
#!/usr/bin/env bash
while [[ "${1:-}" == -* ]]; do
    [[ "$1" == -u ]] && shift
    shift
done
exec "$@"
EOF
    cat >"$verify_bin/systemctl" <<'EOF'
#!/usr/bin/env bash
echo "systemctl $*" >>"$FAKE_CALLS"
case $2 in
    leadbuzz.service) table="$FAKE_SERVER_STATE/app.props" ;;
    leadbuzz-backup.timer) table="$FAKE_SERVER_STATE/timer" ;;
    leadbuzz-backup.service) table="$FAKE_SERVER_STATE/backup.props" ;;
    *) echo "Unit $2 could not be found." >&2; exit 4 ;;
esac
value_only=0
for arg in "$@"; do
    [[ "$arg" == --value ]] && value_only=1
done
next=0
for arg in "$@"; do
    if [[ "$next" == 1 ]]; then
        if [[ "$value_only" == 1 ]]; then
            grep "^$arg=" "$table" | cut -d= -f2- || true
        else
            grep "^$arg=" "$table" || true
        fi
        next=0
    elif [[ "$arg" == -p ]]; then
        next=1
    fi
done
EOF
    cat >"$verify_bin/ss" <<'EOF'
#!/usr/bin/env bash
echo "ss $*" >>"$FAKE_CALLS"
cat "$FAKE_SERVER_STATE/listen"
EOF
    cat >"$verify_bin/rclone" <<'EOF'
#!/usr/bin/env bash
echo "rclone $*" >>"$FAKE_CALLS"
cat "$FAKE_SERVER_STATE/offsite"
EOF
    chmod +x "$verify_bin/"*
}

# Runs scripts/deploy.sh --verify from the throwaway repository with the
# server's paths pointed into the throwaway tree. Afterwards STATUS holds the
# exit code, $work/output the six lines of the report, and $verify_calls what
# the fake commands were asked to do.
run_verify() {
    local status=0
    PATH="$verify_bin:$PATH" FAKE_CALLS="$verify_calls" FAKE_SERVER_STATE="$server_state" \
        ENV_FILES="$server_env/leadbuzz.env $server_env/backup.env" BACKUP_ENV="$server_env/backup.env" \
        DUMP_DIR="$dump_dir" RCLONE_CONF="$server/var/lib/leadbuzz-backup/rclone.conf" \
        "$deploy_repo/scripts/deploy.sh" --verify >"$work/output" 2>&1 || status=$?
    STATUS=$status
}

# The report's line $1, counting from 1.
report_line() {
    sed -n "${1}p" "$work/output"
}

# Fails unless the report has six lines, the lines whose numbers are the
# arguments are the only ones that failed, and the exit is non-zero.
assert_report_fails() {
    local n
    [[ "$STATUS" -ne 0 ]] || fail "the report must exit non-zero"
    assert_eq "$(wc -l <"$work/output")" 6 "the report's line count"
    for n in 1 2 3 4 5 6; do
        if [[ " $* " == *" $n "* ]]; then
            [[ "$(report_line "$n")" == FAIL\ * ]] || fail "line $n must fail: $(report_line "$n")"
        else
            [[ "$(report_line "$n")" == ok\ * ]] || fail "line $n must pass: $(report_line "$n")"
        fi
    done
}

# (i) A healthy server: six lines, one per check of the spec, in its order,
# each ok, and the exit is 0. The facts were read over SSH as root, through
# systemctl show and a socket listing, and the offsite listing was read as the
# backup user, from its own rclone config.
case_report_all_good() {
    local n
    make_server
    run_verify
    assert_eq "$STATUS" 0 "the report's exit"
    assert_eq "$(wc -l <"$work/output")" 6 "the report's line count"
    for n in 1 2 3 4 5 6; do
        [[ "$(report_line "$n")" == ok\ * ]] || fail "line $n is not ok: $(report_line "$n")"
    done
    assert_contains "$(report_line 1)" "app unit: enabled, Restart=always" "line 1, the app unit"
    assert_contains "$(report_line 2)" "hardening:" "line 2, the hardening"
    assert_contains "$(report_line 2)" "SystemCallFilter: 3 syscalls allowed" "line 2 names the syscall filter it cannot compare"
    assert_contains "$(report_line 3)" "environment files: 2 of 2 are 0600 or stricter" "line 3, the environment files"
    assert_contains "$(report_line 4)" "listeners: 4 public sockets, held by caddy or sshd only" "line 4, the listeners"
    assert_contains "$(report_line 5)" "backup timer: enabled, the last run exited 0" "line 5, the backup timer"
    assert_contains "$(report_line 6)" "backup dump: $dump, 3 hours old, listed offsite" "line 6, the dump"
    assert_eq "$(grep -c -E '^(just|rsync) ' "$verify_calls" || true)" 0 "the report must not deploy"
    assert_contains "$(cat "$verify_calls")" "ssh deploy@203.0.113.10 sudo env " "the facts are read over SSH, as root"
    assert_contains "$(cat "$verify_calls")" "systemctl show leadbuzz.service -p UnitFileState -p Restart -p DynamicUser" "the unit's settings are asked of systemctl show"
    assert_contains "$(cat "$verify_calls")" "ss -lntupH" "the socket listing"
    assert_contains "$(cat "$verify_calls")" "rclone --config $server/var/lib/leadbuzz-backup/rclone.conf lsf offsite:" "the offsite listing, read as the backup user"
}

# (j) Four faults: an environment file 0644, a hardening property the server
# no longer reports, the app on 0.0.0.0:8080, and a dump 30 hours old. Alone,
# each fails its own line and no other, and makes the exit non-zero; together,
# each still fails its own line.
case_report_faults() {
    make_server
    chmod 644 "$server_env/leadbuzz.env"
    run_verify
    assert_report_fails 3
    assert_contains "$(report_line 3)" "leadbuzz.env is 0644" "the wide environment file"

    make_server
    sed -i '/^ProtectHome=yes$/d' "$server_state/app.props"
    run_verify
    assert_report_fails 2
    assert_contains "$(report_line 2)" "ProtectHome: not reported by the server (the unit file says yes)" "the lost hardening property"

    make_server
    echo 'tcp LISTEN 0 128 0.0.0.0:8080 0.0.0.0:* users:(("leadbuzz",pid=901,fd=4))' >>"$server_state/listen"
    run_verify
    assert_report_fails 4
    assert_contains "$(report_line 4)" "0.0.0.0:8080 is leadbuzz" "the app on a wildcard address"

    make_server
    touch -d '30 hours ago' "$dump_dir/$dump"
    run_verify
    assert_report_fails 6
    assert_contains "$(report_line 6)" "is 30 hours old (the limit is 26)" "the old dump"

    make_server
    chmod 644 "$server_env/leadbuzz.env"
    sed -i '/^ProtectHome=yes$/d' "$server_state/app.props"
    echo 'tcp LISTEN 0 128 0.0.0.0:8080 0.0.0.0:* users:(("leadbuzz",pid=901,fd=4))' >>"$server_state/listen"
    touch -d '30 hours ago' "$dump_dir/$dump"
    run_verify
    assert_report_fails 2 3 4 6
}

# (j, continued) The rest of what a line can fail on: the app unit disabled at
# boot, a missing environment file, the timer disabled, a failed backup, a
# backup that never ran, no dump at all, and a dump the offsite remote lacks.
case_report_more_faults() {
    make_server
    sed -i 's/^UnitFileState=enabled$/UnitFileState=disabled/' "$server_state/app.props"
    run_verify
    assert_report_fails 1
    assert_contains "$(report_line 1)" "UnitFileState=disabled" "the disabled app unit"

    make_server
    rm "$server_env/leadbuzz.env"
    run_verify
    assert_report_fails 3
    assert_contains "$(report_line 3)" "leadbuzz.env is missing" "the missing environment file"

    make_server
    printf 'UnitFileState=disabled\n' >"$server_state/timer"
    run_verify
    assert_report_fails 5
    assert_contains "$(report_line 5)" "backup timer: disabled," "the disabled timer"

    make_server
    sed -i 's/^ExecMainStatus=0$/ExecMainStatus=1/; s/^Result=success$/Result=exit-code/' "$server_state/backup.props"
    run_verify
    assert_report_fails 5
    assert_contains "$(report_line 5)" "the last run failed (exit 1, exit-code)" "the failed backup"

    make_server
    sed -i '/^ExecMainExitTimestamp=/d' "$server_state/backup.props"
    run_verify
    assert_report_fails 5
    assert_contains "$(report_line 5)" "the last run has not happened yet" "the backup that never ran"

    make_server
    rm "$dump_dir/$dump"
    run_verify
    assert_report_fails 6
    assert_contains "$(report_line 6)" "no dump in $dump_dir" "the missing dump"

    make_server
    rm -rf "$dump_dir"
    run_verify
    assert_report_fails 6
    assert_contains "$(report_line 6)" "no dump in $dump_dir" "the dump directory of a server that has not backed up yet"

    make_server
    : >"$server_state/offsite"
    run_verify
    assert_report_fails 6
    assert_contains "$(report_line 6)" "not listed offsite" "the dump the offsite remote lacks"
}

# The acceptance criterion's own proof: a property the unit file gains is
# checked without the script changing. The copy of the unit gains
# ProtectHostname=yes; asked for it, the server answers with the default of a
# unit without it, and the hardening line fails naming the property. With the
# server carrying the setting too, the line passes again.
case_added_property() {
    cp "$repo_root/deploy/leadbuzz.service" "$unit_copy"
    make_server
    sed -i 's/^ProtectHome=yes$/ProtectHome=yes\nProtectHostname=yes/' "$unit_copy"
    run_verify
    assert_report_fails 2
    assert_contains "$(report_line 2)" "ProtectHostname=no (the unit file says yes)" "the added property"
    assert_contains "$(cat "$verify_calls")" "-p ProtectHostname" "the report asked the server for the added property"

    echo 'ProtectHostname=yes' >>"$server_state/app.props"
    run_verify
    assert_eq "$STATUS" 0 "with the server carrying the added property, the report's exit"
    assert_contains "$(report_line 2)" "ok" "with the server carrying the added property, the hardening line"
    cp "$repo_root/deploy/leadbuzz.service" "$unit_copy"
}

make_deploy_repo
make_verify_bin
run_case case_report_all_good "(i) a healthy server reports six ok lines"
run_case case_report_faults "(j) each of the four faults fails its own line"
run_case case_report_more_faults "(j, continued) each remaining fault fails its own line"
run_case case_added_property "a property added to a copy of the unit is checked"

# The recipes, the example, and the ignore: `just --list` shows deploy and
# deploy-check, deploy.env.example sets the three variables and nothing else,
# and git ignores deploy.env.
recipes=$(just --justfile "$repo_root/justfile" --working-directory "$repo_root" --list)
grep -q -E '^\s+deploy$' <<<"$recipes" || fail "just --list does not show deploy"
grep -q -E '^\s+deploy-check$' <<<"$recipes" || fail "just --list does not show deploy-check"
assert_eq "$(grep -E '^[A-Za-z_][A-Za-z0-9_]*=' "$repo_root/deploy.env.example" | cut -d= -f1 | sort)" \
    "DEPLOY_DOMAIN
DEPLOY_HOST
DEPLOY_SSH_USER" "the variables deploy.env.example sets"
git -C "$repo_root" check-ignore -q deploy.env || fail "git does not ignore deploy.env"
pass "the deploy and deploy-check recipes, deploy.env.example, and the ignore of deploy.env"

# 5. deploy/backup.sh: dump, copy offsite, prune, ping

# backup.sh runs for real, with the commands it names. pg_dump reads the dev
# database and writes nothing to it. rclone copies to a remote that is a local
# directory, $offsite_dir, named "offsite" in a config file of its own, so the
# remote's root is that directory as a bucket's root is an S3 remote's. curl is
# answered by a dead man's listener on loopback, an HTTP server whose log,
# $ping_log, has a line a request. The dumps go to $backup_dir. The settings
# arrive in the environment, as leadbuzz-backup.service hands them over from
# backup.env.
backup_script="$repo_root/deploy/backup.sh"
backup_dir="$work/backups"
offsite_dir="$work/offsite"
rclone_conf="$work/rclone.conf"
ping_root="$work/ping-root"
ping_log="$work/ping.log"
ping_port=''
# The database the self-test dumps: DATABASE_URL, or the dev machine's socket.
dev_url="${DATABASE_URL:-postgres:///leadbuzz_dev?host=/var/run/postgresql}"

# An empty dump directory, an empty offsite remote, and a clear listener log.
make_backup_tree() {
    wipe backups offsite
    mkdir -p "$backup_dir" "$offsite_dir"
    printf '[offsite]\ntype = alias\nremote = %s\n' "$offsite_dir" >"$rclone_conf"
    : >"$ping_log"
}

# A port of loopback that nothing was listening on a moment ago.
free_port() {
    python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'
}

# Starts the dead man's listener on a free port of loopback and waits until it
# takes connections. Its root holds an empty file a request the cases send, so
# each is answered 200 as a dead man's service answers a ping, and its log,
# $ping_log, has a line a request. A connection opened and closed without a
# request is not logged, so the log still has a line a request only.
start_ping_listener() {
    local attempt
    mkdir -p "$ping_root"
    touch "$ping_root/success" "$ping_root/after-a-failed-dump" "$ping_root/after-a-failed-copy"
    ping_port=$(free_port)
    python3 -m http.server --bind 127.0.0.1 --directory "$ping_root" "$ping_port" >>"$ping_log" 2>&1 &
    ping_pid=$!
    for ((attempt = 0; attempt < 100; attempt++)); do
        if (exec 3<>"/dev/tcp/127.0.0.1/$ping_port") 2>/dev/null; then return 0; fi
        sleep 0.1
    done
    fail "the dead man's listener takes no connections"
}

stop_ping_listener() {
    [[ -n "$ping_pid" ]] || return 0
    kill "$ping_pid" 2>/dev/null || true
    wait "$ping_pid" 2>/dev/null || true
    ping_pid=''
}

# The requests the listener has logged.
ping_count() {
    grep -c '"GET ' "$ping_log" || true
}

# Runs backup.sh on the database URL $1, with the rclone remote $3 names in
# its config file ("offsite" unless given), and, when $2 is given, with that
# as the dead man's URL; without a second argument that URL is not set at all.
# The script runs under a time zone other than UTC, so a dump named in local
# time cannot pass. Afterwards STATUS holds the exit code and $work/output
# what the script printed.
run_backup() {
    local status=0
    local settings=(LEADBUZZ_DATABASE_URL="$1" BACKUP_RCLONE_REMOTE="${3:-offsite}"
        DUMP_DIR="$backup_dir" RCLONE_CONF="$rclone_conf" TZ=Asia/Jakarta)
    [[ -z "${2:-}" ]] || settings+=(BACKUP_PING_URL="$2")
    env "${settings[@]}" "$backup_script" >"$work/output" 2>&1 || status=$?
    STATUS=$status
}

# backup.sh takes its settings from its environment, so the unit that runs it
# has to hand them over: it runs the backup as the backup user and reads
# /etc/leadbuzz/backup.env itself, as root, since that file is root-only.
case_backup_unit_hands_over_settings() {
    local unit="$repo_root/deploy/leadbuzz-backup.service"
    assert_line 'User=leadbuzz-backup' "$unit" "deploy/leadbuzz-backup.service must run the backup as"
    assert_line 'EnvironmentFile=/etc/leadbuzz/backup.env' "$unit" "deploy/leadbuzz-backup.service must read the backup's settings from"
}

# deploy/backup.env.example sets the three settings and nothing else.
case_backup_env_example() {
    assert_eq "$(grep -E '^[A-Za-z_][A-Za-z0-9_]*=' "$repo_root/deploy/backup.env.example" | cut -d= -f1 | sort)" \
        "BACKUP_PING_URL
BACKUP_RCLONE_REMOTE
LEADBUZZ_DATABASE_URL" "the variables backup.env.example sets"
}

# (k) After a run the dump directory holds one dump, named for the moment of
# the run in UTC; pg_restore --list reads it, which a text dump does not pass;
# and the offsite remote lists it and holds the same bytes.
case_backup_round_trip() {
    local before after dumps stamp made
    make_backup_tree
    before=$(date -u +%s)
    run_backup "$dev_url"
    after=$(date -u +%s)
    assert_eq "$STATUS" 0 "the backup"
    dumps=$(ls -A "$backup_dir")
    [[ "$dumps" =~ ^leadbuzz-([0-9]{8}-[0-9]{6})\.dump$ ]] ||
        fail "the dump directory must hold one dump named leadbuzz-<UTC timestamp>.dump; it holds: '$dumps'"
    stamp=${BASH_REMATCH[1]}
    made=$(date -u -d "${stamp:0:4}-${stamp:4:2}-${stamp:6:2} ${stamp:9:2}:${stamp:11:2}:${stamp:13:2}" +%s)
    ((made >= before && made <= after)) ||
        fail "the dump's name must stamp the run in UTC: '$dumps' names $(date -u -d "@$made" '+%Y-%m-%d %H:%M:%S'), and the run was between $(date -u -d "@$before" '+%Y-%m-%d %H:%M:%S') and $(date -u -d "@$after" '+%Y-%m-%d %H:%M:%S')"
    pg_restore --list "$backup_dir/$dumps" >/dev/null ||
        fail "pg_restore --list cannot read the dump"
    assert_line "$dumps" <(rclone --config "$rclone_conf" lsf offsite:) "the offsite remote must list"
    assert_same_file "$offsite_dir/$dumps" "$backup_dir/$dumps" "the offsite copy is not the dump"
}

# (l) A dump 8 days old is deleted and one 6 days old is kept. A file that is
# not a dump is left alone, and pruning is local: the offsite remote keeps
# what it was given.
case_backup_prunes() {
    make_backup_tree
    touch -d '8 days ago' "$backup_dir/leadbuzz-20260101-031500.dump"
    touch -d '6 days ago' "$backup_dir/leadbuzz-20260103-031500.dump"
    touch -d '30 days ago' "$backup_dir/notes.txt"
    run_backup "$dev_url"
    assert_eq "$STATUS" 0 "the backup"
    [[ ! -e "$backup_dir/leadbuzz-20260101-031500.dump" ]] || fail "a dump 8 days old must be deleted"
    [[ -e "$backup_dir/leadbuzz-20260103-031500.dump" ]] || fail "a dump 6 days old must be kept"
    [[ -e "$backup_dir/notes.txt" ]] || fail "a file that is not a dump must be kept"
    assert_eq "$(find "$backup_dir" -mindepth 1 | wc -l | tr -d ' ')" 3 "the dump directory afterwards: the two kept files and the new dump"
    assert_eq "$(rclone --config "$rclone_conf" lsf offsite: | wc -l | tr -d ' ')" 1 "the offsite remote afterwards: the new dump only"
}

# (m) The dead man is requested once after a success, and never without a
# URL, nor after a failure: a database pg_dump cannot reach, or a remote the
# config file does not name. A failed run leaves no dump behind.
case_backup_pings() {
    make_backup_tree
    run_backup "$dev_url"
    assert_eq "$STATUS" 0 "the backup without a ping URL"
    assert_eq "$(ping_count)" 0 "the requests without a ping URL"

    make_backup_tree
    run_backup "$dev_url" "http://127.0.0.1:$ping_port/success"
    assert_eq "$STATUS" 0 "the backup with a ping URL"
    assert_eq "$(ping_count)" 1 "the requests after a success"

    make_backup_tree
    run_backup "postgres://nobody:nope@127.0.0.1:$(free_port)/nowhere" "http://127.0.0.1:$ping_port/after-a-failed-dump"
    [[ "$STATUS" -ne 0 ]] || fail "a database pg_dump cannot reach must make the run exit non-zero"
    assert_eq "$(ping_count)" 0 "the requests after a failed dump"
    assert_eq "$(ls -A "$backup_dir")" "" "the dumps a failed run leaves behind"
    assert_eq "$(ls -A "$offsite_dir")" "" "what a failed run copied offsite"

    make_backup_tree
    run_backup "$dev_url" "http://127.0.0.1:$ping_port/after-a-failed-copy" nowhere
    [[ "$STATUS" -ne 0 ]] || fail "a remote the config file does not name must make the run exit non-zero"
    assert_eq "$(ping_count)" 0 "the requests after a failed copy"
}

run_case case_backup_unit_hands_over_settings "the unit hands backup.sh its settings"
run_case case_backup_env_example "backup.env.example sets the three settings"
start_ping_listener
run_case case_backup_round_trip "(k) a backup dumps, and the offsite remote lists the dump"
run_case case_backup_prunes "(l) a dump older than 7 days is pruned, and nothing else is"
run_case case_backup_pings "(m) the dead man is requested once after a success and never after a failure"
stop_ping_listener

# 6. deploy/restore-check.sh: the newest dump, restored into a scratch
#    database and compared with the live database

# restore-check.sh runs for real, with the commands it names. It reads the
# dumps from $backup_dir and creates and drops its scratch database, as on the
# server, on the dev server. Where a case has to change the live database, a
# throwaway database, $source_db, stands in for it: the dev database's data is
# never written. That database has a migrations table with one row and an
# empty jobs table, as the dev database has.
restore_script="$repo_root/deploy/restore-check.sh"
scratch_db=leadbuzz_restore_check

# The databases of the dev server whose name starts with leadbuzz_: the dev
# database, and a scratch or throwaway database a case left behind.
leadbuzz_databases() {
    psql "$dev_url" -At -v ON_ERROR_STOP=1 -c "select datname from pg_database where datname ~ '^leadbuzz_' order by 1"
}

# The rows pg_database has for the scratch database: 0 once the check, or the
# exit trap, dropped it.
scratch_databases() {
    psql "$dev_url" -At -v ON_ERROR_STOP=1 -c "select count(*) from pg_database where datname = '$scratch_db'"
}

# Creates $source_db and its two tables. Afterwards SOURCE_URL is its URL, on
# the route of $dev_url.
make_source_db() {
    drop_source_db
    psql "$dev_url" -At -q -v ON_ERROR_STOP=1 -c "create database \"$source_db\" template template0" >/dev/null
    SOURCE_URL=$(DATABASE_URL="$dev_url" "$repo_root/scripts/e2e-pg-env.sh" --database "$source_db")
    psql "$SOURCE_URL" -At -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
create table _sqlx_migrations (version bigint primary key, success boolean not null);
create table jobs (id bigint primary key);
insert into _sqlx_migrations values (1, true);
SQL
}

# Dumps the throwaway database with pg_dump, as backup.sh does, into the dump
# directory.
dump_source_db() {
    pg_dump --no-password --format=custom --file="$backup_dir/leadbuzz-$(date -u +%Y%m%d-%H%M%S).dump" "$SOURCE_URL"
}

# Prints the URL $1 with its database moved from the path into a dbname
# parameter of the query. libpq prefers that parameter to the path.
dbname_url() {
    local scheme authority path query
    [[ "$1" =~ ^(postgres(ql)?)://([^/?#]*)([^?#]*)(\?[^#]*)? ]] || fail "not a URL: $1"
    scheme=${BASH_REMATCH[1]} authority=${BASH_REMATCH[3]} path=${BASH_REMATCH[4]} query=${BASH_REMATCH[5]-}
    query=${query#\?}
    if [[ -n "$query" ]]; then query="&$query"; fi
    printf '%s://%s/?dbname=%s%s\n' "$scheme" "$authority" "${path#/}" "$query"
}

# Runs restore-check.sh on the database at URL $1, reading the dumps from
# $backup_dir. Afterwards STATUS holds the exit code and $work/output what the
# script printed.
run_restore_check() {
    local status=0
    env LEADBUZZ_DATABASE_URL="$1" DUMP_DIR="$backup_dir" "$restore_script" >"$work/output" 2>&1 || status=$?
    STATUS=$status
}

# The databases of the dev server before any case here ran; each case ends
# with the same list.
databases_before=$(leadbuzz_databases)

# (n) Right after a backup of the dev database, the check passes. It names the
# latest migration and every table in public with the count the live database
# has, and the scratch database is gone.
case_restore_check_passes() {
    local table live
    make_backup_tree
    run_backup "$dev_url"
    assert_eq "$STATUS" 0 "the backup before the check"
    run_restore_check "$dev_url"
    assert_eq "$STATUS" 0 "the restore check on a current dump"
    while IFS= read -r table; do
        live=$(psql "$dev_url" -At -v ON_ERROR_STOP=1 -c "select count(*) from public.\"$table\"")
        assert_contains "$(cat "$work/output")" "ok   $table: $live $([[ "$live" -eq 1 ]] && echo row || echo rows) in the dump and live" "the check's line for $table"
    done < <(psql "$dev_url" -At -v ON_ERROR_STOP=1 \
        -c "select table_name from information_schema.tables where table_schema = 'public' and table_type = 'BASE TABLE' order by 1")
    assert_contains "$(cat "$work/output")" "ok   latest migration: " "the check's line for the latest migration"
    assert_eq "$(scratch_databases)" 0 "the scratch databases after the check"
    assert_eq "$(leadbuzz_databases)" "$databases_before" "the databases after the check"
}

# (o) A dump taken before a row was added to the live database: the check
# names the table with both counts, exits non-zero, and the scratch database
# is gone all the same.
case_restore_check_names_table() {
    local output
    make_backup_tree
    make_source_db
    dump_source_db
    psql "$SOURCE_URL" -At -q -v ON_ERROR_STOP=1 -c 'insert into jobs values (1)' >/dev/null
    run_restore_check "$SOURCE_URL"
    output=$(cat "$work/output")
    [[ "$STATUS" -ne 0 ]] || fail "a dump taken before a row was added must make the check exit non-zero"
    assert_contains "$output" "FAIL jobs: the dump has 0 rows, the live database has 1 row" "the check on a stale dump"
    assert_eq "$(scratch_databases)" 0 "the scratch databases after a failed check"

    # The same through a URL that names its database in the query instead of
    # the path. There libpq prefers the query, so the scratch database's URL
    # has to leave that parameter out; kept, it would send the restore into
    # the live database.
    run_restore_check "$(dbname_url "$SOURCE_URL")"
    output=$(cat "$work/output")
    assert_contains "$output" "FAIL jobs: the dump has 0 rows, the live database has 1 row" "the check through a URL with a dbname parameter"
    assert_eq "$(scratch_databases)" 0 "the scratch databases after the check through a URL with a dbname parameter"

    # With a newer, current dump beside the stale one, the newest is the one
    # restored, and the check passes.
    dump_source_db
    run_restore_check "$SOURCE_URL"
    assert_eq "$STATUS" 0 "the restore check with a newer dump beside the stale one"
    assert_contains "$(cat "$work/output")" "ok   jobs: 1 row in the dump and live" "the line for the row only the newer dump has"
    assert_eq "$(scratch_databases)" 0 "the scratch databases after the check"
    drop_source_db
    assert_eq "$(leadbuzz_databases)" "$databases_before" "the databases after the case"
}

# (o, continued) Three dumps that differ from the live database in other ways.
# One taken before a migration ran, a migration that added a table: the check
# names the latest migration, the migrations table's new count, and the table
# the dump does not have. One whose table was dropped since: the check names
# the table the live database no longer has. And one pg_restore cannot read:
# the check exits non-zero, and the scratch database is gone all the same.
case_restore_check_names_schema() {
    local output
    make_backup_tree
    make_source_db
    dump_source_db
    psql "$SOURCE_URL" -At -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
create table leads (id bigint primary key);
insert into _sqlx_migrations values (2, true);
SQL
    run_restore_check "$SOURCE_URL"
    output=$(cat "$work/output")
    [[ "$STATUS" -ne 0 ]] || fail "a dump taken before a migration ran must make the check exit non-zero"
    assert_contains "$output" "FAIL latest migration: the dump has 1, the live database has 2" "the line for the latest migration"
    assert_contains "$output" "FAIL _sqlx_migrations: the dump has 1 row, the live database has 2 rows" "the migrations table's line"
    assert_contains "$output" "FAIL leads: in the live database, not in the dump" "the added table's line"
    assert_contains "$output" "ok   jobs: 0 rows in the dump and live" "the unchanged table's line"
    assert_eq "$(scratch_databases)" 0 "the scratch databases after a failed check"

    make_backup_tree
    make_source_db
    dump_source_db
    psql "$SOURCE_URL" -At -q -v ON_ERROR_STOP=1 -c 'drop table jobs' >/dev/null
    run_restore_check "$SOURCE_URL"
    output=$(cat "$work/output")
    [[ "$STATUS" -ne 0 ]] || fail "a dump of a table the live database no longer has must make the check exit non-zero"
    assert_contains "$output" "FAIL jobs: in the dump, not in the live database" "the dropped table's line"
    assert_contains "$output" "ok   _sqlx_migrations: 1 row in the dump and live" "the unchanged table's line"
    assert_eq "$(scratch_databases)" 0 "the scratch databases after a failed check"

    make_backup_tree
    printf 'not a dump' >"$backup_dir/leadbuzz-20991231-000000.dump"
    run_restore_check "$SOURCE_URL"
    [[ "$STATUS" -ne 0 ]] || fail "a dump pg_restore cannot read must make the check exit non-zero"
    assert_eq "$(scratch_databases)" 0 "the scratch databases after a failed restore"

    drop_source_db
    assert_eq "$(leadbuzz_databases)" "$databases_before" "the databases after the case"
}

run_case case_restore_check_passes "(n) after a backup, the restore check passes and no scratch database remains"
run_case case_restore_check_names_table "(o) a dump from before a row was added: the table is named, the exit is non-zero, no scratch database remains"
run_case case_restore_check_names_schema "(o, continued) a dump from before a migration, one of a dropped table, and one that cannot be read are each named, and the scratch database is gone"

# 7. Nothing is left behind: no process from the tree, not the tree, and no
#    database

# The pattern is the tree's own random path, which no process started before
# this test can have in its command line.
assert_eq "$(pgrep -f "$work/" || true)" "" "a process from the throwaway tree is still running"
drop_source_db
assert_eq "$(leadbuzz_databases)" "$databases_before" "the databases the run left behind"
rm -rf "$work"
[[ ! -e "$work" ]] || fail "the temporary directory $work is still there"

[[ "$failed" -eq 0 ]] || fail "$failed case(s) failed"
echo "all check-deploy tests passed"
