# Locate clang-cl, falling back to versioned Debian/Ubuntu names (clang-cl-18,
# /usr/lib/llvm-*/bin/clang-cl) when unversioned clang-cl is not on PATH (#951).
find_clang_cl() {
  local cand
  if cand=$(command -v clang-cl 2>/dev/null); then
    printf '%s\n' "$cand"
    return 0
  fi
  local dir
  local -a cands=()
  local IFS=:
  for dir in $PATH; do
    [ -d "$dir" ] || continue
    for cand in "$dir"/clang-cl-[0-9]*; do
      [ -x "$cand" ] && cands+=("$cand")
    done
  done
  for cand in /usr/lib/llvm-*/bin/clang-cl; do
    [ -x "$cand" ] && cands+=("$cand")
  done
  if (( ${#cands[@]} )); then
    printf '%s\n' "${cands[@]}" | sort -rV | head -n 1
    return 0
  fi
  return 1
}

# Check the actual cross-compiler inputs, not merely an extracted VC directory.
# Returns 0 when usable, 2 when clang-cl/lld-link are missing from PATH, or 1
# when the SDK tree is missing/incomplete. Pass "verbose" as $2 to print probe
# diagnostics on failure.
sdk_ready() (
  local sdk=$1 verbose=${2:-} probe rc clang_cl
  [ -d "$sdk/VC" ] && [ -d "$sdk/Windows Kits" ] || return 1
  if [ "${VICTORY_SKIP_SDK_CHECK:-0}" = 1 ]; then
    return 0
  fi
  clang_cl=$(find_clang_cl) || clang_cl=""
  if [ -z "$clang_cl" ] || ! command -v lld-link >/dev/null 2>&1; then
    if [ "$verbose" = verbose ]; then
      echo "sdk probe requires clang-cl and lld-link on PATH (run inside the build environment, e.g. distrobox enter development)" >&2
    fi
    return 2
  fi
  probe=$(mktemp -d) || return 1
  trap 'rm -rf -- "$probe"' EXIT
  cat > "$probe/check.c" <<'C'
#include <windows.h>
#include <stdlib.h>
int main(void) { return GetCurrentProcessId() == 0; }
C
  # Compiled and linked in two steps: clang-cl's own link step asks for its
  # clang_rt.builtins, which a clang-cl without Windows runtimes (ROCm's)
  # does not have, and the SDK is not at fault then.
  if ! env -u INCLUDE -u LIB -u LIBPATH "$clang_cl" --target=x86_64-pc-windows-msvc \
    -winsysroot "$sdk" /nologo /MD /TC /c "$probe/check.c" "/Fo$probe/check.obj" \
    >"$probe/err" 2>&1; then
    if [ "$verbose" = verbose ]; then
      echo "windows sdk compile probe failed for $sdk:" >&2
      head -n 10 "$probe/err" >&2
    fi
    return 1
  fi
  if ! env -u LIB -u LIBPATH lld-link /nologo "/winsysroot:$sdk" "/out:$probe/check.exe" \
    "$probe/check.obj" kernel32.lib >"$probe/err" 2>&1; then
    if [ "$verbose" = verbose ]; then
      echo "windows sdk link probe failed for $sdk:" >&2
      head -n 10 "$probe/err" >&2
    fi
    return 1
  fi
  if [ ! -s "$probe/check.exe" ]; then
    if [ "$verbose" = verbose ]; then
      echo "windows sdk link probe produced no executable for $sdk" >&2
    fi
    return 1
  fi
)

step_sdk() (
  local rc=0
  sdk_ready "$deps/msvc" || rc=$?
  if [ "$rc" -eq 0 ]; then
    if [ "${VICTORY_SKIP_SDK_CHECK:-0}" = 1 ]; then
      echo "note: skipping Windows SDK compiler probe (VICTORY_SKIP_SDK_CHECK=1)"
    fi
    return 0
  fi
  if [ "$rc" -eq 2 ]; then
    sdk_ready "$deps/msvc" verbose || true
    return 1
  fi
  local stage backup=""
  stage=$(mktemp -d "$deps/msvc-stage.XXXXXX") || return 1
  trap 'rm -rf -- "$stage"' EXIT
  fetch "${XWIN[@]}" "$deps/xwin.tar.gz" || return 1
  tar -xzf "$deps/xwin.tar.gz" -C "$deps" --strip-components 1 --wildcards '*/xwin' || return 1
  echo "fetching the windows sdk"
  "$deps/xwin" --accept-license --cache-dir "$deps/xwin-cache" splat --use-winsysroot-style --preserve-ms-arch-notation --output "$stage" || return 1
  if ! sdk_ready "$stage" verbose; then echo "windows sdk is incomplete; run ./setup.sh sdk again (or set VICTORY_SKIP_SDK_CHECK=1 to bypass the compiler probe)"; return 1; fi
  if [ -e "$deps/msvc" ] || [ -L "$deps/msvc" ]; then
    backup=$(mktemp -d "$deps/msvc-incomplete.XXXXXX") || return 1
    mv -T -- "$deps/msvc" "$backup/msvc" || return 1
    echo "previous sdk kept in $backup/msvc"
  fi
  if ! mv -T -- "$stage" "$deps/msvc"; then
    if [ -n "$backup" ] && [ ! -e "$deps/msvc" ] && [ ! -L "$deps/msvc" ]; then
      mv -T -- "$backup/msvc" "$deps/msvc"
    fi
    return 1
  fi
  if ! sdk_ready "$deps/msvc" verbose; then echo "windows sdk is incomplete; run ./setup.sh sdk again (or set VICTORY_SKIP_SDK_CHECK=1 to bypass the compiler probe)"; return 1; fi
  rm -rf "$deps/xwin-cache" "$deps/xwin.tar.gz" "$deps/xwin"
)
