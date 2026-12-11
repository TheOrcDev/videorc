// Notes window (P1037-P1048) and Global Dialogs (P1433-P1452)
// macOS parity proof scenarios and row specs.
//
// Notes safety rule: every scenario that disables OS capture protection to shoot the Notes
// window MUST restore `notes-window-set-capture-protection { enabled: true }` in BOTH
// `close` and `finally` (with `optional: true` in `finally`).
//
// Zero live broadcasts, zero real Google OAuth, zero cloud AI spend.

const STUDIO_TAB = { tab: 'studio' }
const SOURCES_TAB = { tab: 'sources' }
const DESTINATIONS_TAB = { tab: 'streaming' }
const AVATAR_TAB = { tab: 'avatar' }
const SIDEKICK_TAB = { tab: 'ai' }
const SETTINGS_GENERAL = { tab: 'settings', subTab: 'general' }
const SETTINGS_ABOUT = { tab: 'settings', subTab: 'about' }

const NOTES_DEFAULT_BOUNDS = { x: 140, y: 120, width: 640, height: 420 }

const OPEN_NOTES_FOR_SHOT = [
  { cmd: ['notes-window-open'], wait: 400 },
  { cmd: ['notes-window-set-capture-protection', { enabled: false }], optional: true, wait: 250 },
  { cmd: ['notes-window-set-bounds', NOTES_DEFAULT_BOUNDS], optional: true, wait: 300 }
]

const RESTORE_AND_CLOSE_NOTES = [
  { cmd: ['notes-window-parity-seed', { reset: true }], optional: true, wait: 200 },
  { cmd: ['notes-window-set-capture-protection', { enabled: true }], optional: true, wait: 200 },
  { cmd: ['notes-window-close'], optional: true, wait: 350 }
]

const RESET_DIALOGS = [
  { cmd: ['shell-dialogs-parity-seed', { reset: true }], optional: true, wait: 250 }
]

const RESET_AVATAR = [
  { cmd: ['studio-avatar-parity-seed', { clear: true }], optional: true, wait: 250 }
]

const ESC = [{ key: 'Escape', wait: 250 }]

