#!/bin/sh
# Cargo runner for mutation tests. A broken terminal session check can signal unrelated programs.
# File permission tests need the runner's real group IDs.
case "${1##*/}" in
    terminal|terminal-*|processes|processes-*)
        exec bwrap --unshare-pid --dev-bind / / --proc /proc --die-with-parent "$@" ;;
    *) exec "$@" ;;
esac
