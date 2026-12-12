# Use the title's native 4K UI layout at 1440p (issue #887).
# Leave explicit overrides and fixed benchmark profiles untouched.
ui_plane_default() {
  [[ ${1:-} == play && -z ${2:-} ]] || return 0
  [[ ${CONSOLE:-series-x} == series-x ]] || return 0
  [[ -z ${VICTORY_UI_PLANE:-} && ${VICTORY_PLANES:-1} != 0 && ${VICTORY_UI_VIEWBOX:-0} != 1 ]] || return 0
  local output=${VICTORY_OUTPUT-2560x1440}
  output=${output//[[:space:]]/}
  if [[ ${output,,} == 2560x1440 ]]; then
    export VICTORY_UI_PLANE=3840x2160
  fi
}