export const SCENARIOS = [
  // --- Notes window (P1037, P1039-P1041, P1045-P1048) ---

  // P1037 (window header "Notes", default 640x420), P1045 (Text size Small/Medium/Large),
  // P1047 (Keep on top pin toggle).
  {
    id: 'notes-default-controls',
    open: STUDIO_TAB,
    window: 'notes',
    steps: [
      ...OPEN_NOTES_FOR_SHOT,
      {
        cmd: [
          'notes-window-save-document',
          { text: 'Opening intro and key talking points for the stream.', fontScale: 'md' }
        ],
        wait: 300
      }
    ],
    windowSteps: [
      { click: { name: 'Large', role: 'radio-button' }, wait: 250 },
      { click: { id: 'notes-keep-on-top' }, wait: 250 }
    ],
    close: [
      {
        cmd: ['notes-window-set-capture-protection', { enabled: true }],
        optional: true,
        wait: 200
      },
      { cmd: ['notes-window-close'], optional: true, wait: 350 }
    ],
    finally: RESTORE_AND_CLOSE_NOTES
  },

  // P1039: "These notes can appear in your recording" capture-protection alert.
  {
    id: 'notes-capture-exposed',
    open: STUDIO_TAB,
    window: 'notes',
    steps: [
      ...OPEN_NOTES_FOR_SHOT,
      {
        cmd: ['notes-window-parity-seed', { reset: true, captureProtected: false }],
        wait: 350
      }
    ],
    close: RESTORE_AND_CLOSE_NOTES,
    finally: RESTORE_AND_CLOSE_NOTES
  },

  // P1040: "Couldn't open your notes. Nothing was changed." + "Retry".
  {
    id: 'notes-load-failed',
    open: STUDIO_TAB,
    window: 'notes',
    steps: [
      ...OPEN_NOTES_FOR_SHOT,
      {
        cmd: ['notes-window-parity-seed', { reset: true, loadFailed: true }],
        wait: 350
      }
    ],
    close: RESTORE_AND_CLOSE_NOTES,
    finally: RESTORE_AND_CLOSE_NOTES
  },

  // P1041: "Couldn't save your notes. Your text is still here." + "Retry".
  {
    id: 'notes-save-failed',
    open: STUDIO_TAB,
    window: 'notes',
    steps: [
      ...OPEN_NOTES_FOR_SHOT,
      {
        cmd: ['notes-window-parity-seed', { reset: true, saveFailed: true }],
        wait: 350
      }
    ],
    close: RESTORE_AND_CLOSE_NOTES,
    finally: RESTORE_AND_CLOSE_NOTES
  },

  // P1046 (variant 1): "Couldn't keep on top" pin failure status.
  {
    id: 'notes-pin-failed',
    open: STUDIO_TAB,
    window: 'notes',
    steps: [
      ...OPEN_NOTES_FOR_SHOT,
      {
        cmd: ['notes-window-parity-seed', { reset: true, pinError: 'failed' }],
        wait: 350
      }
    ],
    close: RESTORE_AND_CLOSE_NOTES,
    finally: RESTORE_AND_CLOSE_NOTES
  },

  // P1046 (variant 2): "Keep on top isn't available" pin unavailable status.
  {
    id: 'notes-pin-unavailable',
    open: STUDIO_TAB,
    window: 'notes',
    steps: [
      ...OPEN_NOTES_FOR_SHOT,
      {
        cmd: ['notes-window-parity-seed', { reset: true, pinError: 'unavailable' }],
        wait: 350
      }
    ],
    close: RESTORE_AND_CLOSE_NOTES,
    finally: RESTORE_AND_CLOSE_NOTES
  },

  // P1048: Close flush (edits flushed before Notes window closes).
  {
    id: 'notes-close-flush',
    open: STUDIO_TAB,
    window: 'notes',
    steps: [
      { cmd: ['notes-window-parity-seed', { resetFlush: true }], wait: 200 },
      ...OPEN_NOTES_FOR_SHOT,
      {
        cmd: ['notes-window-save-document', { text: 'Flush on close proof line', fontScale: 'sm' }],
        wait: 250
      },
      {
        cmd: ['notes-window-set-capture-protection', { enabled: true }],
        optional: true,
        wait: 200
      },
      { cmd: ['notes-window-close'], wait: 350 },
      {
        cmd: ['notes-window-parity-seed', { expectFlushedText: 'Flush on close proof line' }],
        wait: 200
      },
      ...OPEN_NOTES_FOR_SHOT,
      {
        cmd: ['notes-window-save-document', { text: 'Flush on close proof line', fontScale: 'sm' }],
        wait: 250
      }
    ],
    close: RESTORE_AND_CLOSE_NOTES,
    finally: RESTORE_AND_CLOSE_NOTES
  },

  // --- Global Dialogs (P1433-P1452) ---

  // P1433, P1434: What's New dialog over Studio with highlights, skipped releases,
  // "Full release notes", and "Continue".
  {
    id: 'dialog-whats-new',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'shell-dialogs-parity-seed',
          {
            reset: true,
            whatsNew: {
              version: '0.39.0-beta.1',
              summary: 'Faster studio switching, sharper notes, and cleaner global dialogs.',
              highlights: [
                'Notes window flushes edits on close and reports load errors cleanly.',
                'Global dialogs share consistent keyboard traps and focus order.'
              ],
              skipped: ['0.38.1-beta.2'],
              openNow: true
            }
          }
        ],
        wait: 400
      }
    ],
    close: [...ESC, ...RESET_DIALOGS],
    finally: RESET_DIALOGS
  },

  // P1435: Reopen What's New from Settings -> About ("What's new...").
  {
    id: 'dialog-whats-new-reopen',
    open: SETTINGS_ABOUT,
    steps: [
      {
        cmd: [
          'shell-dialogs-parity-seed',
          {
            reset: true,
            whatsNew: {
              version: '0.39.0-beta.1',
              summary: 'Reopened from Settings -> About.',
              highlights: ['Manual reopen from Settings -> About works reliably.'],
              skipped: [],
              openNow: false
            }
          }
        ],
        wait: 300
      },
      { click: { id: 'whats-new' }, wait: 400 }
    ],
    close: [...ESC, ...RESET_DIALOGS],
    finally: RESET_DIALOGS
  },

  // P1436, P1437, P1438: End livestream ("End livestream?", "Keep streaming", "End livestream").
  {
    id: 'dialog-end-livestream',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'shell-dialogs-parity-seed',
          {
            reset: true,
            endLivestream: {
              origin: 'button',
              handOff: false,
              platforms: ['YouTube', 'Twitch'],
              alsoRecords: true
            }
          }
        ],
        wait: 400
      }
    ],
    close: [...ESC, ...RESET_DIALOGS],
    finally: RESET_DIALOGS
  },

  // P1436, P1438, P1439: End livestream and quit with managed cloud hand-off.
  {
    id: 'dialog-end-livestream-quit-handoff',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'shell-dialogs-parity-seed',
          {
            reset: true,
            endLivestream: {
              origin: 'quit',
              handOff: true,
              platforms: ['YouTube'],
              alsoRecords: false
            }
          }
        ],
        wait: 400
      }
    ],
    close: [...ESC, ...RESET_DIALOGS],
    finally: RESET_DIALOGS
  },

  // P1436, P1438, P1439: End livestream and close with managed cloud hand-off.
  {
    id: 'dialog-end-livestream-close-handoff',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'shell-dialogs-parity-seed',
          {
            reset: true,
            endLivestream: {
              origin: 'close',
              handOff: true,
              platforms: ['Twitch'],
              alsoRecords: false
            }
          }
        ],
        wait: 400
      }
    ],
    close: [...ESC, ...RESET_DIALOGS],
    finally: RESET_DIALOGS
  },

  // P1440: Go Live dialog (GoLiveDialogGate) opened over a non-Studio page (dry UI only).
  {
    id: 'dialog-go-live-gate',
    open: SOURCES_TAB,
    steps: [{ cmd: ['open-tab', { ...SOURCES_TAB, dialog: 'go-live' }], wait: 500 }],
    close: ESC,
    finally: ESC
  },

  // P1441: Command palette dialog (Cmd+K overlay).
  {
    id: 'dialog-command-palette',
    open: STUDIO_TAB,
    steps: [{ cmd: ['open-tab', { ...STUDIO_TAB, dialog: 'palette' }], wait: 500 }],
    close: ESC,
    finally: ESC
  },

  // P1442: First-run setup (whole window surface).
  {
    id: 'dialog-first-run',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: ['open-tab', { ...STUDIO_TAB, dialog: 'first-run', step: 'permissions' }],
        wait: 500
      }
    ],
    close: [
      { click: { name: 'Skip setup', role: 'button' }, opt: true, wait: 350 },
      { cmd: ['open-tab', STUDIO_TAB], optional: true, wait: 300 }
    ],
    finally: [
      { click: { name: 'Skip setup', role: 'button' }, opt: true, wait: 350 },
      { cmd: ['open-tab', STUDIO_TAB], optional: true, wait: 300 }
    ]
  },

  // P1443: AgentsWatcher activity notice behind the bell with "Open Settings".
  {
    id: 'dialog-agents-watcher',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'shell-dialogs-parity-seed',
          {
            reset: true,
            agentActivity: {
              id: 'agent-parity-1',
              notice: 'Claude Desktop switched to Scene 2.'
            }
          }
        ],
        wait: 350
      },
      { click: { name: 'Notifications, 1 unread', role: 'button' }, opt: true, wait: 300 },
      { click: { name: 'Notifications', role: 'button' }, opt: true, wait: 300 }
    ],
    close: [...ESC, ...RESET_DIALOGS],
    finally: [...ESC, ...RESET_DIALOGS]
  },

  // P1444: Global Toaster (main window toast with title, description, and dismiss control).
  {
    id: 'dialog-toaster',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'ui-toast',
          {
            id: 'parity-toast-global',
            kind: 'success',
            title: 'Scene saved',
            description: 'Your studio layout is ready.',
            durationMs: 30000
          }
        ],
        wait: 350
      }
    ],
    close: [{ click: { name: 'Dismiss notification', role: 'button' }, opt: true, wait: 250 }],
    finally: [{ click: { name: 'Dismiss notification', role: 'button' }, opt: true, wait: 250 }]
  },

  // P1445: Root error panel ("Videorc hit a problem", "Try again", "Reload Videorc", "Copy details").
  {
    id: 'dialog-root-error',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: ['shell-dialogs-parity-seed', { reset: true, errorPanel: 'root' }],
        wait: 400
      }
    ],
    close: RESET_DIALOGS,
    finally: RESET_DIALOGS
  },

  // P1446: Page error panel ("This page hit a problem", "Reload page", "Copy details").
  {
    id: 'dialog-page-error',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: ['shell-dialogs-parity-seed', { reset: true, errorPanel: 'page' }],
        wait: 400
      }
    ],
    close: RESET_DIALOGS,
    finally: RESET_DIALOGS
  },

  // P1447: Generic shell ConfirmDialog (default "Cancel", focus trap, Esc).
  {
    id: 'dialog-confirm',
    open: STUDIO_TAB,
    steps: [
      {
        cmd: [
          'shell-dialogs-parity-seed',
          {
            reset: true,
            confirm: {
              title: 'Delete scene?',
              description: 'This removes the scene from your studio. You can recreate it later.',
              cancelLabel: 'Cancel',
              confirmLabel: 'Delete',
              destructive: true
            }
          }
        ],
        wait: 400
      }
    ],
    close: [...ESC, ...RESET_DIALOGS],
    finally: RESET_DIALOGS
  },

  // P1448: Cloud AI consent ("Allow cloud AI" / "Not now") on Avatar page.
  {
    id: 'dialog-cloud-ai-consent',
    open: AVATAR_TAB,
    steps: [
      {
        cmd: ['studio-avatar-parity-seed', { signedIn: true, entitled: true, consented: false }],
        wait: 350
      },
      { scroll: { dy: 1200 }, wait: 350 },
      { click: { name: 'Allow cloud AI', role: 'button' }, wait: 400 }
    ],
    close: [...ESC, ...RESET_AVATAR],
    finally: [...ESC, ...RESET_AVATAR]
  },

  // P1449: Sidekick consent ("Turn on Sidekick Live?" / "Not now" / "Allow and turn on").
  {
    id: 'dialog-sidekick-consent',
    open: SIDEKICK_TAB,
    steps: [
      {
        cmd: ['shell-dialogs-parity-seed', { reset: true, sidekickConsent: true }],
        wait: 400
      }
    ],
    close: [...ESC, ...RESET_DIALOGS],
    finally: RESET_DIALOGS
  },

  // P1450: YouTube consent ("Connect YouTube to Videorc", "Cancel" / "Continue to Google").
  {
    id: 'dialog-youtube-consent',
    open: DESTINATIONS_TAB,
    steps: [
      {
        cmd: ['shell-dialogs-parity-seed', { reset: true, youtubeConsent: true }],
        wait: 400
      }
    ],
    close: [...ESC, ...RESET_DIALOGS],
    finally: RESET_DIALOGS
  },

  // P1451 (variant 1): Lock alert with "Sign in" action (signed-out Sidekick).
  {
    id: 'dialog-lock-alert-signin',
    open: SIDEKICK_TAB,
    steps: [{ cmd: ['studio-avatar-parity-seed', { clear: true }], optional: true, wait: 300 }]
  },

  // P1451 (variant 2): Lock alert with "View Premium" action (signed-in non-entitled Avatar).
  {
    id: 'dialog-lock-alert-premium',
    open: AVATAR_TAB,
    steps: [
      {
        cmd: ['studio-avatar-parity-seed', { signedIn: true, entitled: false, consented: false }],
        wait: 350
      }
    ],
    close: RESET_AVATAR,
    finally: RESET_AVATAR
  },

  // P1452: OBS import dialog opened on Settings -> General with collections, profiles, and report.
  {
    id: 'dialog-obs-import',
    open: SETTINGS_GENERAL,
    steps: [
      {
        cmd: ['shell-dialogs-parity-seed', { reset: true, obsImport: 'found' }],
        wait: 400
      }
    ],
    close: [...ESC, ...RESET_DIALOGS],
    finally: RESET_DIALOGS
  }
]

