// Parity proof scenarios and rows for Source switch status (P264-P267).
// Uses the debug-only allowlisted `studio-live-sources-seed` smoke command with fake data.

const clearLiveSources = [{ cmd: ['studio-live-sources-seed', {}] }]

export const SCENARIOS = [
  {
    id: 'source-switch-checking',
    steps: [{ cmd: ['studio-live-sources-seed', { checking: true }] }],
    finally: clearLiveSources
  },
  {
    id: 'source-switch-preparing',
    steps: [
      {
        cmd: [
          'studio-live-sources-seed',
          {
            pending: 'camera',
            targetName: 'FaceTime HD'
          }
        ]
      }
    ],
    finally: clearLiveSources
  },
  {
    id: 'source-switch-turning-off',
    steps: [
      {
        cmd: [
          'studio-live-sources-seed',
          {
            pending: 'camera',
            snapshot: {
              sessionId: 'smoke-session',
              sourceRevision: 1,
              pending: {
                requestId: 'req-off',
                kind: 'camera',
                deviceId: null,
                stage: 'preparing'
              }
            }
          }
        ]
      }
    ],
    finally: clearLiveSources
  },
  {
    id: 'source-switch-restoring',
    steps: [
      {
        cmd: [
          'studio-live-sources-seed',
          {
            pending: 'camera',
            snapshot: {
              sessionId: 'smoke-session',
              sourceRevision: 1,
              pending: {
                requestId: 'req-restore',
                kind: 'camera',
                deviceId: 'camera:smoke',
                stage: 'restoring'
              }
            }
          }
        ]
      }
    ],
    finally: clearLiveSources
  },
  {
    id: 'source-switch-unavailable-retry',
    steps: [
      {
        cmd: [
          'studio-live-sources-seed',
          {
            snapshot: {
              sessionId: 'smoke-session',
              sourceRevision: 1,
              health: [{ kind: 'camera', health: 'unavailable' }],
              capabilities: [{ kind: 'camera', supported: true, allowsNone: true }]
            }
          }
        ]
      }
    ],
    finally: clearLiveSources
  },
  {
    id: 'source-switch-unavailable-stop',
    steps: [
      {
        cmd: [
          'studio-live-sources-seed',
          {
            snapshot: {
              sessionId: 'smoke-session',
              sourceRevision: 1,
              health: [{ kind: 'camera', health: 'unavailable' }],
              capabilities: [{ kind: 'camera', supported: false, allowsNone: true }]
            }
          }
        ]
      }
    ],
    finally: clearLiveSources
  },
  {
    id: 'source-switch-output-check',
    steps: [
      {
        cmd: [
          'studio-live-sources-seed',
          {
            snapshot: {
              sessionId: 'smoke-session',
              sourceRevision: 1,
              lastOperation: {
                requestId: 'req-out',
                kind: 'camera',
                stage: 'applied',
                outputObserved: false,
                outputSuperseded: false
              }
            }
          }
        ]
      }
    ],
    finally: clearLiveSources
  },
  {
    id: 'source-switch-superseded',
    steps: [
      {
        cmd: [
          'studio-live-sources-seed',
          {
            snapshot: {
              sessionId: 'smoke-session',
              sourceRevision: 1,
              lastOperation: {
                requestId: 'req-superseded',
                kind: 'camera',
                stage: 'applied',
                outputObserved: false,
                outputSuperseded: true
              }
            }
          }
        ]
      }
    ],
    finally: clearLiveSources
  },
  {
    id: 'source-switch-check-again',
    steps: [
      {
        cmd: [
          'studio-live-sources-seed',
          {
            outputPending: true,
            errorKind: 'camera',
            error: "The source changed, but Videorc couldn't confirm the output. Check again."
          }
        ]
      }
    ],
    finally: clearLiveSources
  }
]

export const ROWS = [
  {
    row: 'P264',
    title: 'Status message "Checking source…"',
    kind: 'text',
    states: ['source-switch-checking'],
    label: '^Checking source…$',
    role: null
  },
  {
    row: 'P264',
    title: 'Status message "Preparing X…"',
    kind: 'text',
    states: ['source-switch-preparing'],
    label: '^Preparing FaceTime HD…$',
    role: null
  },
  {
    row: 'P264',
    title: 'Status message "Turning off…"',
    kind: 'text',
    states: ['source-switch-turning-off'],
    label: '^Turning off…$',
    role: null
  },
  {
    row: 'P264',
    title: 'Status message "Restoring previous source…"',
    kind: 'text',
    states: ['source-switch-restoring'],
    label: '^Restoring previous source…$',
    role: null
  },
  {
    row: 'P265',
    title: 'Unavailable message (choose again)',
    kind: 'text',
    states: ['source-switch-unavailable-retry'],
    label: '^Source unavailable\\. Choose it again to retry, or choose another\\.$',
    role: null
  },
  {
    row: 'P265',
    title: 'Unavailable message (stop first)',
    kind: 'text',
    states: ['source-switch-unavailable-stop'],
    label: '^Source unavailable\\. Stop, then choose it again or choose another\\.$',
    role: null
  },
  {
    row: 'P266',
    title: 'Output check message "Source changed. Checking output…"',
    kind: 'text',
    states: ['source-switch-output-check'],
    label: '^Source changed\\. Checking output…$',
    role: null
  },
  {
    row: 'P266',
    title: 'Output check message (newer scene active)',
    kind: 'text',
    states: ['source-switch-superseded'],
    label: '^Source selected\\. A newer scene is now active\\.$',
    role: null
  },
  {
    row: 'P267',
    title: '"Check again" button',
    kind: 'control',
    states: ['source-switch-check-again'],
    label: '^Check again$',
    role: 'button'
  }
]
