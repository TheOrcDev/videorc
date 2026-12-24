import type { BackendClient } from '@/backendClient'
import type { MediaAccessSnapshot, MediaAccessStatus, SystemPermissionPane } from '@/lib/backend'
import type { MicrophonePermissionProof } from '@/lib/system-permission-orchestration'

/** Both client identity and main's retired process boundary must change. */
export function isReplacementPermissionClient(
  client: BackendClient | null,
  proof: MicrophonePermissionProof
): client is BackendClient {
  if (!client || client === proof.previousClient) return false
  const boundary = proof.staleBackend
  return (
    !boundary ||
    client.connection.port !== boundary.port ||
    (boundary.pid !== undefined && client.connection.pid !== boundary.pid)
  )
}

/** The exact OS status behind a row (plan 203 S2): the screen row reads the
 * Screen & System Audio Recording grant, the others their own. Privacy has
 * none. Snapshots from before S2 carry no `screen`, so it stays optional. */
export function mediaAccessStatusForPane(
  mediaAccess: Partial<MediaAccessSnapshot> | null | undefined,
  pane: SystemPermissionPane | 'system-audio'
): MediaAccessStatus | undefined {
  if (!mediaAccess) return undefined
  if (pane === 'camera' || pane === 'microphone') return mediaAccess[pane]
  if (pane === 'screen-recording') return mediaAccess.screen
  return undefined
}
