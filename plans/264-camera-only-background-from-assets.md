# Plan 264: A background from Images, behind the camera only

> **Executor instructions**: this is a plan with its first slice built in the
> same draft PR. Videorc is in a code freeze until 0.39 ships, so the PR stays
> a draft and does not merge before then. Work the remaining slices in order,
> one PR each (`AGENTS.md` batching rules apply).

## Status

- **Asked by** the owner on 2026-12-15: "When we put the background image in
  assets, we need an option to put it only on camera and not on screen
  recording. We have a feature request where a user wants to be like he is in
  the office, with the background in the corner or wherever his camera is,
  but the screen recording to stay without the background."
- **State:** C1 and C2 built in draft PR 3131 (branch
  `feat/camera-only-background-from-assets`); the owner gave it a freeze
  exception for the next beta on 2026-12-15. C3 not started.
- **Base:** `origin/main` `84c71cfab` (2026-12-15).
- **Route:** Orchestrator, then Implementation with UI/Product Design, fit 8,
  Claude Hub Opus.
- **Builds on** [plan 258](258-background-effects.md) (the camera's
  Background: one pick per camera, done on the device before anything is
  recorded or sent). This plan adds no new effect and no new protocol.

## What exists today

The feature the owner describes is mostly built, under another door:

- **The camera's Background** (plan 258) already has a "picture" pick:
  `CameraBackground { mode: Image, asset_id }`, one per camera, kept in every
  scene. The backend's camera effect stage (`camera_effect_stage.rs`, Metal on
  macOS) cuts the person out of the camera frame and draws the picture behind
  them, at the camera publish point. The screen capture and the rest of the
  canvas never go through it. The scene's own background
  (`effective_scene_background`) is a separate setting, so a camera picture
  never touches the screen.
- **How a user gets there today (GPUI, macOS):** Scene page, select the
  camera on the canvas, Background section, pick a picture tile or "Choose
  image…". Or Studio, Camera row, "Background · …" trigger, pick a picture in
  the popover.

## The gap

