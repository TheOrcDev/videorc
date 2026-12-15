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
- **State:** C1 built in draft PR (branch
  `feat/camera-only-background-from-assets`). C2 and C3 not started.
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

- **macOS:** unchanged. `apply_camera_background_to_shared` resolves the
  asset through `resource_authority.resolve_managed_background` and hands the
  file to the Metal stage, which composites person over picture at the camera
  publish point. C1 makes sure an imported asset is registered there after
  every backend start: at each READY the app registers the bundled pictures,
  the live posters, and every supported file (`png`, `jpg`, `jpeg`, `webp`)
  whose stem is a valid asset id in `userData/background-assets` (thumbnails,
  `<id>.thumb.jpg`, are skipped by the id rule), with Electron's precedence
  (bundled, then posters, then imports). The backend still checks each path
  is a regular file inside the managed roots.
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
- Removing a slot whose picture is a camera's background: the camera keeps
  the pick; at the next resolve it is unregistered after a relaunch, so the
  cover shows. C2 makes Remove say so and fall back to Off.

## Recordings and streams

The camera look is baked at the camera publish point, before the
compositor, so the recording, every stream leg, Clips, the Camera ISO file,
Videorc Camera and the Preview get the same pixels. The screen source is a
different source and never passes the stage.

## Slices

### C1: The library on the camera, the Images door (this PR)

- `camera_background_view::library_images(registry, bundled_dir,
  imported_dir)`: the ready slots' pictures in slot order, each slot's name,
  the file on disk.
- `app/camera_images.rs`: the imported folder (set once at launch from the
  user data folder) and `camera_images(registry)`; every picker
  (`quick_settings.rs`, `scene/camera.rs`, `scene/editor.rs`) uses it instead
  of `bundled_images`.
- `bundled_backgrounds.rs`: registers imported pictures at each READY.
- Images: "Use as camera background" in each picture tile's ⋯, the "On
  camera" badge.
- **Done when:** unit tests pass (library order, names, missing files and
  empty slots dropped; import registration skips thumbnails, bad ids and
  unsupported files; the menu item's disabled reasons); both clippy shapes,
  `cargo fmt --check`, `pnpm lint` pass; a by-eye check on a seeded,
  devices-Off profile with the fixture camera shows an imported picture
  behind the fixture person and the screen untouched (window-only shots).

### C2: Removing a picture the camera uses

Remove and Replace image… on a slot whose asset is some camera's background
say so in the confirmation ("Your camera uses this picture. Its background
turns off."), and set those cameras to Off. Test: the confirmation copy and
the settings write.

### C3: Proof in a recording

A recording smoke on the fixture camera with an imported picture: the
camera region shows the picture behind the person, the screen region equals
the screen source byte for byte (frame diff), before and after a relaunch.

## Tests

- `camera_background_view_tests.rs`: `library_images` (fresh registry equals
  the bundled list; an import appears under its name in its slot; empty,
  missing and unsupported slots are dropped; a renamed builtin keeps its
  file).
- `bundled_backgrounds.rs`: `imported_pictures` (ids, thumbnails skipped,
  bad stems skipped, bundled id wins).
- `camera_background_view_tests.rs`: the camera door's reason table
  (`use_as_camera_background_reason`).
- Existing plan 258 tests (treatment table, stage, fixtures) unchanged and
  green.

## Untested in C1 (needs a by-eye pass after the freeze)

The real Metal composite with an imported picture after a relaunch, on a
seeded profile with the fixture camera.
