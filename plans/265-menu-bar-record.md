# Plan 265: Record from the menu bar

## Status and scope

- **Status:** IN PROGRESS 2026-12-14 on `feat/menu-bar-record`. The owner's
  ask: start and stop a recording from the macOS menu bar, without bringing
  Videorc's window forward.
- **App:** the GPUI app (`apps/videorc`) and its framework-free core
  (`crates/videorc-app-core`). The Electron app gets nothing.
- **In scope:** a macOS `NSStatusItem` with a menu, its icon per state, a
  Settings → General switch, two debug-only smoke commands and
  `pnpm smoke:status-item`.
- **Out of scope here:** the Windows and Linux items (D6), Go Live from the
  menu (it needs the Go Live dialog). Hide screen and Clips joined the menu
  later (D10).
- **Words:** the glossary entry "Menu bar item" in [`CONTEXT.md`](../CONTEXT.md)
  and "The menu bar item" in [`docs/ui-copy.md`](../docs/ui-copy.md).
- **Amends:** plan 260 said a tray was "None needed"
  ([260](260-gpui-rewrite.md), Electron's jobs) and plan 260's Windows code
  plan put a tray icon out of scope. Both now point here.

## What exists today

- No platform has a menu bar or tray item, and GPUI has no `NSStatusItem`
  or `Shell_NotifyIcon` (plan 260, "No tray").
- Every word the item needs already exists: the status bar's state words
  and clock (`studio/transport.rs` `session_status`, `StatusBarView`), the
  Record button's stop words (`stop_control`, `TransportView`), ⌘K's "Start
  recording" (a literal in `command_palette/mod.rs`), the room's cloud
  recording labels (`screen_views.rs`) and the App menu's "Quit Videorc".
- `stop_decision` (`studio/session.rs`) already asks first while on air for
  any origin that isn't a hotkey or a remote.
- `ExitGuard::request_quit` asks "End livestream and quit?" while on air;
  `ExitGuard::show_main_window` brings the main window back.

## Decisions

- **D1. macOS first.** The owner's machine, and the only platform where
  `objc2-app-kit` (already a dependency) gives the item with no new crate.
  The model is platform-neutral so Windows and Linux plug into it (D6).
- **D2. A click opens a menu, never a recording.** Left and right click both
  open it (the status-item convention). A one-click toggle would start
  recordings nobody meant to start. The menu, top to bottom: the status
  line (disabled), the one action, a disabled note when there is one, a
  separator, "Open Videorc", a separator, "Quit Videorc".
- **D3. The action is the Studio's.** It is derived from `TransportView` (and
  the talk-show room's cloud recording) so it can never disagree with the
  Record button: "Start recording" idle, `stop_label` while active ("Stop
  recording", "End livestream", "Stopping…", "Force stop", "Cancel
  livestream"), "Starting…" disabled while Record's own start runs, and the
  room's "Stop recording" while its cloud recording runs. A disabled Start
  recording carries the Studio's reason as the note line. "Start recording"
  moves into a core constant that ⌘K uses too.
- **D4. `StopOrigin::MenuBar` asks while on air.** Not live, it stops at once;
  live, it is Confirm, never Stop and never Arm (a `stop_decision` table
  test). On Confirm the app brings the main window forward so the End
  livestream dialog is seen. A refused start shows the main window and the
  same start-blocked dialog ⌘K shows. `RecordOrigin::MenuBar` names "the
  menu bar" in the Record log line. Quit goes through
  `ExitGuard::request_quit`. A click carries what its Stop entry was for
  (`StatusItemClick`, `StopTarget`): the local session by its id, the start
  in flight by its number until the backend has named its session (a Cancel
  livestream then cancels that start, as the Studio's button does, B-16, and
  never a later one), or the room's talk show. The Studio stops only that one
  (`Studio::request_stop_of`, `stop_of`): it checks under the lock the
  question is built under, under the lock the stop is marked under, and once
  the stop has waited for any start in flight, and the backend checks last
  (`session.stop`'s `expectedSessionId`, `stop_recording_of`), before it
  touches the chat or the capture. So a click queued before its session ended
  never stops the next one, asks about it, or ends a talk show begun since.
  The target is the one the menu opened on (`OpenedStop`, set from the menu's
  `menuWillOpen:`): the main queue runs while a menu tracks (probed on macOS
  26, 2026-12-19), so a recording can end and another begin under the pointer.
  A menu opened on Start recording has no target, so the Stop recording that
  takes its place stops nothing; one opened on a dimmed "Starting…" has that
  start, and a Start recording that takes the place of a dimmed row works.
  One opened on a dimmed row never sends the Force stop that takes its place;
  the Stop recording a failed stop brings back works. A status that names no session, with no start
  of this Studio's behind it, has no target, and a named stop never goes out
  unnamed.
  A start owns a session only when that session began after its request went
  out (`mark_start_sent`): one refused before that (an SRT Camera with no
  signal) never hands its Cancel another client's recording.
  The End livestream question keeps the target through its answer
  (`stop_question_target`). A stop that joins one on its way takes its answer
  only when that one was sent for the same session; otherwise it runs after
  it, held to its own session. Any other unnamed stop
  (the Studio's button, a hotkey, a remote) names nothing to the backend. A click whose row changed kind under the pointer (Stop recording
  became Start recording, or the room's became the local session's) does
  nothing (`click_means_its_row`). The room's
  Stop recording is held to its show and to that one of its recordings the
  same way (`with_room_recording`, `stop_cloud_recording_of`,
  `recordingRun`), since one show can record more than once. The backend
  numbers the recordings it sees (`RecordingRuns`): the cloud's `since` is its
  oldest output still recording, so it moves within one recording. A number
  counts only within the backend process that gave it (`CloudRecordingRun`):
  after a backend restart an open menu's Stop recording goes by its show
  alone. A recording that ends and another that begins between two cloud
  states can't be told apart. The room's "Starting…" row is already for its show, so the Stop
  recording that takes its place works in an open menu. In an open room Start recording follows the
  room's reasons, as the Studio's Record does. The menu offers no End livestream for a talk
  show, but a Stop that runs after another one's can end one, so that is held
  to its show too (`end_talk_show_livestream`),
  and the backend checks `showId` under the lock it takes the show's control
  from (`recording_stop_of`, `legs_end_of`). An answer settles only the show
  it was sent for, so a show that took the room meanwhile keeps its
  destinations, its chat and "on air"; `endedShowId` in the answer names the
  show that did end, so its YouTube broadcast completes though the status has
  moved on. A show that ends by itself while any stop runs waits for that stop
  (`ended_show`), which completes it however it ends, also when the request
  failed after the legs went down; when a Go Live that waited for that stop
  has settled the show already, its run goes on (`claim_ended`). The
  app assumes the backend it ships with; `--backend` with an older build
  ignores these names, as it would any newer parameter.
- **D5. SF Symbols, red only while recording or on air.** (2026-12-23, the
  owner: "can we put Videorc logo in the menu bar". The symbols below are
  replaced by Videorc's mark, `assets/brand/menu-bar/videorc-mark.svg`: a
  template at idle, the same shape with a red dot beside it while recording
  and with red waves around it on air. The app draws it itself, so the text
  title below is gone too. The rest of D5 stands.) A stream-only
  start or stop writes no file, so it shows the idle picture beside its
  words ("Starting…", "Stopping…"), never the recording one. Idle is
  `record.circle` as a template image (no colour at idle: colour is
  information). Recording is `record.circle.fill` and on air
  `dot.radiowaves.left.and.right`, both in `systemRedColor` (macOS 12
  symbol configurations, the app's floor): on air through a palette
  configuration, recording through a hierarchical one, so its disc and
  inner dot read apart (one palette red paints a solid dot). Steady, never
  blinking. If a symbol can't be made, the button shows a text title and
  logs once, so the item is never invisible. The accessibility name is
  "Videorc, {state word}", with no clock; state is never colour alone.
- **D6. Windows and Linux are follow-ups, with no `tray-icon` crate.**
  - Windows: a hand-written `Shell_NotifyIconW` on its own thread and hidden
    top-level window, copying `platform/windows/contrast.rs`; every API is
    already behind enabled `windows-sys` features. Re-add on `TaskbarCreated`,
    `NIM_DELETE` on quit.
  - Linux: a hand-written StatusNotifierItem and `com.canonical.dbusmenu` over
    the zbus 5 connection the app already opens (`platform/linux/bus.rs`).
    Stock GNOME shows nothing without the AppIndicator extension, so the
    unavailable state needs its own copy and diagnostics.
  - Why not `tray-icon`: its default Linux backend needs GTK 3 and
    libappindicator with a GTK main loop GPUI doesn't run; its `ksni` route
    turns on `zbus/tokio` for the one zbus the app shares with `ashpd` and
    the portals, the conflict `apps/videorc/Cargo.toml` already avoids; and
    it brings `muda` and its own backends to macOS and Windows, which need
    none of it.
  - On Windows and Linux, closing the last window still quits. A
    tray that keeps Videorc running is a lifetime change, decided with
    those ports.
- **D7. The setting defaults on.** `showMenuBarItem` in the `videorc.settings`
  doc; missing or anything but `false` reads as on. Settings → General shows
  "Show Videorc in the menu bar" · "Record, hide your screen, mute your
  microphone and more from the menu bar, even when Videorc's window is
  closed." (D10's words) on macOS only (`None`
  elsewhere, as the SRT switch does). Turning it off removes the item at
  once; on adds it back. The ⌘-drag position is remembered
  (`setAutosaveName`). AppKit deletes that position
  (`NSStatusItem Preferred Position videorc.menu-bar-item`) on
  `removeStatusItem:` and again when the item is released (probed on macOS
  26, 2026-12-14), so the switch writes the value back once the item is gone,
  and quitting never removes the item: the process ending takes it away and
  leaves the position alone (probed: a release inside `exit()`, where the
  item's thread-local holder is dropped, keeps it). `smoke:status-item`
  S3 proves the switch keeps it and S8 that Quit does.
- **D8. Our target, our selector.** Every menu item has an explicit target
  (a `define_class!` object) and Videorc's own selector, with the command in
  the item's tag. Never a nil target or GPUI's `handleGPUIMenuItem:`, which
  routes by tag into the App menu. The AppKit callback only sends on a
  channel; the GPUI side drains it, as `app/contrast.rs` does.
- **D9. Push only what changed.** The status line's clock ticks once a second
  only while the state pulses; the model is rebuilt from `studio.watch()`,
  the room and Go Live's pending state, and AppKit is touched only when the
  model differs. The menu's items are rebuilt only when their shape changes,
  and never while the menu is open (D11).
- **D10. The owner's seven quick actions (W62, 2026-12-22).** Open Notes,
  Open Comments, Hide screen, Mute microphone, Save clip, Switch scene and
  Show last recording. Not picked: a sound warning, viewer and comment
  counts, the teleprompter.
  - **One order in every state:** the status and the first action; Hide
    screen, Mute microphone, Save clip, Switch scene; Open Videorc, Open
    Notes, Open Stream Manager, Show last recording; Quit. Stopping, hiding
    and muting come first because they are the urgent ones while live, and
    an order that never changes is learned by hand.
  - **Left out or dimmed, one rule:** nothing it could be about (no
    microphone chosen, Clips off, fewer than two scenes, no recording yet)
    leaves the entry out. Something there that can't run now dims it, with
    the reason on the line under it. Reconnecting is said once, by the status
    line.
  - **Words are the app's:** "Open Comments" is "Open Stream Manager", the
    window's one name; "Switch scene" is the watchdog's fix; the reasons are
    Hide screen's refusal and the Library's "Saving MP4…" and "The local
    recording file is missing."
  - **Every action names what it does, never a toggle:** Hide and Show, Mute
    and Unmute are separate commands, so a click never does the opposite of
    what was read. Hide screen goes through `press_screen_privacy` and never
    asks. Show screen is one deliberate click, as the Studio's button is, and
    only ends the hide its menu opened on (`OpenedMenu::hidden_since`, checked
    with the backend as the press's turn comes, `ShowGeneration`): a hide made
    since, by a password manager for one, stays.
  - **Save clip** is `mark_clip` with the shortcut's 30 seconds and the
    shortcut's notices. It needs the ring on (or an open room, whose clips
    are the cloud's): while recording with Clips off the shortcut only marks
    the recording, so the menu offers nothing.
  - **Switch scene** lists every scene; a long list scrolls, as any menu
    does. A click on the ticked one does nothing, so unsaved changes stay.
  - **Open Notes and Open Stream Manager** use each window's own `show`, so
    whatever keeps Notes out of a capture while it opens applies here too.
    The app then comes forward with its key window only, once that window is
    on screen, so the main window stays where it is.
  - **Show last recording** takes the newest finished recording made here
    (not an import, a copy, a clean cut, or a Screen or Camera file beside a
    Combined one) as the click lands. It is read when the connection comes
    up, a session ends, an MP4 starts or finishes saving, and as the menu
    opens. No timer.
- **D11. An open menu holds still.** `StatusItemModel::held_open`: while the
  menu is open its rows keep their places and what they do. A row that can't
  run any more goes dim, a new one waits for the close, a line whose reason
  is gone goes blank. The status line and the first action still follow the
  Studio in place, under D4's rules. AppKit sends `menuDidClose:` before the
  picked row's action, so the waiting model is applied on a later turn of the
  main queue, or as the menu opens again (`settle`).

## Slices

| Slice | What                                                                                                                                                                                                       | Done when                                                                                                                                                                                                                                                                                                                                                                                   |
| ----- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| S1    | Core: `desktop/status_item.rs` (`StatusItemModel`, icon, entries, commands, copy), `StopOrigin::MenuBar`, `START_RECORDING_COMMAND` shared with ⌘K, `show_menu_bar_item()` and `GeneralView.menu_bar_item` | Unit tests: idle, blocked idle with its reason, Starting, Recording with clock, Stopping, Force stop, On air with End livestream and "Your recording stops too.", Cancel livestream, Clips-only reads idle, disconnected disables Start, the room's cloud recording, icon and name per state, the entry shape; `stop_decision` for MenuBar; the setting's default; the row hidden off macOS |
| S2    | macOS glue: `platform/macos/status_item.rs` (install, update, remove, read-back, activate) and the `platform/mod.rs` facade                                                                                | Builds and clippy clean on macOS; the facade is a no-op that answers "not installed" elsewhere                                                                                                                                                                                                                                                                                              |
| S3    | App: `app/status_item.rs` follows the Studio, the room, Go Live and the setting, maps commands to Studio calls, leaves the item to the process exit on quit; the Settings row                              | App unit tests for the command mapping (`call_for`: the menu's Stop carries `StopOrigin::MenuBar`, which asks while live); the row saves through `save_studio`                                                                                                                                                                                                                              |
| S4    | Smoke: `status-item-state` and `status-item-activate` (debug only, never packaged), `scripts/smoke-status-item.mjs`, `pnpm smoke:status-item`                                                              | The smoke passes on macOS (below); the command-list tests stay green in debug and release                                                                                                                                                                                                                                                                                                   |
| S5    | Docs: this plan, the glossary, ui-copy, plan 260's two notes, AGENTS.md                                                                                                                                    | `pnpm format:check`                                                                                                                                                                                                                                                                                                                                                                         |

Follow-ups, each its own plan or slice set: the Windows item, the Linux
item (D6), and the open questions below.

## Verification

- `pnpm cargo:slot test -p videorc-app-core` and the GPUI app's tests;
  clippy with `-D warnings`; `cargo fmt --check --all`;
  `cargo test --release -p videorc-app-core --lib smoke::` for the
  debug-only commands.
- `pnpm smoke:status-item` (macOS, dev app, isolated profile, owned PIDs
  only): the setting off removes the item and on brings it back; idle reads
  "Start recording" with the idle icon; activating it records and the item
  reads "Stop recording" with the recording icon and the status bar's
  words; activating again stops; a disabled item refuses; on a seeded live
  session End livestream asks first and never ends the livestream silently;
  a seeded ⌘-drag position survives the switch and Quit, and the owner's own
  value is put back once the app has exited (and on Ctrl-C). It never goes
  live.
- By eye on the packaged, signed app: the icon in a light and a dark menu
  bar, VoiceOver reading "Videorc, Recording", the ⌘-drag position kept
  across a relaunch.
- `pnpm format:check`, `pnpm lint`, `pnpm test:scripts`.

## Open questions

- **Hide the item from the user's own screen capture?** The red icon shows
  in a recording or stream of the screen. Videorc's ScreenCaptureKit
  filter could leave the status item's window out, as it does Notes
  (`app/hide.rs`). Default built: it shows, like any app's menu bar item.
- **The on-air glyph.** (Since 2026-12-23: the logo with red waves, D5.)
  `dot.radiowaves.left.and.right` tells On air from
  Recording at a glance; the same red dot would be quieter. Default built:
  its own glyph.
- **A clock beside the icon.** The status line in the menu has the clock;
  a title next to the icon ("2:05") would tick in the menu bar every second.
  Default built: no title, the icon only. A later switch if the owner wants
  it.
