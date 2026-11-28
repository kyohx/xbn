#!/bin/sh
# Shared by the Linux runner and smoke tests; timings are optional for local runs.
xbn_record_timing() {
    elapsed=$(( $(date +%s) - $2 ))
    printf 'XBN timing: %s = %ss (exit %s)\n' "$1" "$elapsed" "$3" >&2
    if [ -n "${XBN_CI_TIMINGS:-}" ]; then
        printf '%s\t%s\t%s\n' "$1" "$elapsed" "$3" >> "$XBN_CI_TIMINGS"
    fi
}

xbn_time() (
    phase=$1
    shift
    started=$(date +%s)
    status=0
    "$@" || status=$?
    xbn_record_timing "$phase" "$started" "$status"
    exit "$status"
)