1. **The camera's picture list is the ten bundled pictures only.** Every GPUI
   picker builds it with `camera_background_view::bundled_images`, not from
   the Images library (`videorc.backgroundAssets`). A picture the user
   imported in Images (their office) never shows as a camera choice, and a
   renamed slot keeps its old name. Electron listed the library's ready
   slots (`useCameraBackgroundImages`); the GPUI code says so itself ("The
   app reads no background library yet").
2. **An imported picture is lost to the camera after a relaunch.** The
   backend resolves the camera's `assetId` through its managed background
   registry, which is in memory. The GPUI app re-registers only the bundled
   pictures at each backend start (`bundled_backgrounds.rs`); an import is
   registered once, at import. Electron re-registered every imported file at
   each start (`rehydrateManagedBackgrounds`). Without it the stage arms with
   no picture and shows the neutral cover: safe, but wrong.
3. **Images has no camera door.** The owner's words start from Images ("when
   we put the background image in assets"). A tile there only applies the
   picture to the whole scene.

## UX

- **Home stays where it is** (one home per control, design skill): the Scene
  page's camera Background section. Studio's Camera row popover and ⌘K stay
  mirrors.
- **Images gets a door, not a second home.** Each picture tile's ⋯ menu gains
  **"Use as camera background"**, first in the menu (a `KebabMenuItem`, with
  the camera icon). It sets the selected camera's Background to that picture,
  exactly as a tile in the Background section does
  (`background_for_choice` then `Studio::apply_camera_background`). The
  scene's background is untouched, so the screen recording stays clean.
  - Disabled, with its one reason (`disabled_reason`), when no camera is
    chosen ("Choose a camera first."), on Windows and Linux ("Background
    effects come to Windows in a later update." / Linux), while a talk-show
    room is open (plan 258's room line), offline, when the slot's file is
    missing or unsupported ("Replace this picture first."), or when the
    picture is already the camera's background ("This is your camera
    background.").
  - The tile that is the camera's background wears an **"On camera"** badge
    in its top-left corner, after "In use" when both are true, so the user
    sees which picture the camera uses without leaving Images. No toast: the
    design skill's rule for a camera background pick (the stage confirms it).
- **The camera pickers show the Images library**: the Background section's
  two tiles and "Choose image…", the Studio popover's three tiles and its
  "Choose…" dialog, and the Camera row's value label list the library's
  ready slots in slot order, under each
  slot's own name, with the user's imports. A fresh profile looks exactly as
  today (the ten slots start as the ten bundled pictures). An empty library
  shows the existing "No images yet. Add one in Images." with Open Images.
- **Words** (docs/ui-copy.md): "Use as camera background", "On camera",
  "This is your camera background.", "Replace this picture first.". "Camera background" matches the
  control's name ("Background") on the camera; no new glossary term.

## Data and protocol

No change. The pick is plan 258's `CameraBackground { mode: "image",
assetId }` in `settings.cameraBackgrounds[cameraId]`. An imported picture's
`assetId` is the managed file's stem (a UUID), a bundled one `builtin-bg-NN`;
both already pass `validate_asset_id`. The renderer injects the selected
camera's background into the layout at the output boundary, as today.

## Render path

- **macOS:** the draw is unchanged. `apply_camera_background_to_shared`
  resolves the asset through `resource_authority.resolve_managed_background`
  and hands the file to the Metal stage, which composites person over picture
  at the camera publish point. C1 makes sure an imported asset is registered
  there after every backend start: at each READY the app registers every
  supported file (`png`, `jpg`, `jpeg`, `webp`) whose stem is a valid asset id
  in `userData/background-assets` (thumbnails, `<id>.thumb.jpg`, are skipped
  by the id rule) first, then the bundled pictures and the live posters,
  even when the bundled folder is empty. A bundled id still wins over an
  import with the same stem (Electron's precedence). The backend still checks
  each path is a regular file inside the managed roots.
- **Launch order.** The camera can start, and arm its picture look, before
  the app has registered the picture, and the hardware can take a second or
  two to open after that. A picture look that arms with no file waits for
  its registration (`arm_camera_background`: the look is armed first, then
  `resource_authority.resolve_managed_background_or_wait` either returns the
  file, if it landed in between, or keeps a waiter that registration runs
  after its insert, under the same lock as the check). The waiter holds the
  camera's stage itself, not its slot, so it reaches the camera before
  `slot.active` exists, while the hardware opens, and after. It adopts the
  file only if that stage still has that picture with no file, in one lock
  (`adopt_registered_picture`), so a newer pick (Off, a blur, another
  picture) is never overwritten. A picture that never registers keeps at
  most 16 waiters. Imports going first at each READY only shortens the
  neutral moment.
- **Which pictures are offered.** A picture is a camera choice only when its
  own file is on disk (`picture_file`): the bundled file for a built-in, and
  for an import the managed copy named `<assetId>.<ext>` (a valid id, `png`,
  `jpg`, `jpeg` or `webp`), a regular file, never its thumbnail and never a
  symlink. That is exactly what the app
  registers, so a choice always resolves on the backend. Images' "Use as
  camera background" checks the same file, because a reloaded registry
  reads every filled slot as ready whether or not its file is still there.
- **Windows and Linux:** the stage is plan 258 S10 and S11 (ONNX Runtime;
  not built). The pick is listed and stored, disabled with the platform
  reason, exactly like the bundled pictures today. Nothing here changes when
  S10 and S11 land: they read the same pick.

## Privacy

All plan 258 invariants hold untouched, because the treatment rule
(`camera_background_treatment`) and the stage are not changed:

- Off is the only way to raw frames. A stopped, replaced or switched camera
  never leaks the room: the first frame after any change is the cover or
  processed.
- A mask that stalls past 100 ms holds the last composited frame up to
  500 ms, then shows the cover (the picture alone), never raw.
- A picture that does not resolve (deleted file, missing registration) arms
  the stage with the neutral cover, never raw.
- Removing a slot whose picture is a camera's background: Remove only
  empties the slot in `videorc.backgroundAssets`; the managed copy stays in
  `userData/background-assets`, so C1 registers it again at every start and
  the camera keeps showing it, across relaunches, while the picture is gone
  from Images and from every picker (the Camera row reads "Picture"). That
  is not a leak of the room, but the user can no longer see or undo the
  pick where they expect. **C2 (built in the same PR) closes it**: Remove
  and Replace image… on a picture a camera uses say so and set that camera
  to Off.

## Recordings and streams

The camera look is baked at the camera publish point, before the
compositor, so the recording, every stream leg, Clips, the Camera ISO file,
Videorc Camera and the Preview get the same pixels. The screen source is a
different source and never passes the stage.

## Slices

### C1: The library on the camera, the Images door (this PR)

- `camera_background_view::library_images(registry, bundled_dir,
  imported_dir)`: the ready slots' pictures in slot order, each slot's name,
  only when `picture_file` finds the picture's own file, one entry per
  asset.
- `app/bundled_backgrounds.rs`: the imported folder (set once at launch from
  the user data folder) and `camera_images(registry)`; every picker
  (`quick_settings.rs`, `scene/camera.rs`, `scene/editor.rs`) uses it instead
  of `bundled_images`. It registers imported pictures first at each READY
  (`pictures_to_register`).
- Backend: a camera that arms its picture before the picture is registered
  waits for it and takes it when it lands (`arm_camera_background`,
  `resolve_managed_background_or_wait`, `adopt_registered_picture`).
- Images: "Use as camera background" in each picture tile's ⋯, the "On
  camera" badge.
- **Done when:** unit tests pass (library order, names, missing files and
  empty slots dropped; import registration skips thumbnails, bad ids and
  unsupported files; the menu item's disabled reasons); both clippy shapes,
  `cargo fmt --check`, `pnpm lint` pass; a by-eye check on a seeded,
  devices-Off profile with the fixture camera shows an imported picture
  behind the fixture person and the screen untouched (window-only shots).

### C2: Removing a picture the camera uses (built in the same PR)

The owner asked for PR 3131 to ship in the next beta, so C2 is built in it.

- **Rule (Studio):** whenever a write to the Images library drops a picture
  from every slot (Remove, Replace image…, "Replace which background?", an
  OBS import into a full slot), every camera whose Background shows that
  picture turns Off, in the stored settings
  (`Inner::stage_library_change`, from `pictures_leaving_library` and
  `backgrounds_without_pictures`). The library and the cameras are staged
  in one `stage_writes` under one lock, so they are journaled, flushed and
  retried as one batch: a failed write or a quit can never land the slot
  change without the camera Off. The selected camera's commit carries it
  to the live stage only when its own Background changed; a camera that is
  not selected takes it when it renders. A picture another slot still
  holds stays in the library, so nothing changes for it. The file stays on disk and
  registers again at launch, but no camera names it any more, so a relaunch
  never brings the gone picture back. A rename or a style change drops
  nothing and writes nothing.
- **Warning (Images), no toast:** the camera line, "Your camera uses this
  picture as its background. Its background turns off, so viewers see the
  room behind you.", is said before anything happens:
  - Remove on a picture any camera shows always asks (even a slot that
    would otherwise remove at once), with the line after the usual
    description; for a built-in picture the description says the slot
    stays empty until restored, never that a file is deleted.
  - Every warning applies only when this slot is the last one holding the
    picture (`picture_leaving_with_slot`), the same rule the Studio uses.
  - Replace image… on such a picture asks first ("Replace {name}?", the
    line, Cancel and "Choose image…", the chrome primary since a replace
    destroys nothing), then opens the file picker.
  - "Replace which background?" adds the line when the slot picked holds
    such a picture.
  - The OBS import has no Images dialog; the rule still turns the camera
    Off there.
- **Privacy:** Off is what the user confirmed after reading that viewers
  will see the room; nothing turns a camera Off without that warning except
  the OBS import. While the picture is still registered (until the next
  launch) the stage keeps its picture until the Off commit lands, so there
  is no moment with a missing picture.
- **Tests:** app-core rules
  (`a_picture_leaving_the_library_turns_off_the_cameras_that_show_it`,
  `a_picture_leaves_with_its_slot_only_when_no_other_slot_holds_it`);
  Studio, through the settings store
  (`removing_or_replacing_a_camera_picture_turns_those_cameras_off` with a
  reload, `a_picture_still_in_another_slot_keeps_the_camera_on`,
  `the_selected_camera_turning_off_commits_its_layout_and_another_does_not`,
  `an_obs_import_over_a_camera_picture_turns_the_camera_off`,
  `a_failed_write_retries_the_slot_and_the_camera_off_together`); the camera
  line and the built-in remove copy in the dialog copy test.

### C3: Proof in a recording

A recording smoke on the fixture camera with an imported picture: the
camera region shows the picture behind the person, the screen region equals
the screen source byte for byte (frame diff), before and after a relaunch.

## Tests

- `camera_background_view_tests.rs`: `library_images` and `picture_file`
  (fresh registry equals the bundled list; an import in the real shape, copy
  plus thumbnail, appears under its name in its slot with the thumbnail as
  its tile; a missing copy drops out even with its thumbnail left; a symlink
  and a file not named after the asset id are refused; two slots naming one
  asset list it once; empty slots drop out; a renamed builtin keeps its
  file).
- `bundled_backgrounds.rs`: `imported_pictures` and `pictures_to_register`
  (ids, thumbnails, bad stems and folders skipped, bundled id wins, imports
  first, imports still registered with no bundled pictures).
- `camera_effect_stage.rs`: `a_camera_armed_before_its_picture_registers_takes_it_when_it_lands`
  (the launch race with no camera slot at all: registration after arming
  hands the file over; a registered picture re-arms with no look change; a
  blur or Off picked before a late registration stays) and
  `a_picture_registered_after_arming_is_adopted_by_its_look_only` (only the
  armed look naming the asset with no file adopts it, keeping its mirror and
  setting).
- `camera_background_view_tests.rs`: the camera door's reason table
  (`use_as_camera_background_reason`).
- Existing plan 258 tests (treatment table, stage, fixtures) unchanged and
  green.

## Untested in C1 (needs a by-eye pass after the freeze)

The real Metal composite with an imported picture after a relaunch, on a
seeded profile with the fixture camera.
