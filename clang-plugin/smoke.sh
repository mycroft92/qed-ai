#!/usr/bin/env bash
#
# Inspect what the plugin makes of a smoke fixture.
#
#   ./clang-plugin/smoke.sh                  list the fixtures
#   ./clang-plugin/smoke.sh null_deref       print one fixture's IR
#   ./clang-plugin/smoke.sh null_deref uninitialized
#   ./clang-plugin/smoke.sh --raw null_deref   skip canonicalisation
#   ./clang-plugin/smoke.sh --all
#
# Names may omit the extension. The output is the canonical IR, which is what
# the goldens hold; `--raw` shows the plugin's own text instead, parentheses
# and all.

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
smoke="$root/clang-plugin/tests/smoke"

plugin=""
for candidate in "$root/clang-plugin/build/qed-emit-ir.so" \
                 "$root/clang-plugin/build/qed-emit-ir.dylib"; do
  [ -f "$candidate" ] && plugin="$candidate" && break
done
if [ -z "$plugin" ]; then
  echo "smoke.sh: the plugin is not built. Run:" >&2
  echo "  cmake -S clang-plugin -B clang-plugin/build -DCMAKE_PREFIX_PATH=\"\$(brew --prefix llvm)\"" >&2
  echo "  cmake --build clang-plugin/build" >&2
  exit 1
fi

clang="${QED_CLANG:-/opt/homebrew/opt/llvm/bin/clang}"
if [ ! -x "$clang" ]; then
  echo "smoke.sh: no Clang at $clang (set QED_CLANG)" >&2
  exit 1
fi

qed=""
for candidate in "$root/target/debug/qed" "$root/target/release/qed"; do
  [ -x "$candidate" ] && qed="$candidate" && break
done

raw=0
args=()
for arg in "$@"; do
  case "$arg" in
    --raw)  raw=1 ;;
    --all)  for f in "$smoke"/*.c "$smoke"/*.cpp; do args+=("$(basename "$f")"); done ;;
    -h|--help) sed -n '2,15p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *)      args+=("$arg") ;;
  esac
done

if [ ${#args[@]} -eq 0 ]; then
  echo "fixtures in clang-plugin/tests/smoke:"
  for f in "$smoke"/*.c "$smoke"/*.cpp; do
    name="$(basename "$f")"
    summary="$(sed -n '1s|^// ||p' "$f")"
    printf '  %-20s %s\n' "${name%.*}" "$summary"
  done
  echo
  echo "run one with: ./clang-plugin/smoke.sh ${args[0]:-null_deref}"
  exit 0
fi

for name in "${args[@]}"; do
  fixture=""
  for candidate in "$smoke/$name" "$smoke/$name.c" "$smoke/$name.cpp"; do
    [ -f "$candidate" ] && fixture="$candidate" && break
  done
  if [ -z "$fixture" ]; then
    echo "smoke.sh: no fixture named '$name' in $smoke" >&2
    exit 1
  fi

  # `${arr[@]+...}` keeps `set -u` happy when the array is empty, which bash 3.2
  # (the one macOS ships) otherwise treats as an unbound variable.
  lang=()
  case "$fixture" in *.cpp) lang=(-x c++ -std=c++17) ;; esac
  set -- ${lang[@]+"${lang[@]}"}

  if [ ${#args[@]} -gt 1 ]; then
    printf '\n===== %s =====\n' "$(basename "$fixture")"
  fi

  # `-w`: the fixtures are deliberately buggy, so Clang's own warnings are noise.
  emitted="$("$clang" "$@" -w \
    "-fplugin=$plugin" \
    -Xclang -plugin-arg-qed-emit-ir -Xclang out=- \
    -fsyntax-only "$fixture")"

  if [ "$raw" -eq 1 ] || [ -z "$qed" ]; then
    printf '%s\n' "$emitted"
  else
    printf '%s\n' "$emitted" | "$qed" check --print /dev/stdin
  fi
done
