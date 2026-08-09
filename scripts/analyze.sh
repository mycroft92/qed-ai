#!/usr/bin/env bash
#
# Run checkers over textual IR.
#
#   ./scripts/analyze.sh out.qed
#   ./scripts/analyze.sh out.qed --checkers liveness
#   ./scripts/analyze.sh build/*.qed --format json --out findings.json
#
# Every flag is passed straight through to `qed analyze`, so see
# `qed analyze --help` for the full set. This script exists to find the binary
# and to explain the exit code, which is the part people trip over.
#
# Exit codes: 0 clean, 1 findings, 2 the tool could not finish.

. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

case "${1:-}" in
  -h | --help)
    sed -n '2,13p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit 0
    ;;
esac

[ $# -gt 0 ] || die "nothing to analyze. Pass one or more .qed files."

qed="$(qed_bin)"

# `set -e` would swallow the exit code, and the exit code is the point.
set +e
"$qed" analyze "$@"
status=$?
set -e

case "$status" in
  0) note "clean: no findings" ;;
  1) note "findings reported (exit 1)" ;;
  *) note "qed did not finish (exit $status)" ;;
esac
exit "$status"
