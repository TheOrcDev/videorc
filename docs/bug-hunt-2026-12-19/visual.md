# GPUI Visual Bug Hunt Report (Lane: `visual`)

- **Base commit**: `origin/main` @ `578f12c3a` (`v0.39.8`)
- **Worktree**: `/home/orcdev/projects/videorc-hunt-visual`
- **Scope**: Popovers, Selects, dropdowns, menus, tooltips, toasts, dialogs, sheets, focus/Escape/keyboard navigation, overflow/scrolling, clipping, light/dark tokens, and small windows across `crates/videorc-kit` and `apps/videorc`.
- **Summary**: **7 P1**, **5 P2**, **1 P3** (13 findings total, all **CONFIRMED** end-to-end from source). Grouped below into 7 PR-sized bundles by the files a fixer would touch.

---

## Group 1 — `Dialog` backdrop dismissal, Enter-on-button cancellation, and narrow-window clipping

**Files a fixer touches**:
- `crates/videorc-kit/src/dialog.rs`
- `crates/videorc-kit/src/button.rs` (if handling `Confirm` on focused buttons inside dialogs)
- `crates/videorc-kit/src/lib.rs` (only if adjusting keybindings)

### 1. Clicking the dimmed backdrop never dismisses any standard (`layer(0)`) dialog, including Command Palette (`⌘K`)
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Press `⌘K` (Command Palette — which has no close `×` button) or open any standard dialog (Go Live, Schedule livestream, Recording Player, What's New, Rename, Confirm, OBS Import, Connect Agent, etc.).
  2. Click anywhere on the dimmed backdrop scrim outside the dialog card (below the 40 px toolbar band).
  3. Nothing happens; the dialog stays stuck open. Only `layer(1)` stacked confirmation dialogs dismiss on backdrop click.
- **Cause**:
  - `crates/videorc-kit/src/dialog.rs:84` initializes `layer: 0` for every dialog unless `.layer(1)` is explicitly called.
  - `crates/videorc-kit/src/dialog.rs:302` computes `let topmost = self.layer > 0;`, which is **`false`** for every `layer == 0` dialog, and passes `.layer(self.layer, topmost)` at `dialog.rs:306`.
  - In `gpui_base::Dialog::render` (`gpui-base-0.11.0/src/dialog.rs:522`), `let overlay_closable = self.overlay_closable && self.topmost;` evaluates to `false`, so the backdrop click branch at `gpui-base-0.11.0/src/dialog.rs:605-607` never fires.
- **Electron behaviour**: `apps/desktop/src/renderer/src/components/ui/dialog.tsx:69-100` uses `@base-ui/react/dialog`, where clicking the backdrop always dismisses the topmost open dialog (including `⌘K` Command Palette).
- **Suggested fix**: Track the highest open dialog layer per window (or expose `.topmost(bool)` defaulting to `true` and set it `false` only while a higher-layer dialog is open) so `layer == 0` dialogs pass `topmost = true`. Ensure upper-layer backdrops `.occlude()` pointer events so clicking outside a `layer(1)` stacked dialog does not also dismiss the `layer(0)` dialog beneath it.

### 2. Pressing `Enter` on any focused button inside non-field dialogs (and secondary buttons inside field dialogs) silently cancels and closes the dialog instead of activating the button
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Trigger any confirmation or action dialog without `submit_on_enter` on its buttons — e.g., click Stop while live (`End livestream`), trigger a Delete/Disconnect confirm (`ConfirmDialog`), open `Go Live`, open `Recording Player`, or open `Schedule livestream` and Tab to `Choose thumbnail`.
  2. Press `Tab` until the target button (e.g. **"End livestream"**, **"Delete"**, **"Go live"**, **"Open in default player"**, **"Choose thumbnail"**) has focus.
  3. Press `Enter`.
  4. The dialog immediately closes without running the button's action — e.g. pressing `Enter` on **"End livestream"** cancels stopping the stream (`end_livestream.rs:201`), pressing `Enter` on **"Delete"** drops the confirmation without deleting (`confirm.rs:117`), pressing `Enter` on **"Go live"** cancels Go Live (`go_live/mod.rs:1432`), and pressing `Enter` on **"Choose thumbnail"** discards the Schedule Stream form.
- **Cause**:
  - `gpui_base::dialog::init` (`gpui-base-0.11.0/src/dialog.rs:92`) binds `"enter"` to `Confirm` in `"Dialog"` context, and `gpui_base::Dialog::render` (`gpui-base-0.11.0/src/dialog.rs:565-580`) handles `Confirm` on **key-down** by calling `on_ok` (default `|_, _, _| true`) and immediately closing `DialogHandle` with `DialogChangeReason::Confirm`.
  - `crates/videorc-kit/src/dialog.rs:303` never overrides `.on_ok(...)`.
  - `gpui_base::Button` fires its keyboard click on **key-up**, so by key-up the dialog is already closed and unmounted (this exact mechanism is proven in `apps/videorc/src/screens/dialogs/mod.rs:51-57, 591-602`, which only guarded dialogs containing `Input::new` / `InputGroup::new` via `submit_on_enter`, leaving all non-field dialogs and secondary buttons broken).
- **Electron behaviour**: Radix / Base UI Dialog never auto-closes on `Enter`; pressing `Enter` on any focused button activates that button's `onClick`.
- **Suggested fix**: Pass `.on_ok(|_, _, _| false)` on `gpui_base::Dialog` in `crates/videorc-kit/src/dialog.rs:303` so unhandled `Confirm` never closes a dialog, and handle `gpui_base::actions::Confirm` inside `crates/videorc-kit/src/button.rs` (or let `Button` activate on `Confirm` when focused and stop propagation) so `Enter` runs the focused button once while `submit_on_enter` keeps working for single-line text fields.

### 3. `Dialog` uses a fixed pixel width with no viewport clamp — clips close (`×`) and action buttons off-screen in narrow Stream Manager windows (`320–447 px`)
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Open Stream Manager and resize it toward its minimum width (`MIN_WIDTH = 320.0`, `apps/videorc/src/screens/stream_manager/layout.rs:19`).
  2. Click a chatter's name to open the narrow Person Card dialog (`DialogSize::Sm` = 384 px, `apps/videorc/src/screens/stream_manager/person_card.rs:1034`), click **"Forget"** (`DialogSize::Md` = 448 px, `person_card.rs:1108`), or trigger Sidekick listening/posting consent (`DialogSize::Md` = 448 px, `apps/videorc/src/screens/stream_manager/sidekick.rs:845, 865`).
  3. Because the dialog is centered (`gpui-base-0.11.0/src/dialog.rs:544`), a 384 px or 448 px card in a 320 px window overflows 32–64 px past **both** the left and right edges, clipping off the close (`×`) button (`right(px(12.0))`, `dialog.rs:256`) and the right-aligned primary/destructive footer button (**"Forget"**, **"Allow"**).
- **Cause**: `crates/videorc-kit/src/dialog.rs:292` sets a fixed `.w(px(self.size.width()))` with no viewport width clamp (unlike height at `dialog.rs:213`, which clamps `max_height = f32::from(window.viewport_size().height) - 32.0`).
- **Electron behaviour**: `apps/desktop/src/renderer/src/components/ui/dialog.tsx:41` sets `w-full max-w-[calc(100%-2rem)] sm:max-w-sm/md/xl/3xl`, always capping width to `viewport.width - 32px`.
- **Suggested fix**: Clamp the dialog surface width in `crates/videorc-kit/src/dialog.rs:292` to `self.size.width().min((f32::from(window.viewport_size().width) - 32.0).max(200.0))`.

---

## Group 2 — `Toaster` z-order behind dialogs, narrow-window clipping, and non-focusable cancel/close buttons

**Files a fixer touches**:
- `crates/videorc-kit/src/toast.rs`
- `apps/videorc/src/app/shell.rs`
- `apps/videorc/src/screens/stream_manager/window.rs`

### 4. Toasts render behind every open `Dialog` and its scrim — dimmed and completely unclickable while a dialog is open
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Open any `Dialog` (e.g., Go Live, Schedule livestream, OBS Import, Connect Agent, Recording Player, ConfirmDialog).
  2. Trigger any toast while the dialog is open (e.g., an error toast with **Retry** / **Copy**, a background recording/stream alert, or a copy confirmation).
  3. The toast paints underneath the dialog's dark scrim (`SCRIM`) and behind the dialog card. Clicking the toast's action button, cancel button, or dismiss (`×`) button does nothing because the dialog's full-viewport backdrop intercepts all pointer events.
- **Cause**:
  - `Toaster::render` (`crates/videorc-kit/src/toast.rs:532-546`) renders `ToastStack` as a plain non-deferred `.absolute()` element inside the root view (`apps/videorc/src/app/shell.rs:3471-3478`, `apps/videorc/src/screens/stream_manager/window.rs:1731`).
  - `gpui_base::Dialog::render` (`gpui-base-0.11.0/src/dialog.rs:531, 622`) renders its full-viewport backdrop (`on_any_mouse_down` -> `cx.stop_propagation()`) and popup inside `deferred(...).with_priority(10 + self.layer)`.
  - In GPUI, every `deferred(...)` subtree paints and hit-tests above all non-deferred elements regardless of child order in the root view. (`shell.rs:3467-3476` added `.aria_exposed_behind_modal()` so screen readers could announce toasts fired inside dialogs, confirming toasts are expected while dialogs are open, yet visually and for pointer input they remain trapped behind the dialog; Stream Manager's mount at `stream_manager/window.rs:1731` also omits `.aria_exposed_behind_modal()`.)
- **Electron behaviour**: Sonner (`apps/desktop/src/renderer/src/components/ui/sonner.tsx`) renders at `z-index: 999999999` above Dialog's `z-50` and stays fully legible and clickable over open dialogs.
- **Suggested fix**: Wrap `Toaster`'s rendered `ToastStack` in `gpui::deferred(gpui::anchored().position(point(px(0.), px(0.))).child(...)).with_priority(gpui_base::POPUP_PRIORITY + 10)` using a non-occluding viewport box (with each toast card keeping `.occlude()`), and add `.aria_exposed_behind_modal()` to Stream Manager's toast mount in `stream_manager/window.rs:1731`.

### 5. Toasts overflow off the left edge in narrow Stream Manager windows (`320–378 px`), and toast cancel/close buttons are unreachable by keyboard
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. Resize Stream Manager below `379 px` (down to `MIN_WIDTH = 320 px`, `apps/videorc/src/screens/stream_manager/layout.rs:19`).
  2. Trigger any toast (e.g., copy a chat message, Sidekick toast, moderation error). The toast's left side overflows `52–59 px` past the left edge of the window, clipping off the dismiss (`×`) button (`left(px(-7.0))`), status icon, and leading text.
  3. Additionally, tabbing into any toast skips both the cancel chip (e.g. **Copy** beside **Retry**) and the dismiss (`×`) button because neither is focusable.
- **Cause**:
  - `crates/videorc-kit/src/toast.rs:542-545` hardcodes `.w(px(356.0)).absolute().right(px(16.0))` (total `372 px`, plus `7 px` left overhang for `toast_close` at `toast.rs:365-366` = `379 px`), with no viewport width clamp.
  - `toast_cancel_chip` (`toast.rs:305-335`) and `toast_close` (`toast.rs:338-380`) are plain `div().role(Role::Button).on_click(...)` without `gpui_base::Button` or `.track_focus(...)` — unlike sibling `toast_action_chip` (`toast.rs:258-302`), which uses `gpui_base::Button` with `.focus_visible(...)` and `.capture_any_mouse_down(...)`.
- **Suggested fix**: Clamp toast stack width to `(f32::from(window.viewport_size().width) - 32.0).clamp(200.0, 356.0)` in `crates/videorc-kit/src/toast.rs:542`, and build `toast_cancel_chip` and `toast_close` on `gpui_base::Button` with `.focus_visible(...)` like `toast_action_chip`.

---

## Group 3 — `Select` searchable arrow keys, keyboard focus loss, scroll-into-view, and width clamping

**Files a fixer touches**:
- `crates/videorc-kit/src/select.rs`

### 6. Up/Down arrow keys do nothing in every searchable `Select`, and opening by keyboard steals focus out of the search input
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Open a searchable `Select` — e.g., **Sources → Screen / Window** (`apps/videorc/src/screens/sources/mod.rs:485`) or **Resolve scene sources → Screen** (`apps/videorc/src/screens/scene/dialogs/resolve.rs:329`).
  2. If opened with a click, type to filter and press `Down` or `Up` to select another matching window/screen: the highlight never moves.
  3. If opened with the keyboard (`Enter`, `Space`, `Down`, or `Up`), start typing to filter: no characters enter the search box because focus was stolen off the search input.
- **Cause**:
  1. When opened by click, `crates/videorc-kit/src/select.rs:464-465` focuses `search` (`InputState`, key context `"Input"`). In `gpui-base-0.11.0/src/input/base/state.rs:216-217`, `"up"` and `"down"` bind to `MoveUp`/`MoveDown` in `"Input"`. In `gpui-base-0.11.0/src/input/base/movement.rs:247-249`, `move_vertical` returns early when `self.is_single_line()` **without calling `cx.propagate()`**, swallowing the keystroke so `SelectUp`/`SelectDown` on `select-content` (`crates/videorc-kit/src/select.rs:909-910`) never runs. (Compare `apps/videorc/src/screens/command_palette/mod.rs:1637`, which uses `.capture_key_down(...)` specifically to avoid this.)
  2. When opened by keyboard, `crates/videorc-kit/src/select.rs:631-632` focuses `search` inside `on_open_change`, and immediately afterward `gpui-base-0.11.0/src/select.rs:288, 309, 336` unconditionally calls `content_focus_handle.focus(window, cx)`, overwriting focus back onto `content_focus`.
- **Electron behaviour**: Opening a searchable device picker (pointer or keyboard) focuses the search input, and `Up`/`Down` arrows step through the filtered options immediately.
- **Suggested fix**: Add `.capture_key_down(...)` on `select-content` (`crates/videorc-kit/src/select.rs:886`) for plain `"up"`/`"down"` (skipping active IME composition, as `command_palette/mod.rs:1637-1655` does), and defer `search.focus(window, cx)` via `window.defer(...)` in `on_open_change` (`select.rs:631-632`) so it runs after `gpui_base::Select`'s synchronous `content_focus_handle.focus`.

### 7. Pressing `Enter` or `Space` to pick an option in any `Select` drops keyboard focus into the unmounted popup
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. Tab to any `Select` (e.g., Go Live privacy/category, Schedule Stream account/audience, Output preset, Sources camera/mic).
  2. Press `Enter` or `Down` to open, then `Enter` (or `Space` on a non-searchable Select) to choose an option.
  3. The option is selected and the list closes, but focus does not return to the trigger; pressing `Tab`, `Arrow`, or `Escape` stops responding until you click somewhere with the mouse.
- **Cause**:
  - `crates/videorc-kit/src/select.rs:639-648` handles `on_confirm` by calling `choose(absolute, window, cx)`.
  - `choose` (`select.rs:486-488`) sets `open = false` and calls `trigger_focus.focus(window, cx)` synchronously.
  - Immediately after `on_confirm` returns, `gpui-base-0.11.0/src/select.rs:336-338` unconditionally executes `if let Some(handle) = content_focus_handle.as_ref() { handle.focus(window, cx); }`, moving focus right back off `trigger_focus` onto `content_focus`, which unmounts as soon as the 100 ms exit fade completes.
- **Suggested fix**: Defer `trigger_focus.focus(window, cx)` with `window.defer(cx, move |window, cx| trigger_focus.focus(window, cx))` inside `choose` (`crates/videorc-kit/src/select.rs:488`).

### 8. Keyboard navigation in long `Select` lists never scrolls the highlighted row into view, long option labels stretch off-screen, and the search input scrolls out of view
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. Open any long `Select` (e.g., X live categories in Go Live/Destinations with 40+ items, Twitch Language, Caption Language, or Sources Window list) and press `Down` past the visible ~10 rows (`max_h(px(320.0))`). The highlight moves into off-screen rows without scrolling the list, so you cannot see which option `Enter` will pick.
  2. Open a non-inline `Select` containing a long option label (e.g., a browser window title in **Sources → Screen / Window**, `apps/videorc/src/screens/sources/mod.rs:501`). The popup expands wider than the window and clips the right edge (and selected checkmark) off-screen.
  3. Scroll a searchable `Select` downward: the search input scrolls off the top with the option rows.
- **Cause**:
  - `crates/videorc-kit/src/select.rs:877-884` renders `select-scroll` with `.overflow_y_scroll()` and no `ScrollHandle` / `.track_scroll(...)`, and `step` (`select.rs:830-857`) never scrolls the highlighted row into view (compare `CommandList` in `crates/videorc-kit/src/command.rs:374`).
  - `crates/videorc-kit/src/select.rs:895-902` sets `.min_w(...)` on non-inline selects with no `.max_w(...)` clamped to viewport width, no `.min_w(0).truncate()` on plain option labels (`select.rs:768, 809`), and hardcodes `.max_h(px(320.0))` without clamping to `viewport.height - 16.0` (compare sibling `dropdown_menu.rs:888`).
  - `crates/videorc-kit/src/select.rs:704-725` pushes the search input into `rows` inside `select-scroll` instead of pinning it above `select-scroll`.
- **Suggested fix**: Store a `ScrollHandle` on `SelectOpen`, track it on `select-scroll`, and call `scroll_to_item` on arrow navigation; pin the search field above `select-scroll`; clamp `max_w` to `(viewport.width - 16.0).max(144.0)` (truncating plain option labels) and `max_h` to `320.0_f32.min((viewport.height - 16.0).max(120.0))`.

---

## Group 4 — `Popover` viewport clamping & scrolling + Twitch/Kick Category picker, Scene "Add app…", and Notifications overflow

**Files a fixer touches**:
- `crates/videorc-kit/src/popover.rs`
- `apps/videorc/src/screens/destinations/category.rs`
- `apps/videorc/src/screens/scene/hide_screen.rs`
- `apps/videorc/src/screens/notifications/render.rs` (if not fixed centrally by `Popover` `max_w`)

### 9. Twitch/Kick Category picker and Scene "Add app…" popovers have no height cap or scroll (overflowing off-window), "Add app…" overflows 24 px past its right border, and Notifications clips 68 px off narrow Stream Manager
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. **Destinations → Twitch or Kick → Category** (`apps/videorc/src/screens/destinations/category.rs:142-235`): Open the category popover and type a 2-letter query (e.g., `"ga"`, `"ju"`, `"ch"`) that returns 20+ results. The popover grows past the bottom of the window with no scrollbar; lower categories and the **"Clear category"** button at the bottom cannot be reached.
  2. **Scene → Hide screen → Add app…** (`apps/videorc/src/screens/scene/hide_screen.rs:149-265`): Click **Add app…**. The inner body (`w(288.)`) overflows 24 px past the right edge of the popover's glass border on every open, and with 15+ open apps the unscrollable `GroupedList` overflows off-screen.
  3. **Stream Manager (320–395 px wide) → Notification Bell** (`apps/videorc/src/screens/notifications/render.rs:293-297`): Click the bell. The 380 px popover overflows up to 68 px past the right edge of a 320 px window, clipping **"Clear all"** and every notification's dismiss (`×`) button.
- **Cause**:
  - Sibling regression from `#3230`: `crates/videorc-kit/src/popover.rs:174-184` builds `floating(popup_glass(t), progress, ...)` with fixed `.w(px(width))`, **no `.flex().flex_col()`**, **no viewport `max_w` clamp**, and **no viewport `max_h` clamp** (unlike `dropdown_menu.rs:888, 970-972` and `dialog.rs:213, 293-295`).
  - `apps/videorc/src/screens/destinations/category.rs:173-233` pushes every result `Button` straight into a plain `div().flex().flex_col()` with no `max_h` and no `overflow_y_scroll()`.
  - `apps/videorc/src/screens/scene/hide_screen.rs:149` uses default `Popover` (`width = 288.0`, `flush = false` -> `p(px(12.0))`, giving `264 px` inner width), while `hide_screen.rs:255` sets `.w(px(288.))` on its child (24 px overflow) and renders `GroupedList` with no `max_h` or `overflow_y_scroll()`.
  - `apps/videorc/src/screens/notifications/render.rs:297` hardcodes `.width(380.)`, exceeding Stream Manager's `MIN_WIDTH = 320.0`.
- **Electron behaviour**: `category-combobox.tsx:125-150` and `hide-screen-section.tsx:196-241` both used flush popovers (`p-0`) wrapping a scrollable `<CommandList>` (`max-h-72 overflow-y-auto`), with `truncate` on long category names.
- **Suggested fix**: In `crates/videorc-kit/src/popover.rs:174-184`, add `.flex().flex_col()`, clamp width to `width.min((f32::from(window.viewport_size().width) - 16.0).max(200.0))`, and cap height to `(f32::from(window.viewport_size().height) - 16.0).max(120.0)` with scrolling inside `floating`'s content column. In `category.rs:173-233`, wrap the results list in a scrollable `max_h(px(240.)).overflow_y_scroll()` container with full-width truncating rows. In `hide_screen.rs:255`, replace `.w(px(288.))` with `.w_full()` and wrap `list` in a `max_h(px(240.)).overflow_y_scroll()` box.

---

## Group 5 — `DropdownMenu` submenu overlap, bottom-bar menu placement, overflow, and arrow scroll-into-view

**Files a fixer touches**:
- `crates/videorc-kit/src/dropdown_menu.rs`
- `apps/videorc/src/screens/stream_manager/status.rs`
- `apps/videorc/src/app/account_menu.rs`

### 10. Submenus in Stream Manager's narrow `⋯` menu open on top of the parent menu, bottom-bar menus cover their own triggers, and long menu items lack viewport clamping / arrow scroll-into-view
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. Resize Stream Manager below `640 px` (so `narrow_more_menu` appears at the bottom-right of the status bar, `apps/videorc/src/screens/stream_manager/status.rs:284-357`).
  2. Click `⋯` (`more-actions-menu`): the menu opens downward off the bottom edge and clamps upward **over the status bar and its own `⋯` trigger** (same for `highlight-position-menu` at `status.rs:252` and the sidebar footer's `account-menu` at `apps/videorc/src/app/account_menu.rs:276`).
  3. Hover **"Highlight position"** or **"Show or hide stats"** (`status.rs:335, 349`): the submenu tries to open to the right (`Anchor::LeftCenter`), hits the right edge of the narrow window, and clamps left **directly on top of the parent menu**, blocking the parent items.
  4. In any fixed-width menu (`account_menu.rs:155` `224 px`, `activity.rs:538` `208 px`) or narrow Stream Manager menu (`chat-send-to` at `chat.rs:2862`), long item labels overflow without truncating; and in menus taller than the viewport, `Up`/`Down`/`End` arrows move focus off-screen without scrolling.
- **Cause**:
  - `crates/videorc-kit/src/dropdown_menu.rs:848-850` (submenus) and `dropdown_menu.rs:1040-1044` (root menu) use `gpui_base::Popover` -> `gpui_base::Popup` (`gpui-base-0.11.0/src/popup.rs:206`), which uses **`Positioner::corner`** — it never flips to the opposite side, only clamps into the viewport (`gpui-base-0.11.0/src/positioner.rs:32-38`). Compare sibling `Select` (`crates/videorc-kit/src/select.rs:864`), which uses flipping `Positioner::side`.
  - `row()` (`dropdown_menu.rs:543`) sets `.whitespace_nowrap()` with no `.min_w(0).truncate()` on item labels, `menu_panel` (`dropdown_menu.rs:967-974`) has no viewport `max_w` clamp, and `menu-scroll` (`dropdown_menu.rs:958-965`) has no `ScrollHandle` for keyboard scroll-into-view.
- **Suggested fix**: Use flipping `Positioner::side` for `DropdownMenu` (`Placement::Bottom` flipping to `Top` for bottom-bar triggers) and submenus (`Placement::Right` flipping to `Left` when near the right edge), clamp `max_w` to `(viewport.width - 16.0).max(128.0)` with `min_w(0).truncate()` on item labels, and attach a `ScrollHandle` to `menu-scroll` so arrow keys scroll the focused item into view.

---

## Group 6 — Stream Manager chat composer completions (`/`, `@`, `!`)

**Files a fixer touches**:
- `apps/videorc/src/screens/stream_manager/chat.rs`

### 11. Chat composer completions: Up/Down arrow keys do nothing, scrolling snaps back to the top on every redraw, and the in-flow list crushes the chat feed in compact windows
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. In Stream Manager's chat composer, type `/`, `@`, or `!` to open the completions list.
  2. Press `Down` or `Up` to highlight another command, scene, sound, banner, or viewer: nothing moves (stuck on item 0).
  3. Scroll a long completions list with the mouse wheel; as soon as a new chat message arrives, you hover, or you type, the scroll jumps back to the top.
  4. On a compact Stream Manager window (`MIN_HEIGHT = 360 px`, `layout.rs:20`, or up to ~500 px tall), typing `/` or `@` expands `#chat-composer` in-flow up to ~450 px, collapsing the chat message list to `0 px` and pushing the lower completion items off the bottom of the window.
- **Cause**:
  1. `apps/videorc/src/screens/stream_manager/chat.rs:3400-3422` listens for `"up"`/`"down"` in bubble-phase `.on_key_down(...)` wrapping `Input::new("chat-draft", &self.draft)`. `Input` binds `"up"`/`"down"` to `MoveUp`/`MoveDown` (`gpui-base-0.11.0/src/input/base/state.rs:216-217`), and `InputBaseState::move_vertical` returns early on single-line inputs **without calling `cx.propagate()`** (`gpui-base-0.11.0/src/input/base/movement.rs:247-249`), so `"up"` and `"down"` never reach `chat.rs:3407-3420`.
  2. `apps/videorc/src/screens/stream_manager/chat.rs:3036` allocates a fresh `let completion_scroll = ScrollHandle::new();` inside `Render::render` on every redraw and passes it to `CommandList` at `chat.rs:3468`, discarding the scroll offset on every frame.
  3. `chat.rs:3350-3490` mounts `CommandList` (`max_h(px(384.))`, `command.rs:371`) in-flow inside `.flex_none()` `#chat-composer` instead of floating above the composer.
- **Electron behaviour**: Completions float above the composer with working `Up`/`Down` arrow selection and stable scrolling without collapsing the chat list.
- **Suggested fix**: Change `chat.rs:3400` to `.capture_key_down(...)` (skipping IME composition, matching `command_palette/mod.rs:1637`), store `completion_scroll: ScrollHandle` on `ChatPane` (calling `scroll_to_item` on arrow moves), and float the completions panel above the composer with `deferred` + `Positioner::side` (`Placement::Top`) on `popup_glass(t)` with height clamped to available space.

---

## Group 7 — Stream Manager wide Person Card popover (`person_card.rs`) and `HoverCard` (`hover_card.rs`)

**Files a fixer touches**:
- `apps/videorc/src/screens/stream_manager/person_card.rs`
- `crates/videorc-kit/src/hover_card.rs`

### 12. Wide Stream Manager Person Card ignores Escape, leaks hover/scroll/right-click to chat rows behind it, and clips vertically on short windows
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. In Stream Manager at medium/wide width (`>= 640 px`), click a chatter's name to open the Person Card popover.
  2. Press `Escape`: nothing happens (the card stays open).
  3. Move the pointer over the Person Card or right-click anywhere on it: chat rows underneath still highlight/reveal hover controls, scrolling leaks to the chat feed, and right-clicking opens a chat row's `ContextMenu` (priority `100`) right on top of the Person Card (priority `1`).
  4. On a Stream Manager window shorter than `536 px` (down to `MIN_HEIGHT = 360 px`), a Person Card with memories/notes clips its bottom action bar (**Wave**, **Same person as…**, **Mark as bot**, **Forget**) off the bottom edge of the window.
- **Cause**: `apps/videorc/src/screens/stream_manager/person_card.rs:1042-1105` hand-rolls `gpui::deferred(gpui::anchored()...).with_priority(1)` with:
  - No `track_focus` and no `"escape"` key handler.
  - No `.occlude()` on either `person-card-backdrop` (`line 1046`) or `person-card-popover` (`line 1059`), and only `MouseButton::Left` on `on_mouse_down`.
  - Fixed `.pt(px(56.))` + `.max_h(px(480.))` (`lines 1051, 1061`, `536 px` total) not clamped to `window.viewport_size().height`.
- **Electron behaviour**: `apps/desktop/src/renderer/src/components/stream-manager/person-card-host.tsx:121-137` uses Base UI `<Popover>` with Escape dismissal, pointer occlusion, and `max-h-[calc(var(--available-height)-0.75rem)]`.
- **Suggested fix**: Add `.occlude()` on `person-card-backdrop` and `person-card-popover`, add a `FocusHandle` + `"escape"` handler (restoring focus on close), clamp `max_h` to `(f32::from(viewport.height) - 72.0).max(160.0)`, and use `popup_glass(t)` / `t.glass_float` instead of `t.popover`.

### 13. `HoverCard` hardcodes `.mt(px(4.0))` regardless of anchor and has no viewport `max_w` clamp
- **Severity**: P3
- **Status**: CONFIRMED
- **User path**:
  1. In Stream Manager's bottom status bar, hover a chat provider status pill (`apps/videorc/src/screens/stream_manager/status.rs:476-479`, `.anchor(Anchor::BottomLeft)`): the card opens flush (`0 px` gap) touching the trigger instead of `4 px` above it, with `4 px` dead margin above its top edge.
  2. In a `320 px` narrow Stream Manager window, hover the session alert chip (`apps/videorc/src/screens/stream_manager/stats.rs:763-766`, `.width(320.0)`): with `WINDOW_MARGIN = 8 px` on the left, the `320 px` card clips `8 px` past the right edge of the window.
- **Cause**: `crates/videorc-kit/src/hover_card.rs:113-114` hardcodes `.mt(px(4.0))` and `.w(px(width))` without inspecting `self.anchor` or clamping width to `viewport.width - 16.0` (compare `Popover` using `.offset(px(6.0))` on `gpui_base::Popover`).
- **Suggested fix**: Apply the 4 px offset on the edge facing the trigger based on `self.anchor` (e.g., `.mb(px(4.0))` for `Bottom*`, `.mt(px(4.0))` for `Top*`), and clamp width to `width.min((f32::from(window.viewport_size().width) - 16.0).max(180.0))`.
