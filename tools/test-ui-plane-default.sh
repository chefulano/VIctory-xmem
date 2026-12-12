#!/bin/bash
set -euo pipefail
source "$(dirname "$0")/ui-plane-default.sh"
check() (
  local expected=$1 mode=$2 bench=$3
  shift 3
  unset CONSOLE VICTORY_OUTPUT VICTORY_UI_PLANE VICTORY_PLANES VICTORY_UI_VIEWBOX
  for kv in "$@"; do export "$kv"; done
  ui_plane_default "$mode" "$bench"
  [[ ${VICTORY_UI_PLANE:-} == "$expected" ]]
)
check 3840x2160 play "" VICTORY_OUTPUT=2560x1440
check 3840x2160 play "" VICTORY_OUTPUT=" 2560X1440 "
check 3840x2160 play ""
check 3840x2160 play "" VICTORY_OUTPUT=2560x1440 VICTORY_UI_PLANE=
check 0 play "" VICTORY_OUTPUT=2560x1440 VICTORY_UI_PLANE=0
check 2560x1440 play "" VICTORY_UI_PLANE=2560x1440
check "" play "" VICTORY_OUTPUT=3840x2160
check "" play "" VICTORY_OUTPUT=1920x1080
check "" play "" VICTORY_OUTPUT=native
check "" play "" VICTORY_OUTPUT=2560x1440 CONSOLE=series-s
check "" play "" VICTORY_PLANES=0
check "" play "" VICTORY_UI_VIEWBOX=1
check "" play rt
check "" shaders ""
check "" warm ""
echo "UI plane default: 15/15 passed"
