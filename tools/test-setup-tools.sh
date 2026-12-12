#!/bin/bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
deps=$(mktemp -d)
trap 'rm -rf "$deps"' EXIT
mkdir -p "$deps/venv/bin"
printf '#!/bin/sh\nexit 0\n' > "$deps/venv/bin/meson"
chmod +x "$deps/venv/bin/meson"

# load only the preflight function, not the installer
source <(sed -n '/^step_tools() {$/,/^}$/p' "$root/setup.sh")
find_clang_cl() { return 0; }
PROTON_DIR=mock
widl_name=widl
bad_pc=0

command() {
  if [ "$1" = -v ]; then
    case "$2" in
      widl|widl-stable|x86_64-w64-mingw32-widl) [ "$2" = "$widl_name" ];;
      *) return 0;;
    esac
  else
    builtin command "$@"
  fi
}

pkg-config() {
  case "$1:$2" in
    '--exists:wayland-protocols >= 1.49'|'--exists:xcb-dri3 >= 1.13') [ "$bad_pc" = 0 ];;
    '--modversion:wayland-protocols') echo 1.47;;
    '--modversion:xcb-dri3') return 1;;
    *) return 0;;
  esac
}

for widl_name in widl widl-stable x86_64-w64-mingw32-widl; do
  (step_tools mesa)
done
widl_name=missing
if output=$(step_tools mesa 2>&1); then
  echo "missing WIDL incorrectly accepted" >&2
  exit 1
fi
grep -q 'install first: widl' <<<"$output"
grep -q 'executable names' <<<"$output"

widl_name=x86_64-w64-mingw32-widl
bad_pc=1
if output=$(step_tools mesa 2>&1); then
  echo "missing or outdated packages incorrectly accepted" >&2
  exit 1
fi
grep -q 'wayland-protocols >= 1.49 (installed: 1.47; does not satisfy requirement)' <<<"$output"
grep -q 'xcb-dri3 >= 1.13 (not found by pkg-config)' <<<"$output"
# a non-Mesa step does not require the Mesa packages
(step_tools sdk)
grep -q 'libxcb-dri3-dev' <<<"$output"
grep -q 'Fedora Distrobox' <<<"$output"
echo "setup dependency checks passed"
