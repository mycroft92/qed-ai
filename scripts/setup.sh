#!/usr/bin/env bash
#
# Build everything QED needs, then prove it works.
#
#   ./scripts/setup.sh              # debug build, plugin included
#   ./scripts/setup.sh --release    # optimized analyzer
#   ./scripts/setup.sh --check      # verify an existing build, build nothing
#   ./scripts/setup.sh --skip-plugin
#
# Run it once after cloning, and again after changing the plugin or updating
# LLVM. It is idempotent: cargo and cmake both no-op when nothing moved.
#
# The verification at the end is the point. A plugin that builds but cannot be
# loaded by the Clang on this machine is the single most common way to end up
# stuck, and it produces a baffling error much later if nothing checks for it.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

profile="debug"
build_plugin=1
build_only_check=0

while [ $# -gt 0 ]; do
  case "$1" in
    -h | --help)
      sed -n '2,16p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    --release) profile="release"; shift ;;
    --skip-plugin) build_plugin=0; shift ;;
    --check) build_only_check=1; shift ;;
    *) echo "setup: unknown option \`$1\` (try --help)" >&2; exit 2 ;;
  esac
done

fail=0
step()  { printf '\n\033[1m==> %s\033[0m\n' "$*"; }
ok()    { printf '    \033[32mok\033[0m   %s\n' "$*"; }
warn()  { printf '    \033[33mwarn\033[0m %s\n' "$*"; }
bad()   { printf '    \033[31mfail\033[0m %s\n' "$*"; fail=1; }

# -- 1. prerequisites ---------------------------------------------------------

step "Checking prerequisites"

if command -v cargo >/dev/null 2>&1; then
  ok "cargo    $(cargo --version | awk '{print $2}')"
else
  bad "cargo not found — install Rust from https://rustup.rs"
fi

if command -v cmake >/dev/null 2>&1; then
  ok "cmake    $(cmake --version | head -1 | awk '{print $3}')"
elif [ "$build_plugin" -eq 1 ]; then
  bad "cmake not found — needed for the Clang plugin (or pass --skip-plugin)"
fi

# The Clang that will load the plugin. On macOS the system one was built
# against different headers and will refuse it, so it is not a candidate.
find_clang() {
  if [ -n "${QED_CLANG:-}" ]; then echo "$QED_CLANG"; return; fi
  if command -v brew >/dev/null 2>&1; then
    local prefix
    prefix="$(brew --prefix llvm 2>/dev/null || true)"
    if [ -n "$prefix" ] && [ -x "$prefix/bin/clang" ]; then echo "$prefix/bin/clang"; return; fi
  fi
  for candidate in \
    /opt/homebrew/opt/llvm/bin/clang \
    /usr/local/opt/llvm/bin/clang \
    /usr/lib/llvm/bin/clang \
    /usr/bin/clang-19 /usr/bin/clang-18 /usr/bin/clang-17; do
    [ -x "$candidate" ] && { echo "$candidate"; return; }
  done
}

CLANG="$(find_clang || true)"
if [ -n "$CLANG" ]; then
  ok "clang    $("$CLANG" --version | head -1 | sed 's/.*version //;s/ .*//')  ($CLANG)"
elif [ "$build_plugin" -eq 1 ]; then
  bad "no suitable Clang found"
  case "$(uname -s)" in
    Darwin) echo "         brew install llvm" >&2 ;;
    *)      echo "         apt install llvm-dev libclang-dev clang   (or your distro's equivalent)" >&2 ;;
  esac
  echo "         then: export QED_CLANG=/path/to/clang" >&2
fi

# The LLVM install cmake needs. Usually the same tree as CLANG.
llvm_prefix() {
  if [ -n "${QED_LLVM_PREFIX:-}" ]; then echo "$QED_LLVM_PREFIX"; return; fi
  if command -v brew >/dev/null 2>&1; then
    brew --prefix llvm 2>/dev/null && return
  fi
  if command -v llvm-config >/dev/null 2>&1; then
    llvm-config --prefix && return
  fi
  [ -n "$CLANG" ] && dirname "$(dirname "$CLANG")"
}

