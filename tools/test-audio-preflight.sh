#!/bin/bash
set -euo pipefail
source "$(dirname "$0")/audio-preflight.sh"
pactl() { return 1; }
# run the mock in the current shell; the real helper bounds pactl with timeout
timeout() { shift; "$@"; }
out=$(audio_preflight 2>&1)
[[ $out == *"cannot reach PulseAudio/PipeWire"* ]]
pactl() { return 0; }
out=$(audio_preflight 2>&1)
[[ $out == *"no PulseAudio playback sinks"* ]]
pactl() { printf '1\tsink\tPipeWire\n'; }
out=$(audio_preflight 2>&1)
[[ -z $out ]]
echo "audio preflight: 3/3 passed"
