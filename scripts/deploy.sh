#!/usr/bin/env bash

# The dev-machine half of a deploy, one function per step of the spec's
# procedure: preflight, build, copy, install, prove.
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

preflight
read_deploy_env
build
copy
install_on_server
prove
