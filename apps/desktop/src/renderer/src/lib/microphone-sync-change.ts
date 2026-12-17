import type { ParameterChangeReason } from '@/components/ui/parameter-slider'
import type { AudioSettings } from '@/lib/backend'
import { normalizeMicrophoneSyncOffsetMs, resetAudioSyncCalibration } from '@/lib/capture'

// The Sync slider's write, on its own so the agents' Studio context can make
// the same change without importing the audio mixer's component chunk (which
// put the whole mixer UI in the agent chunk's preload list and pushed the
// entry's eager bytes over the renderer budget).

/**
 * A Sync change from the parameter slider. A reset restores the default
 * (0 ms) and clears the user-set flag, exactly as the old Reset button did;
 * anything else is a manual trim.
 */
export function applySyncChange(
  audio: AudioSettings,
  offsetMs: number,
  reason: ParameterChangeReason
): AudioSettings {
  return reason === 'reset'
    ? resetAudioSyncCalibration(audio)
    : {
        ...audio,
        microphoneSyncOffsetMs: normalizeMicrophoneSyncOffsetMs(offsetMs),
        microphoneSyncOffsetUserSet: true
      }
}
