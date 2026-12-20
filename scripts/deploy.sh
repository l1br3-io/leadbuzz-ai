#!/usr/bin/env bash

# The dev-machine half of a deploy, one function per step of the spec's
# procedure: preflight, build, copy, install, prove. With --verify it deploys
# nothing: it reads the server's facts over SSH and prints the spec's server
# report, one line a check, and exits non-zero when a line failed.
#
# Reads DEPLOY_HOST, DEPLOY_SSH_USER, and DEPLOY_DOMAIN from deploy.env in the
# repository root. Never touches /etc/leadbuzz/*.env on the server: a new key
# is added there by hand.
#
# Every command it calls and every server path it writes is a variable with
# its production default, overridable from the environment, so the self-test
# can run it on a throwaway repository with fake commands on PATH.
set -euo pipefail

REPO_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
BINARY=server/target/release/leadbuzz

GIT="${GIT:-git}"
JUST="${JUST:-just}"
RSYNC="${RSYNC:-rsync}"
SSH="${SSH:-ssh}"
CURL="${CURL:-curl}"
SLEEP="${SLEEP:-sleep}"
REMOTE_DIR="${REMOTE_DIR:-/opt/leadbuzz}"
STAGING_DIR="${STAGING_DIR:-/opt/leadbuzz/deploy}"
PROVE_ATTEMPTS="${PROVE_ATTEMPTS:-30}"

# What the report (--verify) looks at on the server. The unit file is the one
# list of the settings it checks. SSH is how the deploy reaches the server, so
# sshd is allowed a public socket beside Caddy.
UNIT_FILE="${UNIT_FILE:-$REPO_ROOT/deploy/leadbuzz.service}"
APP_UNIT="${APP_UNIT:-leadbuzz.service}"
BACKUP_TIMER="${BACKUP_TIMER:-leadbuzz-backup.timer}"
BACKUP_UNIT="${BACKUP_UNIT:-leadbuzz-backup.service}"
ENV_FILES="${ENV_FILES:-/etc/leadbuzz/leadbuzz.env /etc/leadbuzz/backup.env}"
BACKUP_ENV="${BACKUP_ENV:-/etc/leadbuzz/backup.env}"
DUMP_DIR="${DUMP_DIR:-/var/backups/leadbuzz}"
BACKUP_USER="${BACKUP_USER:-leadbuzz-backup}"
RCLONE_CONF="${RCLONE_CONF:-/var/lib/leadbuzz-backup/rclone.conf}"
PUBLIC_ALLOWED="${PUBLIC_ALLOWED:-caddy sshd}"
DUMP_MAX_AGE=26

refuse() {
    echo "deploy: refusing: $*" >&2
    exit 1
}

# Refuses unless this is a clean, pushed main with a deploy.env, naming the
# check that failed.
preflight() {
    local branch dirty ahead
    branch=$("$GIT" -C "$REPO_ROOT" branch --show-current)
    [[ "$branch" == main ]] || refuse "the branch is '$branch', not main"
    dirty=$("$GIT" -C "$REPO_ROOT" status --porcelain)
    [[ -z "$dirty" ]] || refuse "the tree is not clean:
$dirty"
    if ! ahead=$("$GIT" -C "$REPO_ROOT" rev-list --count '@{upstream}..HEAD' 2>/dev/null); then
        refuse "main has no upstream, so the commit is not pushed"
    fi
    [[ "$ahead" -eq 0 ]] || refuse "$ahead commit(s) on main are not pushed"
    [[ -f "$REPO_ROOT/deploy.env" ]] || refuse "deploy.env is missing; copy deploy.env.example"
}

# Reads deploy.env as data, one KEY=value a line: nothing in it runs. Refuses
# a value that is missing or holds more than a host name, a user name, or a
# domain, since each one reaches the server inside a command line.
read_deploy_env() {
    local line
    DEPLOY_HOST='' DEPLOY_SSH_USER='' DEPLOY_DOMAIN=''
    while IFS= read -r line; do
        case $line in
            DEPLOY_HOST=*) DEPLOY_HOST=${line#*=} ;;
            DEPLOY_SSH_USER=*) DEPLOY_SSH_USER=${line#*=} ;;
            DEPLOY_DOMAIN=*) DEPLOY_DOMAIN=${line#*=} ;;
        esac
    done <"$REPO_ROOT/deploy.env"
    [[ "$DEPLOY_HOST" =~ ^[A-Za-z0-9.-]+$ ]] || refuse "deploy.env: DEPLOY_HOST must be a host name or address"
    [[ "$DEPLOY_SSH_USER" =~ ^[A-Za-z0-9._-]+$ ]] || refuse "deploy.env: DEPLOY_SSH_USER must be a user name"
    [[ "$DEPLOY_DOMAIN" =~ ^[A-Za-z0-9.-]+$ ]] || refuse "deploy.env: DEPLOY_DOMAIN must be a domain"
}

