#!/bin/bash
# wrun.sh PREFIX [VAR=VALUE ...] -- COMMAND [ARGS...]   (see wrun in lib.sh; deadline from $WTO)
# A plain command for timeit. It does not take the wine lock: callers (run.sh) hold it.
. "$(dirname "$0")/lib.sh"
wrun "$@"
