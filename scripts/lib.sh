#!/usr/bin/env bash
#
# Shared plumbing for the scripts in this directory. Source it; do not run it.
#
#   . "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
#
# Everything here is discovery and diagnosis: finding the repo, the plugin, a
# usable Clang, and the `qed` binary, and saying something actionable when one
# of them is missing. macOS ships bash 3.2, so no associative arrays and no
# `mapfile`.

set -euo pipefail

qed_root() {
  cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd
}

ROOT="$(qed_root)"

die() {
  echo "error: $*" >&2
  exit 1
}

note() {
  # Progress goes to stderr so that a script's stdout stays pipeable.
  echo "$*" >&2
}

# -- the Clang plugin ---------------------------------------------------------

qed_plugin() {
  if [ -n "${QED_PLUGIN:-}" ]; then
    [ -f "$QED_PLUGIN" ] || die "QED_PLUGIN is set but \`$QED_PLUGIN\` does not exist"
    echo "$QED_PLUGIN"
    return
  fi
  for ext in so dylib; do
    if [ -f "$ROOT/clang-plugin/build/qed-emit-ir.$ext" ]; then
      echo "$ROOT/clang-plugin/build/qed-emit-ir.$ext"
      return
    fi
  done
  die "the Clang plugin is not built. Run:
  cmake -S clang-plugin -B clang-plugin/build -DCMAKE_PREFIX_PATH=\"\$(brew --prefix llvm)\"
  cmake --build clang-plugin/build"
}

# A Clang new enough to load the plugin. The system one on macOS was built
# against different headers and will refuse it, which is why this does not just
# use whatever is on PATH.
qed_clang() {
  if [ -n "${QED_CLANG:-}" ]; then
    [ -x "$QED_CLANG" ] || die "QED_CLANG is set but \`$QED_CLANG\` is not executable"
    echo "$QED_CLANG"
    return
  fi
  for candidate in \
    /opt/homebrew/opt/llvm/bin/clang \
    /usr/local/opt/llvm/bin/clang \
    /usr/lib/llvm/bin/clang \
    /usr/bin/clang-19 /usr/bin/clang-18 /usr/bin/clang-17; do
    if [ -x "$candidate" ]; then
      echo "$candidate"
      return
    fi
  done
  die "no suitable Clang found. Install LLVM and/or set QED_CLANG=/path/to/clang.
On macOS the system clang cannot load the plugin; use Homebrew's:
  brew install llvm
  export QED_CLANG=\$(brew --prefix llvm)/bin/clang"
}

# -- the analyzer -------------------------------------------------------------

qed_bin() {
  if [ -n "${QED_BIN:-}" ]; then
    [ -x "$QED_BIN" ] || die "QED_BIN is set but \`$QED_BIN\` is not executable"
    echo "$QED_BIN"
    return
  fi
  # Prefer release when both exist and it is newer; otherwise whichever is there.
  local debug="$ROOT/target/debug/qed"
  local release="$ROOT/target/release/qed"
  if [ -x "$release" ] && [ -x "$debug" ]; then
    if [ "$release" -nt "$debug" ]; then echo "$release"; else echo "$debug"; fi
    return
  fi
  for candidate in "$debug" "$release"; do
    if [ -x "$candidate" ]; then
      echo "$candidate"
      return
    fi
  done
  die "the qed binary is not built. Run:
  cargo build            # or: cargo build --release"
}

# -- inputs -------------------------------------------------------------------

# The language flags a source file needs, printed one per line.
qed_lang_flags() {
  case "$1" in
    *.cpp | *.cc | *.cxx | *.C) echo "-x"; echo "c++"; echo "-std=c++17" ;;
    *) ;;
  esac
}

# Resolve a name to a source file: an explicit path, or a bare name looked up in
# tests/ so that `./scripts/run.sh aliasing` works from anywhere.
qed_resolve_source() {
  local name="$1"
  for candidate in "$name" "$ROOT/tests/$name" "$ROOT/tests/$name.c" "$ROOT/tests/$name.cpp"; do
    if [ -f "$candidate" ]; then
      echo "$candidate"
      return
    fi
  done
  die "no such source file: \`$name\`
Try one of:
$(qed_list_sources | sed 's/^/  /')"
}

qed_list_sources() {
  # `find` rather than a glob so an empty directory does not print a literal *.
  find "$ROOT/tests" -maxdepth 1 \( -name '*.c' -o -name '*.cpp' \) 2>/dev/null \
    | sed "s|$ROOT/tests/||" | sort
}
