#!/bin/bash
# Called before play; a missing Pulse server is a hint, not proof ALSA is unavailable.
audio_preflight() {
  local sinks
  command -v pactl >/dev/null || return 0
  command -v timeout >/dev/null || return 0
  if ! sinks=$(timeout 3s pactl list short sinks 2>/dev/null); then
    echo "warning: cannot reach PulseAudio/PipeWire; the title may abort with 0x80000003 (+0x4dcbc9d)." >&2
    echo "         Check pactl info in the launch environment and expose the host audio sockets, or launch on the host." >&2
  elif [ -z "$sinks" ]; then
    echo "warning: no PulseAudio playback sinks; the title may abort with 0x80000003 (+0x4dcbc9d)." >&2
    echo "         Connect an audio output, or use MUTE=1 for a silent PulseAudio sink." >&2
  fi
  return 0
}