build() {
    (cd "$REPO_ROOT" && "$JUST" build)
}

# Copies the binary as leadbuzz.new, and the contents of deploy/ to the
# staging directory, which is where the server runs the scripts from.
copy() {
    local target="$DEPLOY_SSH_USER@$DEPLOY_HOST"
    "$RSYNC" -a "$REPO_ROOT/$BINARY" "$target:$REMOTE_DIR/leadbuzz.new"
    "$RSYNC" -a "$REPO_ROOT/deploy/" "$target:$STAGING_DIR/"
}

# Runs remote-install.sh from the staging directory as root, with the domain
# the Caddyfile is rendered for.
install_on_server() {
    "$SSH" "$DEPLOY_SSH_USER@$DEPLOY_HOST" "sudo env DOMAIN=$DEPLOY_DOMAIN $STAGING_DIR/remote-install.sh"
}

# Requests the health URL over HTTPS until it answers 200, PROVE_ATTEMPTS
# times at most. The last line names the deployed commit.
prove() {
    local url="https://$DEPLOY_DOMAIN/healthz" status attempt
    for ((attempt = 1; attempt <= PROVE_ATTEMPTS; attempt++)); do
        status=$("$CURL" -sS -o /dev/null -w '%{http_code}' --max-time 2 "$url" || true)
        if [[ "$status" == 200 ]]; then
            echo "deployed commit $("$GIT" -C "$REPO_ROOT" rev-parse HEAD): 200 from $url"
            return 0
        fi
        "$SLEEP" 1
    done
    refuse "$url did not answer 200 in $PROVE_ATTEMPTS attempts; the last answer was '${status:-none}'"
}

# The settings of the unit's [Service] section the report compares, one
# "Key=Value" a line, as deploy/leadbuzz.service writes them. Left out are the
# ones systemctl show prints in another shape (ExecStart, ExecStartPost,
# EnvironmentFile, RestartSec) and Restart, which the report's first line has.
unit_properties() {
    local section='' line
    while IFS= read -r line; do
        case $line in
            '' | '#'*) continue ;;
            '['*']') section=$line; continue ;;
            *=*) ;;
            *) continue ;;
        esac
        [[ "$section" == '[Service]' ]] || continue
        case ${line%%=*} in
            ExecStart | ExecStartPost | EnvironmentFile | Restart | RestartSec) continue ;;
        esac
        [[ "${line%%=*}" =~ ^[A-Za-z][A-Za-z0-9]*$ ]] || refuse "$UNIT_FILE: cannot ask the server for the setting '${line%%=*}'"
        printf '%s\n' "$line"
    done <"$UNIT_FILE"
}