[ "$fail" -eq 0 ] || { echo; echo "setup: prerequisites missing, stopping." >&2; exit 1; }

# -- 2. the analyzer ----------------------------------------------------------

if [ "$build_only_check" -eq 0 ]; then
  step "Building the analyzer ($profile)"
  if [ "$profile" = "release" ]; then
    cargo build --release
  else
    cargo build
  fi
  ok "target/$profile/qed"
fi

QED="$ROOT/target/$profile/qed"
[ -x "$QED" ] || { echo "setup: $QED is missing — run without --check" >&2; exit 1; }

# -- 3. the Clang plugin ------------------------------------------------------

plugin_path() {
  for ext in so dylib; do
    [ -f "$ROOT/clang-plugin/build/qed-emit-ir.$ext" ] && { echo "$ROOT/clang-plugin/build/qed-emit-ir.$ext"; return; }
  done
}

if [ "$build_plugin" -eq 1 ] && [ "$build_only_check" -eq 0 ]; then
  step "Building the Clang plugin"
  prefix="$(llvm_prefix || true)"
  [ -n "$prefix" ] || { echo "setup: cannot locate an LLVM install; set QED_LLVM_PREFIX" >&2; exit 1; }
  echo "    using LLVM at $prefix"
  cmake -S clang-plugin -B clang-plugin/build -DCMAKE_PREFIX_PATH="$prefix" >/dev/null
  cmake --build clang-plugin/build
  ok "$(plugin_path)"
fi

PLUGIN="$(plugin_path || true)"

# -- 4. prove it works --------------------------------------------------------

step "Verifying"

tmp="$(mktemp -d -t qed-setup)"
trap 'rm -rf "$tmp"' EXIT

if [ -n "$PLUGIN" ] && [ -n "$CLANG" ]; then
  if "$CLANG" -w "-fplugin=$PLUGIN" \
       -Xclang -plugin-arg-qed-emit-ir -Xclang "out=$tmp/dead.qed" \
       -fsyntax-only "$ROOT/tests/dead_stores.c" 2>"$tmp/err"; then
    ok "the plugin loads and lowers C"
  else
    bad "Clang could not load the plugin"
    sed 's/^/         /' "$tmp/err" >&2
    echo "         Most often this means the plugin and this Clang are different LLVM" >&2
    echo "         versions. Rebuild with: ./scripts/setup.sh" >&2
  fi
else
  warn "plugin or Clang unavailable — skipping the lowering check"
fi

if [ -f "$tmp/dead.qed" ]; then
  found=$("$QED" analyze --checkers liveness "$tmp/dead.qed" 2>/dev/null | grep -c "dead-store" || true)
  if [ "$found" -eq 6 ]; then
    ok "liveness found the 6 expected dead stores"
  else
    bad "liveness found $found dead stores in tests/dead_stores.c, expected 6"
  fi

  if "$ROOT/scripts/lower.sh" aliasing -o "$tmp/alias.qed" 2>/dev/null \
     && "$QED" analyze --checkers liveness "$tmp/alias.qed" >/dev/null 2>&1; then
    ok "liveness is correctly silent on tests/aliasing.c"
  else
    bad "liveness reported something in tests/aliasing.c, which must be clean"
  fi
fi

ok "qed $("$QED" version --short | sed 's/^qed //')"

# -- 5. what next -------------------------------------------------------------

if [ "$fail" -ne 0 ]; then
  echo
  echo "setup: finished with problems (see above)." >&2
  exit 1
fi

cat <<EOF

$(printf '\033[1m==> Ready\033[0m')

Analyze a file of your own:

    ./scripts/run.sh path/to/your.c
    ./scripts/run.sh path/to/your.c --show-ir      # print the IR too
    ./scripts/run.sh path/to/your.c --keep-ir      # leave your.qed beside it

Or the bundled examples:

    ./scripts/run.sh --list
    ./scripts/run.sh dead_stores                   # expect 6 findings
    ./scripts/run.sh aliasing                      # expect none
    ./scripts/trace.sh aliasing read_through_alias # watch the live sets
    ./scripts/incremental.sh                       # the incremental demo

More in scripts/README.md and tests/README.md.
EOF
