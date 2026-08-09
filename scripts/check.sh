#!/usr/bin/env bash
#
# Validate textual IR, and optionally print it back in canonical form.
#
#   ./scripts/check.sh out.qed
#   ./scripts/check.sh out.qed --print        # canonical form to stdout
#   ./scripts/check.sh aliasing               # lowers first, then checks
#
# This runs no analysis. It is what a frontend tests itself against, and it
# keeps working when every checker is broken — so it is the first thing to
# reach for when the IR itself looks wrong.
#
# Exit codes: 0 well-formed, 1 problems found, 2 the tool could not finish.

. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

extra=()
inputs=()

while [ $# -gt 0 ]; do
  case "$1" in
    -h | --help)
      sed -n '2,14p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    -*)
      extra+=("$1")
      shift
      ;;
    *.qed)
      inputs+=("$1")
      shift
      ;;
    *)
      src="$(qed_resolve_source "$1")"
      ir="$(mktemp -t qed-ir).qed"
      "$ROOT/scripts/lower.sh" "$src" -o "$ir"
      inputs+=("$ir")
      shift
      ;;
  esac
done

[ ${#inputs[@]} -gt 0 ] || die "nothing to check. Pass a .qed file or a name from tests/."

qed="$(qed_bin)"

set +e
"$qed" check ${extra[@]+"${extra[@]}"} "${inputs[@]}"
status=$?
set -e

[ "$status" -eq 0 ] && note "well-formed"
exit "$status"
