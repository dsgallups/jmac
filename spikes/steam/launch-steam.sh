#!/bin/bash
# Usage: launch-steam.sh <run-name> [steam.exe args...]
# Starts the Windows Steam client in the spike prefix, detached, with a scrubbed env.
# Extra env: STEAM_ENV="K=V K2=V2" is added to the clean env (e.g. STEAM_DISABLE_CEF_SANDBOX=1).
set -u
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/env.sh"
name="$1"; shift
log="$LOGS/$name.log"
echo "[$(date +%T)] launching steam ($name): $*" | tee "$log"
# shellcheck disable=SC2086
nohup bash -c 'source "$0/env.sh"; shift; run_clean ${STEAM_ENV:-} "$WINE" "C:\\Program Files (x86)\\Steam\\steam.exe" "$@"' "$here" -- "$@" >> "$log" 2>&1 < /dev/null &
echo "pid $!" | tee -a "$log"