export const ROWS = [
  // --- Notes window (P1037, P1039-P1041, P1045-P1048) ---
  {
    row: 'P1037',
    title: 'Notes window title "Notes"',
    kind: 'text',
    states: ['notes-default-controls'],
    label: '^Notes$',
    role: 'window'
  },
  {
    row: 'P1037',
    title: 'Notes teleprompter editor focusable',
    kind: 'control',
    states: ['notes-default-controls'],
    label: '^Notes for this recording$',
    role: 'multiline-text-input'
  },
  {
    row: 'P1038',
    title: 'Notes textarea "Notes for this recording"',
    kind: 'control',
    states: ['notes-default-controls'],
    label: '^Notes for this recording$',
    role: 'multiline-text-input'
  },
  {
    row: 'P1042',
    title: 'Word count',
    kind: 'text',
    states: ['notes-default-controls'],
    label: '^\\d+ words?$'
  },
  {
    row: 'P1043',
    title: 'Save state',
    kind: 'text',
    states: ['notes-default-controls'],
    label: '^Saved$'
  },
  {
    row: 'P1043',
    title: 'Save state after a failed save',
    kind: 'text',
    states: ['notes-save-failed'],
    label: '^Not saved$'
  },
  {
    row: 'P1044',
    title: '"Hidden from recordings and streams"',
    kind: 'text',
    states: ['notes-default-controls'],
    label: '^Hidden from recordings and streams$'
  },
  {
    row: 'P1039',
    title: 'Capture-exposed alert title',
    kind: 'text',
    states: ['notes-capture-exposed'],
    label: '^These notes can appear in your recording$',
    role: 'alert'
  },
  {
    row: 'P1039',
    title: 'Capture-exposed alert body',
    kind: 'text',
    states: ['notes-capture-exposed'],
    label:
      "^Videorc couldn't hide this window from screen capture\\. Keep it off the screen you capture, or close it\\.$"
  },
  {
    row: 'P1040',
    title: 'Notes load failure message',
    kind: 'text',
    states: ['notes-load-failed'],
    label: "^Couldn't open your notes\\. Nothing was changed\\.$"
  },
  {
    row: 'P1040',
    title: 'Notes load failure Retry button',
    kind: 'control',
    states: ['notes-load-failed'],
    label: '^Retry$',
    role: 'button'
  },
  {
    row: 'P1041',
    title: 'Notes save failure message',
    kind: 'text',
    states: ['notes-save-failed'],
    label: "^Couldn't save your notes\\. Your text is still here\\.$"
  },
  {
    row: 'P1041',
    title: 'Notes save failure Retry button',
    kind: 'control',
    states: ['notes-save-failed'],
    label: '^Retry$',
    role: 'button'
  },
  {
    row: 'P1041',
    title: 'Notes save failure footer status "Not saved"',
    kind: 'text',
    states: ['notes-save-failed'],
    label: '^Not saved$',
    role: 'status'
  },
  {
    row: 'P1045',
    title: 'Notes "Text size" radio group',
    kind: 'text',
    states: ['notes-default-controls'],
    label: '^Text size$',
    role: 'radio-group'
  },
  {
    row: 'P1045',
    title: 'Notes "Text size": Small',
    kind: 'control',
    states: ['notes-default-controls'],
    label: '^Small$',
    role: 'radio-button'
  },
  {
    row: 'P1045',
    title: 'Notes "Text size": Medium',
    kind: 'control',
    states: ['notes-default-controls'],
    label: '^Medium$',
    role: 'radio-button'
  },
  {
    row: 'P1045',
    title: 'Notes "Text size": Large',
    kind: 'control',
    states: ['notes-default-controls'],
    label: '^Large$',
    role: 'radio-button'
  },
  {
    row: 'P1046',
    title: 'Notes pin error ("Couldn\'t keep on top")',
    kind: 'text',
    states: ['notes-pin-failed'],
    label: "^Couldn't keep on top$"
  },
  {
    row: 'P1046',
    title: 'Notes pin error ("Keep on top isn\'t available")',
    kind: 'text',
    states: ['notes-pin-unavailable'],
    label: "^Keep on top isn't available$"
  },
  {
    row: 'P1047',
    title: 'Notes "Keep on top" pin toggle',
    kind: 'control',
    states: ['notes-default-controls'],
    label: '^Keep on top$',
    role: 'button'
  },
  {
    row: 'P1048',
    title: 'Notes close flush verified and saved',
    kind: 'text',
    states: ['notes-close-flush'],
    label: '^Saved$',
    role: 'status'
  },
  {
    row: 'P1048',
    title: 'Notes close flush word count matches flushed text',
    kind: 'text',
    states: ['notes-close-flush'],
    label: '^5 words$'
  },

  // --- Global Dialogs (P1433-P1452) ---
  {
    row: 'P1433',
    title: 'What\'s New dialog title "What\'s new in Videorc {v}"',
    kind: 'text',
    states: ['dialog-whats-new'],
    label: "^What's new in Videorc 0\\.39\\.0 Beta 1$",
    role: 'dialog'
  },
  {
    row: 'P1433',
    title: "What's New highlight bullet",
    kind: 'text',
    states: ['dialog-whats-new'],
    label: '^• Notes window flushes edits on close and reports load errors cleanly\\.$'
  },
  {
    row: 'P1433',
    title: "What's New skipped releases line",
    kind: 'text',
    states: ['dialog-whats-new'],
    label: '^Also includes 0\\.38\\.1 Beta 2\\.$'
  },
  {
    row: 'P1434',
    title: 'What\'s New "Full release notes" button',
    kind: 'control',
    states: ['dialog-whats-new'],
    label: '^Full release notes$',
    role: 'button'
  },
  {
    row: 'P1434',
    title: 'What\'s New "Continue" button',
    kind: 'control',
    states: ['dialog-whats-new'],
    label: '^Continue$',
    role: 'button'
  },
  {
    row: 'P1435',
    title: "What's New reopen from Settings -> About",
    kind: 'text',
    states: ['dialog-whats-new-reopen'],
    label: "^What's new in Videorc 0\\.39\\.0 Beta 1$",
    role: 'dialog'
  },
  {
    row: 'P1435',
    title: 'What\'s New reopen "Continue" button',
    kind: 'control',
    states: ['dialog-whats-new-reopen'],
    label: '^Continue$',
    role: 'button'
  },
  {
    row: 'P1436',
    title: 'End livestream dialog "End livestream?"',
    kind: 'text',
    states: ['dialog-end-livestream'],
    label: '^End livestream\\?$',
    role: 'dialog'
  },
  {
    row: 'P1436',
    title: 'End livestream dialog "End livestream and quit?"',
    kind: 'text',
    states: ['dialog-end-livestream-quit-handoff'],
    label: '^End livestream and quit\\?$',
    role: 'dialog'
  },
  {
    row: 'P1436',
    title: 'End livestream dialog "End livestream and close?"',
    kind: 'text',
    states: ['dialog-end-livestream-close-handoff'],
    label: '^End livestream and close\\?$',
    role: 'dialog'
  },
  {
    row: 'P1437',
    title: 'End livestream "Keep streaming" button',
    kind: 'control',
    states: ['dialog-end-livestream'],
    label: '^Keep streaming$',
    role: 'button'
  },
  {
    row: 'P1438',
    title: 'End livestream "End livestream" button',
    kind: 'control',
    states: ['dialog-end-livestream'],
    label: '^End livestream$',
    role: 'button'
  },
  {
    row: 'P1438',
    title: 'End livestream "End livestream and quit" button',
    kind: 'control',
    states: ['dialog-end-livestream-quit-handoff'],
    label: '^End livestream and quit$',
    role: 'button'
  },
  {
    row: 'P1438',
    title: 'End livestream "End livestream and close" button',
    kind: 'control',
    states: ['dialog-end-livestream-close-handoff'],
    label: '^End livestream and close$',
    role: 'button'
  },
  {
    row: 'P1439',
    title: 'End livestream hand-off "Quit and keep it live"',
    kind: 'control',
    states: ['dialog-end-livestream-quit-handoff'],
    label: '^Quit and keep it live$',
    role: 'button'
  },
  {
    row: 'P1439',
    title: 'End livestream hand-off "Close and keep it live"',
    kind: 'control',
    states: ['dialog-end-livestream-close-handoff'],
    label: '^Close and keep it live$',
    role: 'button'
  },
  {
    row: 'P1440',
    title: 'Go Live dialog (GoLiveDialogGate over non-Studio page)',
    kind: 'text',
    states: ['dialog-go-live-gate'],
    label: '^Go live$',
    role: 'dialog'
  },
  {
    row: 'P1440',
    title: 'Go Live dialog "Cancel" button',
    kind: 'control',
    states: ['dialog-go-live-gate'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P1440',
    title: 'Go Live dialog confirm button (dry disabled state)',
    kind: 'text',
    states: ['dialog-go-live-gate'],
    label: '^Go live( on |$)',
    role: 'button',
    disabled: true
  },
  {
    row: 'P1441',
    title: 'Command palette dialog "Search"',
    kind: 'text',
    states: ['dialog-command-palette'],
    label: '^Search$',
    role: 'dialog'
  },
  {
    row: 'P1441',
    title: 'Command palette command row focusable',
    kind: 'control',
    states: ['dialog-command-palette'],
    label: '^Start recording$',
    role: 'button'
  },
  {
    row: 'P1442',
    title: 'First-run setup whole-window heading',
    kind: 'text',
    states: ['dialog-first-run'],
    label: '^Welcome to Videorc$'
  },
  {
    row: 'P1442',
    title: 'First-run setup "Skip setup" button',
    kind: 'control',
    states: ['dialog-first-run'],
    label: '^Skip setup$',
    role: 'button'
  },
  {
    row: 'P1443',
    title: 'AgentsWatcher notice title in bell list',
    kind: 'text',
    states: ['dialog-agents-watcher'],
    label: '^Claude Desktop switched to Scene 2$'
  },
  {
    row: 'P1443',
    title: 'AgentsWatcher "Open Settings" action',
    kind: 'control',
    states: ['dialog-agents-watcher'],
    label: '^Open Settings$',
    role: 'button'
  },
  {
    row: 'P1444',
    title: 'Toaster toast title',
    kind: 'text',
    states: ['dialog-toaster'],
    label: '^Scene saved$'
  },
  {
    row: 'P1444',
    title: 'Toaster toast description',
    kind: 'text',
    states: ['dialog-toaster'],
    label: '^Your studio layout is ready\\.$'
  },
  {
    row: 'P1444',
    title: 'Toaster dismiss button',
    kind: 'text',
    states: ['dialog-toaster'],
    label: '^Dismiss notification$',
    role: 'button'
  },
  {
    row: 'P1445',
    title: 'Root error panel alert "Videorc hit a problem"',
    kind: 'text',
    states: ['dialog-root-error'],
    label: '^Videorc hit a problem$',
    role: 'alert'
  },
  {
    row: 'P1445',
    title: 'Root error "Try again" button',
    kind: 'control',
    states: ['dialog-root-error'],
    label: '^Try again$',
    role: 'button'
  },
  {
    row: 'P1445',
    title: 'Root error "Reload Videorc" button',
    kind: 'control',
    states: ['dialog-root-error'],
    label: '^Reload Videorc$',
    role: 'button'
  },
  {
    row: 'P1445',
    title: 'Root error "Copy details" button',
    kind: 'control',
    states: ['dialog-root-error'],
    label: '^Copy details$',
    role: 'button'
  },
  {
    row: 'P1446',
    title: 'Page error alert "This page hit a problem"',
    kind: 'text',
    states: ['dialog-page-error'],
    label: '^This page hit a problem$',
    role: 'alert',
    description: '^Other pages still work\\.$'
  },
  {
    row: 'P1446',
    title: 'Page error "Reload page" button',
    kind: 'control',
    states: ['dialog-page-error'],
    label: '^Reload page$',
    role: 'button'
  },
  {
    row: 'P1446',
    title: 'Page error "Copy details" button',
    kind: 'control',
    states: ['dialog-page-error'],
    label: '^Copy details$',
    role: 'button'
  },
  {
    row: 'P1447',
    title: 'ConfirmDialog title',
    kind: 'text',
    states: ['dialog-confirm'],
    label: '^Delete scene\\?$',
    role: 'dialog'
  },
  {
    row: 'P1447',
    title: 'ConfirmDialog default "Cancel" button',
    kind: 'control',
    states: ['dialog-confirm'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P1447',
    title: 'ConfirmDialog destructive action button',
    kind: 'control',
    states: ['dialog-confirm'],
    label: '^Delete$',
    role: 'button'
  },
  {
    row: 'P1448',
    title: 'Cloud AI consent dialog title',
    kind: 'text',
    states: ['dialog-cloud-ai-consent'],
    label: '^Allow cloud AI$',
    role: 'dialog'
  },
  {
    row: 'P1448',
    title: 'Cloud AI consent "Not now" button',
    kind: 'control',
    states: ['dialog-cloud-ai-consent'],
    label: '^Not now$',
    role: 'button'
  },
  {
    row: 'P1448',
    title: 'Cloud AI consent "Allow cloud AI" button',
    kind: 'control',
    states: ['dialog-cloud-ai-consent'],
    id: 'avatar-consent-allow',
    label: '^Allow cloud AI$',
    role: 'button'
  },
  {
    row: 'P1449',
    title: 'Sidekick consent dialog "Turn on Sidekick Live?"',
    kind: 'text',
    states: ['dialog-sidekick-consent'],
    label: '^Turn on Sidekick Live\\?$',
    role: 'dialog'
  },
  {
    row: 'P1449',
    title: 'Sidekick consent "Not now" button',
    kind: 'control',
    states: ['dialog-sidekick-consent'],
    label: '^Not now$',
    role: 'button'
  },
  {
    row: 'P1449',
    title: 'Sidekick consent "Allow and turn on" button',
    kind: 'control',
    states: ['dialog-sidekick-consent'],
    label: '^Allow and turn on$',
    role: 'button'
  },
  {
    row: 'P1450',
    title: 'YouTube consent dialog "Connect YouTube to Videorc"',
    kind: 'text',
    states: ['dialog-youtube-consent'],
    label: '^Connect YouTube to Videorc$',
    role: 'dialog'
  },
  {
    row: 'P1450',
    title: 'YouTube consent "Privacy Policy" link',
    kind: 'control',
    states: ['dialog-youtube-consent'],
    label: '^Privacy Policy$',
    role: 'button'
  },
  {
    row: 'P1450',
    title: 'YouTube consent agreement checkbox',
    kind: 'control',
    states: ['dialog-youtube-consent'],
    label: '^I agree to the Videorc and YouTube terms',
    role: 'check-box'
  },
  {
    row: 'P1450',
    title: 'YouTube consent "Cancel" button',
    kind: 'control',
    states: ['dialog-youtube-consent'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P1450',
    title: 'YouTube consent "Continue to Google" disabled before check',
    kind: 'text',
    states: ['dialog-youtube-consent'],
    label: '^Continue to Google$',
    role: 'button',
    disabled: true
  },
  {
    row: 'P1451',
    title: 'Lock alert "Sign in" action',
    kind: 'control',
    states: ['dialog-lock-alert-signin'],
    label: '^Sign in$',
    role: 'button'
  },
  {
    row: 'P1451',
    title: 'Lock alert "View Premium" action',
    kind: 'control',
    states: ['dialog-lock-alert-premium'],
    label: '^View Premium$',
    role: 'button'
  },
  {
    row: 'P1452',
    title: 'OBS import dialog "Import from OBS"',
    kind: 'text',
    states: ['dialog-obs-import'],
    label: '^Import from OBS$',
    role: 'dialog'
  },
  {
    row: 'P1452',
    title: 'OBS import "Scene collection" select',
    kind: 'control',
    states: ['dialog-obs-import'],
    label: '^Scene collection$',
    role: 'combo-box'
  },
  {
    row: 'P1452',
    title: 'OBS import "Profile" select',
    kind: 'control',
    states: ['dialog-obs-import'],
    label: '^Profile$',
    role: 'combo-box'
  },
  {
    row: 'P1452',
    title: 'OBS import verdict heading "Will import"',
    kind: 'text',
    states: ['dialog-obs-import'],
    label: '^Will import$'
  },
  {
    row: 'P1452',
    title: 'OBS import verdict heading "Won\'t import"',
    kind: 'text',
    states: ['dialog-obs-import'],
    label: "^Won't import$"
  },
  {
    row: 'P1452',
    title: 'OBS import "Cancel" button',
    kind: 'control',
    states: ['dialog-obs-import'],
    label: '^Cancel$',
    role: 'button'
  },
  {
    row: 'P1452',
    title: 'OBS import "Import setup" button',
    kind: 'control',
    states: ['dialog-obs-import'],
    label: '^Import setup$',
    role: 'button'
  }
]
