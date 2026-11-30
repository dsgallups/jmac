#!/bin/bash
# wrun.sh LANE PREFIX [VAR=VALUE ...] -- COMMAND [ARGS...]   (see wrun in lib.sh)
. "$(dirname "$0")/lib.sh"
wrun "$@"