# Gathers the report's facts on the server, as root, and prints them one a
# line: "app Key=Value" for each setting $1 names and the unit's state at boot
# and restart policy, "mode path mode", "listen address owner" for each socket
# on a wildcard address, "timer state", "backup Key=Value", "dump name
# age-in-hours", and "offsite yes" or "offsite no". The script travels on
# SSH's standard input, so nothing in it needs quoting on the way; $1 is the
# settings' names, space separated, each checked to be a bare word.
server_facts() {
    local names=$1
    [[ "$names" =~ ^[A-Za-z0-9]+( [A-Za-z0-9]+)*$ ]] || refuse "cannot ask the server for the settings '$names'"
    "$SSH" "$DEPLOY_SSH_USER@$DEPLOY_HOST" "sudo env APP=$APP_UNIT PROPS='$names' TIMER=$BACKUP_TIMER BACKUP=$BACKUP_UNIT ENV_FILES='$ENV_FILES' BACKUP_ENV=$BACKUP_ENV DUMP_DIR='$DUMP_DIR' BACKUP_USER=$BACKUP_USER RCLONE_CONF='$RCLONE_CONF' bash -s" <<'REMOTE'
set -euo pipefail

# 1. The app unit: its state at boot, its restart policy, and each setting the
#    unit file names. systemctl show prints a setting in its own form, which
#    the dev machine compares.
props=()
for name in $PROPS; do props+=(-p "$name"); done
systemctl show "$APP" -p UnitFileState -p Restart "${props[@]}" | sed 's/^/app /' || true

# 2. The environment files' modes.
for file in $ENV_FILES; do
    printf 'mode %s %s\n' "$file" "$(stat -c %a "$file" 2>/dev/null || echo missing)"
done

# 3. Every TCP and UDP socket bound to a wildcard address, with the first
#    process named as holding it. With both protocols listed, ss's columns are
#    netid, state, recv-q, send-q, local, peer, process.
ss -lntupH | awk '$5 ~ /^(\*|0\.0\.0\.0|\[::\]|\[::\*\]):/ { split($7, owner, "\""); print "listen " $5 " " owner[2] }'

# 4. The backup timer, and how the last run of the unit it starts ended.
printf 'timer %s\n' "$(systemctl show "$TIMER" -p UnitFileState --value || echo unknown)"
systemctl show "$BACKUP" -p ExecMainStatus -p Result -p ExecMainExitTimestamp | sed 's/^/backup /' || echo "backup missing=unknown"

# 5. The newest dump and its age in hours. A server that has not backed up
#    yet has no dump directory, which is not an error here.
dump=$(find "$DUMP_DIR" -maxdepth 1 -name 'leadbuzz-*.dump' -printf '%T@ %f\n' 2>/dev/null | sort -rn | head -n 1 | cut -d' ' -f2- || true)
if [[ -n "$dump" ]]; then
    printf 'dump %s %s\n' "$dump" "$(( ($(date +%s) - $(stat -c %Y "$DUMP_DIR/$dump")) / 3600 ))"
else
    echo "dump - -"
fi

# 6. Whether the offsite remote lists that dump. rclone runs as the backup
#    user, from that user's own config, with the remote backup.env names.
remote_name=$(sed -n 's/^BACKUP_RCLONE_REMOTE=//p' "$BACKUP_ENV" 2>/dev/null | head -n 1 || true)
if [[ "$dump" != - && -n "$remote_name" ]] &&
    sudo -H -u "$BACKUP_USER" rclone --config "$RCLONE_CONF" lsf "$remote_name:" 2>/dev/null | grep -qxF -- "$dump"; then
    echo "offsite yes"
else
    echo "offsite no"
fi
REMOTE
}

# $1's words, sorted and space separated: systemctl show may print a list in
# another order than the unit file writes it.
sorted_words() {
    tr ' ' '\n' <<<"$1" | sed '/^$/d' | LC_ALL=C sort | tr '\n' ' '
}

# Prints one line of the report, "ok" or "FAIL" first, and remembers a failure.
report() {
    printf '%-4s %s\n' "$1" "$2"
    [[ "$1" == ok ]] || failed=1
}

