#!/bin/bash
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
server=$root/deps/wineserver/server/wineserver
wine_cmd="${WINE_BIN:-wine}"
wineserver_cmd="${WINESERVER_BIN:-wineserver}"
if [ -z "${PROTON_DIR:-}" ] && [ "${VICTORY_WINE_VIEW_TREE:-1}" != 0 ] && [ -x "$server" ]; then
  if [ "$("$wine_cmd" --version)" = "$(cat "$root/deps/wineserver/version" 2>/dev/null)" ]; then
    mount --bind "$server" "$(command -v wineserver)" || exit 1
  else
    echo "the system wine changed: run $root/setup.sh wine to get the patched wineserver back" >&2
  fi
fi
export WINESERVER="$wineserver_cmd"
# Report the actual pair on startup; these paths help diagnose protocol mismatches.
printf 'Wine client: %s | wineserver: %s\n' "$wine_cmd" "$wineserver_cmd"
trap 'timeout -k 1s 4s "$wineserver_cmd" -k >/dev/null 2>&1 || true' EXIT
"$wine_cmd" "$@"
code=$?
if (( code != 0 )); then
  printf 'Wine exited with code %s (client: %s; server: %s)\n' "$code" "$wine_cmd" "$wineserver_cmd" >&2
  echo 'If Wine reports a client/server version mismatch, close other sessions using this prefix and check PROTON, USE_SYSTEM_WINE and PATCHED_WINESERVER.' >&2
fi
exit "$code"
