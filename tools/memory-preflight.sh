#!/bin/bash
# Keep the existing default, allow explicit swap headroom on small hosts.
memory_swap_limit() {
  local mb=${1:-2048}
  if [[ ! $mb =~ ^(0|[1-9][0-9]{0,5})$ ]]; then
    echo "SWAP_MAX_MB must be a non-negative integer in MiB (0-999999)." >&2
    return 1
  fi
  printf '%sM\n' "$mb"
}

# Report each AMD device separately: another GPU's GTT is not this GPU's room.
gtt_preflight() {
  local drm=${1:-/sys/class/drm} card bytes mib
  for card in "$drm"/card[0-9]*; do
    [[ ${card##*/} =~ ^card[0-9]+$ ]] || continue
    [ -r "$card/device/mem_info_gtt_total" ] || continue
    read -r bytes < "$card/device/mem_info_gtt_total" || continue
    [[ $bytes =~ ^[0-9]{1,18}$ ]] || continue
    mib=$((10#$bytes / 1048576))
    if (( mib > 0 && mib < 10240 )); then
      echo "warning: ${card##*/} AMD GPU GTT is $mib MiB; low GTT can cause submission memory failures (0x887A0005)."
      echo "         If this is the selected GPU, review amdgpu.gttsize and ttm.pages_limit for your RAM capacity; see README."
    fi
  done
  return 0
}
