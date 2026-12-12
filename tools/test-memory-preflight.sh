#!/bin/bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
source "$root/tools/memory-preflight.sh"
test "$(memory_swap_limit)" = 2048M
for mb in 0 2048 6144 999999; do
  test "$(memory_swap_limit "$mb")" = "${mb}M"
done
for bad in -1 1G 1.5 01 1000000 '1+1' '$(false)' ; do
  if memory_swap_limit "$bad" >/dev/null 2>&1; then
    echo "invalid swap accepted: $bad" >&2; exit 1
  fi
done
drm=$(mktemp -d)
trap 'rm -rf "$drm"' EXIT
mkdir -p "$drm/card0/device" "$drm/card1/device" "$drm/card2/device" "$drm/card0-HDMI-A-1/device"
printf '%s\n' 8589934592 > "$drm/card0/device/mem_info_gtt_total"
printf '%s\n' 12884901888 > "$drm/card1/device/mem_info_gtt_total"
printf '%s\n' invalid > "$drm/card2/device/mem_info_gtt_total"
printf '%s\n' 1073741824 > "$drm/card0-HDMI-A-1/device/mem_info_gtt_total"
out=$(gtt_preflight "$drm")
grep -q 'card0 AMD GPU GTT is 8192 MiB' <<<"$out"
! grep -q 'card1\|card2\|HDMI' <<<"$out"
test -z "$(gtt_preflight "$drm/no-cards")"
grep -Fq 'swap_limit=$(memory_swap_limit' "$root/run.sh"
grep -Fq 'MemorySwapMax=$swap_limit' "$root/run.sh"
echo MEMORY_PREFLIGHT_PASS