# The spec's server report, six lines in its order: the app unit, its
# hardening, the environment files, the listeners, the backup timer, and the
# last dump. Returns 1 when any line failed.
verify() {
    local properties names=() property facts line key expected shown
    local timer_state='' dump_name='-' dump_age='' offsite='no' line_text state restart
    local differences=() notes=() bad=() public_address=() public_owner=() words=() env_files=()
    local path mode owner address n=0 index dump_ok=0 count
    local -A shown_by_key=() backup=() mode_of=()
    failed=0

    properties=$(unit_properties)
    while IFS= read -r property; do
        names+=("${property%%=*}")
    done <<<"$properties"
    if ! facts=$(server_facts "${names[*]}"); then
        refuse "could not read the server's facts over SSH"
    fi
    while IFS= read -r line; do
        case $line in
            'app '*) line=${line#app }; shown_by_key[${line%%=*}]=${line#*=} ;;
            'timer '*) timer_state=${line#timer } ;;
            'backup '*) line=${line#backup }; backup[${line%%=*}]=${line#*=} ;;
            'mode '*) read -r _ path mode _ <<<"$line"; mode_of[$path]=$mode ;;
            'listen '*) read -r _ address owner _ <<<"$line"; public_address+=("$address"); public_owner+=("$owner") ;;
            'dump '*) read -r _ dump_name dump_age _ <<<"$line" ;;
            'offsite '*) offsite=${line#offsite } ;;
        esac
    done <<<"$facts"
    state=${shown_by_key[UnitFileState]-}
    restart=${shown_by_key[Restart]-}

    # 1. The app unit is enabled at boot, and restarts as its unit file says.
    expected=$(sed -n 's/^Restart=//p' "$UNIT_FILE" | head -n 1)
    if [[ "$state" == enabled && "$restart" == "$expected" ]]; then
        report ok "app unit: enabled, Restart=$restart"
    else
        report FAIL "app unit: UnitFileState=${state:-unknown}, Restart=${restart:-unknown} (the unit file says Restart=$expected)"
    fi

    # 2. Every setting of the unit's [Service] section is in force as the unit
    #    file writes it. systemctl show prints a syscall group as the names of
    #    its syscalls, so for a filter the report checks only that one is in
    #    force, and says so.
    while IFS= read -r property; do
        key=${property%%=*}
        expected=${property#*=}
        shown=''
        [[ -n "${shown_by_key[$key]+x}" ]] && shown=${shown_by_key[$key]}
        if [[ " $expected " == *" @"* ]]; then
            if [[ -z "$shown" || "$shown" == \~* ]]; then
                differences+=("$key: no syscall allow-list in force (the unit file says $expected)")
            else
                read -r -a words <<<"$shown"
                notes+=("$key: ${#words[@]} syscalls allowed (the group it names is not compared)")
            fi
        elif [[ -z "$expected" ]]; then
            [[ -z "$shown" ]] || differences+=("$key=$shown (the unit file says none)")
        elif [[ -z "${shown_by_key[$key]+x}" ]]; then
            differences+=("$key: not reported by the server (the unit file says $expected)")
        elif [[ "$(sorted_words "$shown")" != "$(sorted_words "$expected")" ]]; then
            differences+=("$key=$shown (the unit file says $expected)")
        fi
    done <<<"$properties"
    count=$(wc -l <<<"$properties")
    if [[ ${#differences[@]} -eq 0 ]]; then
        report ok "hardening: $count settings in force as the unit file writes them${notes[*]:+; ${notes[*]}}"
    else
        report FAIL "hardening: ${differences[*]}"
    fi

    # 3. The environment files are 0600 or stricter: nothing for group or other.
    read -r -a env_files <<<"$ENV_FILES"
    for path in "${env_files[@]}"; do
        n=$((n + 1))
        mode=${mode_of[$path]-}
        if [[ "$mode" == missing ]]; then
            bad+=("$path is missing")
        elif [[ ! "$mode" =~ ^[0-7]+$ ]]; then
            bad+=("$path: its mode was not read")
        elif ((8#$mode & 8#077)); then
            bad+=("$path is 0$mode")
        fi
    done
    if [[ ${#bad[@]} -eq 0 ]]; then
        report ok "environment files: $n of $n are 0600 or stricter"
    else
        report FAIL "environment files: ${bad[*]}"
    fi

    # 4. Only the allowed processes hold a socket on 0.0.0.0 or ::.
    bad=()
    for index in "${!public_address[@]}"; do
        owner=${public_owner[$index]}
        if [[ -z "$owner" ]]; then
            bad+=("${public_address[$index]} is held by an unknown process")
        elif [[ " $PUBLIC_ALLOWED " != *" $owner "* ]]; then
            bad+=("${public_address[$index]} is $owner")
        fi
    done
    if [[ ${#bad[@]} -eq 0 ]]; then
        report ok "listeners: ${#public_address[@]} public sockets, held by ${PUBLIC_ALLOWED// / or } only"
    else
        report FAIL "listeners: ${bad[*]}"
    fi

    # 5. The backup timer is enabled, and its unit's last run exited 0.
    if [[ -z "${backup[ExecMainExitTimestamp]+x}" ]]; then
        line_text="the last run has not happened yet"
    elif [[ "${backup[Result]-}" != success || "${backup[ExecMainStatus]-}" != 0 ]]; then
        line_text="the last run failed (exit ${backup[ExecMainStatus]:-unknown}, ${backup[Result]:-unknown})"
    else
        line_text="the last run exited 0"
    fi
    if [[ "$timer_state" == enabled && "$line_text" == "the last run exited 0" ]]; then
        report ok "backup timer: enabled, $line_text"
    else
        report FAIL "backup timer: ${timer_state:-unknown}, $line_text"
    fi

    # 6. A dump from the last DUMP_MAX_AGE hours exists, and the offsite
    #    remote lists it.
    if [[ "$dump_name" == - ]]; then
        line_text="no dump in $DUMP_DIR"
    elif [[ ! "$dump_age" =~ ^[0-9]+$ ]]; then
        line_text="$dump_name, whose age was not read"
    elif [[ "$dump_age" -gt "$DUMP_MAX_AGE" ]]; then
        line_text="$dump_name is $dump_age hours old (the limit is $DUMP_MAX_AGE)"
    elif [[ "$offsite" != yes ]]; then
        line_text="$dump_name is not listed offsite"
    else
        dump_ok=1
    fi
    if [[ "$dump_ok" -eq 1 ]]; then
        report ok "backup dump: $dump_name, $dump_age hours old, listed offsite"
    else
        report FAIL "backup dump: $line_text"
    fi
    return "$failed"
}

case "${1:-}" in
    '') preflight; read_deploy_env; build; copy; install_on_server; prove ;;
    --verify) read_deploy_env; verify ;;
    *) refuse "unknown argument '$1': only --verify is allowed" ;;
esac
