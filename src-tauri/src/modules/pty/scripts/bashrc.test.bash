#!/usr/bin/env bash
# CI starts the test here; it lives with the scripts in tyller-pty-core.
exec bash "$(dirname "${BASH_SOURCE[0]}")/../../../../crates/tyller-pty-core/src/scripts/bashrc.test.bash" "$@"
