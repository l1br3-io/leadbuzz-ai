#!/usr/bin/env bash
set -euo pipefail

cap=3000
root=${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}
allowlist="$root/scripts/file-size-allowlist.txt"
server_dir="$root/server"

if [[ ! -d "$server_dir" ]]; then
    echo "error: server directory not found at '$server_dir'" >&2
    exit 1
fi

declare -A pinned=()
if [[ -f "$allowlist" ]]; then
    while IFS= read -r line; do
        line=${line%%#*}
        line=$(echo "$line" | xargs)
        [[ -z "$line" ]] && continue
        read -r path limit extra <<< "$line"
        if [[ -z "$path" || -z "$limit" || -n "${extra:-}" || ! "$limit" =~ ^[0-9]+$ ]]; then
            echo "error: invalid allowlist entry in $allowlist: $line" >&2
            exit 1
        fi
        pinned["$path"]=$limit
    done < "$allowlist"
fi

errors=0
declare -A seen=()

while IFS= read -r -d '' file; do
    rel=${file#"$root/"}
    seen["$rel"]=1
    lines=$(awk 'END { print NR }' "$file")

    if [[ -n "${pinned[$rel]:-}" ]]; then
        limit=${pinned[$rel]}
        if (( lines <= cap )); then
            echo "error: $rel is down to $lines lines (<= $cap); remove its pin from scripts/file-size-allowlist.txt" >&2
            errors=$((errors + 1))
        elif (( lines > limit )); then
            echo "error: $rel grew to $lines lines (pinned at $limit)" >&2
            errors=$((errors + 1))
        fi
    elif (( lines > cap )); then
        echo "error: $rel has $lines lines (exceeds $cap-line cap)" >&2
        errors=$((errors + 1))
    fi
done < <(find "$server_dir" -path "$server_dir/target" -prune -o -name '*.rs' -type f -print0 | LC_ALL=C sort -z)

for rel in "${!pinned[@]}"; do
    if [[ -z "${seen[$rel]:-}" ]]; then
        echo "error: pinned file '$rel' in scripts/file-size-allowlist.txt does not exist" >&2
        errors=$((errors + 1))
    fi
done

if (( errors > 0 )); then
    exit 1
fi
