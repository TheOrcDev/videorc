# Plan 274: Say it, see it

> **Executor instructions**: this is a plan. Nothing here is built yet. Work
> the slices in [Slices](#slices) in order. Each slice names its **Prove it**
> check. PRs are drafts until their batch is done; one PR per area
> (`AGENTS.md` batching rules apply, and go into any brief handed to a
> helper). Every cargo command goes through `node scripts/with-build-slot.mjs`,
> one at a time; backend tests run as `--bin videorc-backend -j 1`. On
> Warchief, wrap backend compiles in `flock /tmp/videorc-backend-build.lock`.

## Status

- **Asked by** the owner on 2026-12-20 (W44), picked from "10 crazier things
  only Videorc could invent", round 2, idea 3: "lets plan out these 4". The
  idea: while live or recording, the creator says "the error at the bottom"
  or "look at this button", and a circle, highlight or zoom lands on that spot
  for viewers.
- **State:** DECIDED 2026-12-20, no code. The owner answered all eight
  questions on the plan's Live page, each with the recommended choice (see
  [Owner decisions](#owner-decisions)); the slices are written for them.
  None conflicts with plan 278 (checked against 278 `399c46127`, which
  took its own D1-D4 as recommended).
- **Base:** `origin/main` `44d310486` (2026-12-20). Focus zoom (plan 269 S1,
  macOS) is on main; its Windows and Linux X11 pointer (269 S6) is not.
- **Revised 2026-12-20** after Neon's cross-model review (NEEDS CHANGES,
  PR 3273): every finding verified against `origin/main` and fixed (see
  [Review changes](#review-changes)). The shared machine-learning pieces now
  come from **plan 278, Camera vision foundation** (written by the B-cam
  thread), not from this plan.
- **Depends on plan 278** (PR 3275, `1b3dc0c30`), by slice:
  - **278 F1, screen side** (`screen_frames.rs`,
    `read_latest_screen(max_side) -> Result<ScreenFrameView, Refused>`):
    S4 and S5 read one screen frame per spoken name through it.
  - **278 F3a, one ONNX Runtime** (`ml_runtime.rs`) and **278 F3b, the
    model store** (`model_store.rs`, checksummed first-use downloads):
    S5's PP-OCRv5 on Linux.
  - **278 F5, `local_stt`** (`local_stt/` behind `captions.rs`): S6.
  - S1 to S3 need nothing from 278.
- **Route:** Orchestrator, then Implementation (recording-studio area for
  the compositor mark, app area for the controls), Claude Hub Opus. Review by
  Neon (cross-model). The finder research spike (S8) can run on Neon: it is
  a wide read and measurement job.

## The user problem

"Look at this error here." Viewers hunt across a 1440p screen squeezed into
a 1080p stream while the creator points at nothing they can see: the
pointer is small, often hidden in a terminal, and the creator's hands are on
the keyboard. Today the fixes are by hand: ZoomIt or ClearCapture to draw a
circle (both hands off the keyboard, a hotkey, a drag), Focus zoom (plan 269)
to zoom on the pointer, or an editor adding arrows after the fact, which
does not exist for a live stream.

The creator is already saying where to look. Videorc already hears them
(captions and Sidekick's listening), already sees the screen it shares, and
already draws on every output. Joining those three is the feature.

## User story

> I'm streaming a Rust build. It fails. I say "okay, look at the error at the
> bottom", and a soft circle lands around the red error line in the terminal
> on stream, holds for three seconds and fades. Later I say "so I click this
> button" with my pointer on it, and the circle lands where my pointer was
> when I said "this", not where it drifted to a second later. When I say
> "zoom in on the Save button", Focus zoom eases in on it. When Videorc isn't
> sure what I meant, nothing appears on stream; a small line under my
> Preview says "Didn't find 'Save'".

## Prior art (searched 2026-12-20)

- **By hand:** ZoomIt, ClearCapture's live annotations, Screen Studio's
  click zooms (after recording). None listens.
- **Voice plus screen, for yourself:** Microsoft Copilot Vision highlights
  things on your own screen during a voice session to help you find them;
  VoiceOS ("ask by voice or point at what you mean"); OpenAI's Skydive
  (2026-12-18) sees, listens and acts. None draws for an audience, on a
  recording or a stream.
- **Streaming AI:** Streamlabs' AI vision makes highlight clips and reactive
  overlays from game events. Not voice, not pointing.
- **Verdict:** partly done for the person at the computer (Copilot Vision);
  new for viewers, live, on every output. The novelty is the audience, the
  timing (the pointer at the moment the word was said) and that it is on the
  stream and in the recording at once.

## What exists today (reused)

| Piece                                                                                                                                              | Where                                                                                  | Reused for                                                                                                                              |
| -------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| Focus zoom: request, animator, crop in source fractions, `SourcePoint`, `test.focusZoom.pointer` override                                          | `crates/videorc-backend/src/focus_zoom.rs`, `compositor.rs`                            | S3 aims the zoom at a found point instead of the live pointer; marks use the same source-fraction space so they ride a zoom and a glide |
| Pointer sampler (macOS only; Windows, Linux X11 are plan 269 S6)                                                                                   | `focus_zoom_pointer.rs`                                                                | S1 samples into a short pointer history                                                                                                 |
| Sidekick's listen-only transcription (Premium, gateway stream, partial and final parts) and the voice-marker grammar with the "sidekick" wake word | `captions.rs` (`start_listen_for_cohost`, `publish_marker_outcome`), `marker_voice.rs` | S1 hears the phrases on the same tap and timeline, same gates                                                                           |
| Overlay rasteriser (tiny-skia shapes, parley text)                                                                                                 | `overlay_raster/`                                                                      | S1 draws the ring and S3 the highlight                                                                                                  |
| Compositor snapshot choke point (before the Metal, CPU and D3D11 split)                                                                            | `compositor.rs` (`snapshot_with_transition`, Focus zoom's `apply_to_scene`)            | The mark is applied once, so every leg shows it                                                                                         |
| ISO legs built before Focus zoom                                                                                                                   | `source_iso_snapshot`                                                                  | The Screen file stays clean (D6)                                                                                                        |
| Hide screen, failing closed at the capture source                                                                                                  | `screen_privacy.rs`                                                                    | No mark and no screen read while hidden                                                                                                 |
| Global shortcuts and Studio actions                                                                                                                | `desktop/global_shortcuts.rs`, `apps/videorc/src/app/hotkeys.rs`                       | S1's "Point here" key                                                                                                                   |
| Focus zoom's foot-row control and status chip                                                                                                      | `apps/videorc/src/focus_zoom.rs`                                                       | S2 copies the shape                                                                                                                     |
| The Look tools' leak rules (allowlisted projections)                                                                                               | `agent_look.rs`, `docs/agents-mcp.md`                                                  | S8's cloud option, if ever taken                                                                                                        |

**Not in the repo today:** a way to aim Focus zoom at a point or rect (its
centre always comes from the pointer; S3 adds a target), a Sidekick tool
that points or zooms (the voice planner gets no picture), any on-device speech to text, any OCR, any
accessibility-tree reading (AX, UI Automation, AT-SPI), or a bundled ML
runtime for text or UI. Captions and Sidekick's listening go through the
videorc-web gateway (metered, Premium). These are the new pieces, and each
one is a separate slice so the first slice needs none of them.

### Shared with plan 278 (Camera vision foundation)

Plans 258, 274, 275, 276 and 277 all need on-device models, frame reads and
local speech. Plan 278 builds each once; this plan uses them and brings
none of its own:

| Plan 278 slice      | Piece                                                                                                                                                                                                                                                                                                                                  | What this plan uses it for                                   |
| ------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------ |
| **F1, screen side** | `screen_frames.rs`: `read_latest_screen(max_side)`, one frame on demand, refused with `Hidden` while Hide screen is on; a macOS zero-copy `RetainedPixelBuffer` / `RetainedIoSurface`, the Windows `d3d11_frame_store` texture read on its device's own thread through a staging copy (or CPU bytes on the CPU bridge), Linux CPU BGRA | S4 (macOS) and S5 (Windows, Linux): the screen frame for OCR |
| **F3a**             | One ONNX Runtime (`ml_runtime.rs`), built, signed and loaded by path on Windows, glibc-checked on Linux                                                                                                                                                                                                                                | S5: PP-OCRv5 on Linux, one runtime in the app                |
| **F3b**             | The model store (`model_store.rs`): checksummed first-use downloads and its Settings list                                                                                                                                                                                                                                              | S5: the PP-OCRv5 detection and recognition models (D7)       |
| **F5**              | `local_stt/`, the provider beside the gateway's in `captions.rs`: macOS 26 `SpeechAnalyzer`; on Windows and Linux a sherpa-onnx streaming Zipformer transducer on F3a, its model from F3b, words marked `timing: exact` or `timing: estimated`                                                                                         | S6: the pointing grammar subscribes to its `Words` events    |
| F2, F4              | `camera_face`                                                                                                                                                                                                                                                                                                                          | Not used: this feature reads the screen, not the camera      |

If plan 278 is late, S1 to S3 still ship; S4 waits only for F1's screen
side, S5 for F1's screen side, F3a and F3b, S6 for F5.

## What the creator gets

- **"Look at this" lands on the pointer (S1).** With the feature on and the
  session recording or live, saying a pointing phrase ("look at this",
  "right here", "this one", "see this") draws a soft ring where the pointer
  was when the word was spoken. It eases in over 150 ms, holds 3 s, fades
  over 300 ms. A key, **Point here** (unset by default, like Ring light),
  does the same without a word, so the mark works for everyone even before
  hearing does.
- **On every output.** The Preview, the recording, every stream leg (both
  orientations), Clips and Videorc Camera show the same ring. The Screen file
  of separate source recordings does not (D6).
- **It rides the picture.** The ring is pinned to the screen source, not the
  canvas: during a scene glide or a Focus zoom it moves with the content. A
  scene with no screen or window, Hide screen, or a takeover on air: no mark.
- **Three looks (S3):** Circle (the default, D3), Highlight (everything
  outside a soft rounded box dims by 40 %), Zoom (Focus zoom eases in on the
  spot and back out after the hold). "Zoom in on this" always zooms; "circle
  this" always circles; the default look answers the rest.
- **Say what it is (S4, S5).** "The error at the bottom", "the Save button",
  "line 40", "where it says deploy": Videorc reads the words on screen at
  that moment and marks the one match. Place words narrow it ("at the
  bottom", "top right", "on the left"); the pointer breaks ties. If there is
  no single clear match, nothing is drawn on stream and the Studio's status
  line says "Didn't find 'Save'" for 3 s.
- **"Never mind" / "clear that"** removes the mark at once (not a bare
  "okay": creators say it mid-sentence, "look at this, okay, notice how…"). A second
  mark replaces the first; there is never more than one.
- **In the Studio (S2):** a **Point** toggle in the stage's foot row next to
  Zoom and Ring light, with a caret opening its settings: Look (Circle,
  Highlight, Zoom), Hold (2, 3, 5 s), Listen for (Pointing phrases only;
  Pointing and names), a "What you can say" list, and the honest line when
  it can't run. While a mark is up, a "Pointing" chip in the status bar.
- **Free and offline later (S6):** on-device hearing (plan 278's
  `local_stt`: macOS 26 Speech, a small model on Linux and Windows) removes the gateway and the
  Premium gate from this feature (D5). On macOS 25 and older, which have no
  on-device speech (plan 278 D4), voice stays on Sidekick's stream and
  stays Premium; the Point here key is free everywhere from S1.

## How it works

### 1. Hearing: words with times

- **S1 uses Sidekick's listen-only stream** (Premium, signed in, voice
  commands on: the same gates as voice markers in `marker_audio_owned`). The
  pointing grammar runs beside the marker grammar on each transcript part.
  No new gateway cost per phrase: the stream is already metered per socket,
  and voice markers already open it while recording.
- **Opening the stream for Point on its own.** Today `start_listen_for_cohost`
  (`captions.rs:4880`) is called only by voice-marker sync
  (`captions.rs:4114`) and Sidekick Live (`cohost.rs:10968`). A creator with
  Point on but voice markers off and no Sidekick Live would hear nothing. S1
  adds `sync_listen_for_point`, beside the voice-marker sync, with the same
  gates as `marker_audio_owned` (`captions.rs:4122-4140`), so turning Point
  on opens the listen-only stream while a session records or is live, and
  turning it off closes it only if no other listener (markers, Sidekick)
  still wants it.
- **The time of the word is what matters, not the time the text arrives.**
  Transcript parts arrive 0.3 to 1 s after the words. Each part carries the
  audio offset on the session timeline (the marker path already places
  markers at `at_seconds`). The pointing grammar returns the offset of the
  pointing word ("this", "here"), and the pointer is looked up at that
  offset (below).
- **Grammar** (`say_point.rs`, pure, table-tested like `marker_voice.rs`):
  - Pointing: `look at this|that`, `this one|button|line|error|thing`,
    `right here`, `over here`, `see this`, `check this out`. The anchor is
    the pointing word.
  - Look words: `circle|highlight|zoom (in) (on)` + target.
  - Clear: `never mind`, `clear that`, `clear the circle` within the hold.
    Never a bare `okay` (too common mid-sentence).
  - Names (S4): `the <words> (button|link|line|error|tab|field)`,
    `where it says <words>`, `line <n>`, plus a place phrase: `at the
top|bottom`, `on the left|right`, `top|bottom left|right`, `in the
middle`.
  - Not a command: a pointing phrase inside a longer quote of chat ("chat
    says look at this") is still a command; there is no way to tell.
- **No wake word (D2, the owner's call).** Pointing and look words work as
  said; the feature is off by default and listens only while recording or
  live. "Sidekick, …" in front works too. If false rings annoy in use, a
  "Needs 'Sidekick' first" setting is the revisit, not a default change.

### 2. Where: the pointer at the spoken moment

- A **pointer history** ring: 4 s of `(session offset, SourcePoint)` sampled
  at 30 Hz from `focus_zoom_pointer.rs`, kept only while the feature is on
  and a session runs. 120 entries, a few kilobytes.
- Lookup at the pointing word's offset, nearest sample within 100 ms; older
  than the ring: the phrase is dropped (it is too late to mean anything).
- **Platforms:** macOS now; Windows and Linux X11 when plan 269 S6 lands
  (same sampler); Linux Wayland has no global pointer, so pointing phrases
  are unavailable there with the honest line "Wayland doesn't share where
  the pointer is, so 'look at this' can't find it here. Naming things
  works." (S4/S5 still work on Wayland: they read the captured picture.)

### 3. Where: words on the screen (S4, S5)

- **Only on demand.** When a name phrase arrives, ask plan 278 F1's screen
  side (`screen_frames::read_latest_screen`) for the newest frame, and read
  its words. While Hide screen is on it refuses with `Hidden`, so no
  hidden still and nothing older is ever read. The frame comes in the form
  the capture published:
  - **macOS:** with zero-copy on (the default), `preview_screen.rs:8964-8983`
    sets `skip_cpu_copy`, so the frame's `bytes` are empty and it carries a
    `RetainedPixelBuffer` / `RetainedIoSurface`. OCR hands the
    `CVPixelBuffer` straight to `VNImageRequestHandler`
    `initWithCVPixelBuffer:options:`, exactly as `camera_effect_metal.rs:410-418`
    does for segmentation. No CPU copy.
  - **Windows:** a D3D11 session publishes into `d3d11_frame_store`
    (`preview_screen.rs:848, 1089, 1572`), an `ID3D11Texture2D`, not CPU
    BGRA in `frame_store`. F1's screen side reads it on the thread that
    owns the capture's device (staging copy, map, copy out, unmap) once per
    phrase, never per frame; S5 wraps the bytes in a `SoftwareBitmap` for
    `Windows.Media.Ocr`.
  - **Linux:** the PipeWire path already publishes CPU `Bgra8`.
- Never per frame, never while idle. One read at a time; a second
  phrase while one is running replaces the queued one.
- **OCR per platform** (all on-device, all free):
  - **macOS:** Apple Vision's `VNRecognizeTextRequest` through `objc2`
    (`msg_send!` on `AnyClass::get(c"VNRecognizeTextRequest")`), the way
    `camera_effect_metal.rs` already drives
    `VNGeneratePersonSegmentationRequest`; word boxes from
    `boundingBoxForRange:error:` on each top candidate. There is no Swift in
    `crates/videorc-backend` today, and S4 adds none. The newer
    `RecognizeTextRequest` (macOS 15+) is Swift-only; it is considered only
    if S4's fixtures show `VNRecognizeTextRequest`'s known misses on dense
    4K text, and then it uses plan 278's Swift glue (built for
    `SpeechAnalyzer`), never a second bridge. Reported times: `.accurate` 0.65 to 1.3 s on a
    dense 4K screenshot; `.fast` tens of milliseconds. Known macOS 27 issue:
    the first `.accurate` request in a process can stall 15 to 30 s while the
    model compiles, so warm it when the feature turns on and use `.fast`
    with a timeout.
  - **Windows:** `Windows.Media.Ocr.OcrEngine` (built into Windows 10/11,
    word `BoundingRect`s, `MaxImageDimension` limit; one benchmark
    6 to 22 ms on small images). Needs the user's language OCR pack; English
    ships by default.
  - **Linux:** PP-OCRv5 models (RapidOCR's ONNX conversions; code and
    models Apache 2.0) on plan 278 F3a's runtime (`ml_runtime.rs`), the
    models (about 15 MB) fetched by F3b's checksummed model store
    (`model_store.rs`); the runtime itself is 278's cost, shared by every
    plan that uses it. One benchmark: about
    70 to 80 ms on small images on CPU; a whole 1080p screen is several
    hundred ms on a laptop CPU, so crop first (below). Lines, not words:
    split boxes by character advance.
- **Cropping to keep it fast:** if the phrase has a place word, read only
  that third or quarter; otherwise read the area around the pointer
  (800×600 output pixels) first and the whole frame only if that finds
  nothing.
- **Matching** (pure, `say_point_match.rs`): normalise case and punctuation,
  match the spoken words against OCR words and adjacent word runs (edit
  distance 1 per 5 letters, so "deploy" finds "Deploy" and "deplay"),
  "error" also matches lines containing `error`, `failed`, `panicked`,
  `exception` (a small, tested synonym table), score by match quality, place
  word and distance to the pointer. **Draw only on one clear winner**
  (best score above a floor and at least 1.5× the runner-up). Otherwise
  nothing on stream and the private "Didn't find" line.
- **Box to mark:** the matched words' box, grown to the line for "line" and
  "error", padded 12 output pixels, mapped from frame pixels to the screen
  source's fractions (the same space as `SourcePoint`).

### 4. Drawing: one mark at the choke point

- `CompositorRuntime` holds the request, a `PointMark` (id, look, a point or
  rect in source fractions, the source id, the hold, a generation); the
  render loop holds its animator (ease in, hold, fade), like Focus zoom's request and animator.
- Per tick, after `snapshot_with_transition` and after Focus zoom's crop, the
  mark's source-fraction rect is mapped through the screen source's
  transform and crop into canvas pixels for each leg (primary and vertical),
  and drawn as a `BannerDraw`-style bitmap with a rect and an opacity (the
  model banners use, `compositor.rs`), rasterised once per size by
  `overlay_raster` (a ring with a soft outer glow, 4 px at 1080p, the
  theme's accent with a dark outline for contrast on any background). The
  highlight look is a dimming plate with a rounded hole. Off-canvas or
  cropped away: not drawn.
- Render paths, and which slice brings each:
  - **S1 (macOS): CPU and Metal.** CPU in the overlay order
    (`compositor.rs:13462-13488`: scene, banners, captions, chat, Sidekick,
    highlight card; the mark goes right after the scene so captions and
    cards stay on top). Metal as a `GpuSource` quad, one keyed slot beside
    the four banner slots (`metal_compositor.rs:1047-1053`).
  - **S5 (Windows): the D3D11 layer**, between the scene and the banners
    (`windows_d3d11_session.rs:120-175`), so S1 stays a macOS week.
  - Linux uses the CPU path (below).
  - No shader work on any path. The ISO legs never get it.
- **Linux GLES:** any overlay sends that frame to the CPU path today
  (`linux_gl_compositor.rs`), so on Linux a mark costs a CPU composite for
  the 3 to 4 s it is up. Measured in S5; acceptable for a few seconds, and
  the same cost a banner has today.
- **Reduce Motion:** no ease, no glow pulse; it appears and disappears.
- Never a capture change, never a scene change.

### 5. Privacy

- **Nothing new leaves the computer in S1 to S7.** Hearing in S1 is the
  existing Sidekick stream (Premium users already opted in); OCR, accessibility
  and on-device hearing run locally. OCR text lives in memory for one match
  and is dropped; it is never logged, stored, sent to Sidekick, or shown.
  The status line shows only the spoken words ("Didn't find 'Save'").
- **Hide screen:** no reads and no marks while hidden; a mark on screen when
  Hide screen turns on is removed in the same tick (the hidden still is
  never pointed at). Frames from before a hide that arrive after it are
  already held by `screen_privacy.rs`, so OCR never sees them.
- **A mark reveals nothing new:** it only points at what viewers already
  see.
- **Cloud finding (S8, only if the owner picks it):** sending a screenshot
  to a model is a new data flow; it would need its own leak argument (as
  `docs/agents-mcp.md` asks for every look), Hide screen refusing, the
  password-manager list skipped, and a separate opt-in.

### 6. Performance budget (laptop, recording or streaming 1080p60)

| Piece                  | When                             | Budget                                                                                                                                      |
| ---------------------- | -------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| Pointer history        | Feature on and a session running | One `CGEventGetLocation` per tick, already paid while Focus zoom runs; 30 Hz otherwise; under 0.1 ms a tick                                 |
| Grammar                | Each transcript part             | Microseconds                                                                                                                                |
| Mark draw              | Only while a mark is up          | One cached bitmap blit per leg; under 0.3 ms on CPU at 1080p; Linux GLES falls to the CPU path while it is up                               |
| OCR                    | Once per name phrase             | macOS under 150 ms on a cropped area; Windows under 100 ms; Linux under 400 ms on a laptop CPU, at low priority, never on the render thread |
| On-device hearing (S6) | While the feature is on          | Plan 278's `local_stt` budget, measured there on Warchief and a Mac while encoding 1080p60; this plan adds only the grammar                 |
| Semantic model (S8)    | Once per phrase                  | Research: a 2B model is seconds per query and a multi-GB download                                                                           |

`pnpm perf:gpui` with the feature on and no mark must match off (plan 261
budgets). End to end, voice to ring: transcript delay (0.3 to 1 s) + find
(0 for pointing, up to 0.4 s for names) + ease (0.15 s), so about 0.5 to
1.5 s. Pointing phrases land in the right place despite the delay because
of the pointer history.

## Platforms

|                          | macOS                                                                          | Windows                                           | Linux X11                                 | Linux Wayland                        |
| ------------------------ | ------------------------------------------------------------------------------ | ------------------------------------------------- | ----------------------------------------- | ------------------------------------ |
| Point here key           | S1                                                                             | after 269 S6                                      | after 269 S6                              | no pointer: unavailable              |
| "Look at this" (pointer) | S1                                                                             | after 269 S6 (S5 turns it on)                     | after 269 S6 (S5)                         | unavailable, honest line             |
| Mark on every output     | S1 (Metal, CPU)                                                                | S5 (D3D11 layer)                                  | S1 (CPU)                                  | S1 (CPU)                             |
| Names by OCR             | S4 (Vision, pixel buffer via 278 F1)                                           | S5 (Windows.Media.Ocr, D3D11 readback via 278 F1) | S5 (PP-OCRv5 on 278 F3a, models from F3b) | S5 (reads the PipeWire frame; works) |
| On-device hearing        | S6 via 278 F5 (SpeechAnalyzer, macOS 26+; older macOS keeps Sidekick's stream) | S6 via 278 F5 (`local_stt`)                       | S6 via 278                                | S6 via 278                           |
| Accessibility names      | S7 (AX, needs the Accessibility grant)                                         | S7 (UI Automation, no grant)                      | S7 (AT-SPI, X11 only)                     | no screen coordinates: none          |

## Risks and unknowns

- **Wrong circles look silly on stream.** The rule is: draw only on one
  clear winner; a miss is private. The grammar is a fixed list, not an
  open-ended model, so it never guesses. Measure false marks in the S9 smoke
  and by eye on a real hour of the owner's stream audio (S4's corpus test).
- **"Look at this" said about something else** (a camera prop, a chat
  message). The mark lands on the pointer anyway. Mitigation: off by
  default, the clear phrase, the hold is short. D2 (no wake word) is the
  owner's call; the revisit is an opt-in "Needs 'Sidekick' first" setting.
- **Transcript timing:** the gateway stream gives a start time per
  utterance, not per word (and otherwise it is estimated, about 600 ms;
  chunked fallback gives `CaptionSegment` start and end). If an utterance
  spans 2 s, "this" could be off by a second. S1 estimates the word's time
  by its position in the utterance (characters over duration), and the
  pointer history's lookup prefers a still pointer near that time (a creator
  saying "this" usually holds the pointer still). S6's on-device hearing
  has real word times on macOS (`SpeechTranscriber` with `.audioTimeRange`).
  On Linux and Windows plan 278 F5 uses a sherpa-onnx streaming Zipformer
  transducer (not Moonshine, which sherpa-onnx runs only offline over
  VAD-cut chunks), whose token timestamps give words marked `timing:
exact` once F5's spike calibrates them within 150 ms; otherwise F5 marks
  them `timing: estimated` and this plan keeps its position-in-utterance
  estimate for those words.
- **The screen changed between the words and the read** (scrolling). OCR
  reads the newest frame, up to about a second after the words. If S4's
  corpus shows misses from this, keep one downscaled frame every 500 ms for
  2 s (four 1080p frames, about 32 MB, only while the feature is on). The mark is pinned to the source, not the
  content, so scrolling after the mark moves the content under it. Short
  hold limits the damage.
- **OCR on code and terminals:** monospace small text at 1080p is where OCR
  is weakest. Read at the capture's resolution (Sharp zoom, 269 S3, helps),
  never the output's. Vision's `.fast` misses more; S4 measures both.
- **Windows OCR language packs:** a user without the pack for their screen's
  language gets fewer matches; the status line says so once.
- **Linux size:** one ONNX Runtime for the whole app (plan 278), and the
  OCR models (about 15 MB) download on first use through 278 F3b's checksummed
  downloader, so the package does not grow for creators who never name
  things. Two copies of ONNX Runtime are ruled out: sherpa-onnx is built
  against 278 F3a's runtime.
- **Plan 278 timing:** S4 to S6 wait on 278's pieces. S1 to S3 do not, so
  the first usable slices are not held up.
- **macOS 27 Vision stall** on the first `.accurate` request: warm it in the
  background when the feature turns on; `.fast` first with a 300 ms timeout.
- **Semantic requests** ("the red one", an icon with no text, "the failing
  test") are beyond words-on-screen. Research-grade; S8 measures, nothing
  ships without a go.
- **Competing with Focus zoom:** a Zoom-look mark takes over the zoom for its
  hold and hands it back (to the pointer follow if Focus zoom was on, to 1×
  if not).

## Out of scope

- Free drawing, arrows, multiple marks, viewer-placed marks ("Point for
  me" is a separate idea).
- Marks on cameras, images or the cloud talk-show room.
- Remote, Stream Deck and MCP triggers (each needs an allowlist entry and a
  leak argument; a follow-up once the RPC settles).
- Marks after the fact in the Library (an editor feature).
- The Electron app (retired on Mac and Linux).

## Owner decisions

The owner answered all eight on the plan's Live page on 2026-12-20, each
with the recommended choice.

| #   | Question                     | Owner's answer                               | What it means for the slices                                                                                                                                                                                                           |
| --- | ---------------------------- | -------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D1  | Name in the app              | **Point** (key: Point here)                  | The control, settings and ⌘K say "Point"; the key is "Point here"; the status chip "Pointing"; "Say it, see it" is only the What's new headline. Code keeps `say_point*`, RPCs `point.*`, glossary "Point mark" (S1, S2)               |
| D2  | Wake word                    | **No wake word**                             | Pointing and look words fire as said, only while recording or live, feature off by default; "Sidekick, …" also works (S1)                                                                                                              |
| D3  | Default look                 | **Circle**                                   | A plain pointing phrase draws the ring; Highlight and Zoom only when asked for by word or chosen in the popover (S1, S3)                                                                                                               |
| D4  | Hearing in the first slices  | **Sidekick's stream now**, on-device in S6   | S1 to S5 hear through Sidekick's listen-only stream (`sync_listen_for_point`); S6 moves to plan 278 F5                                                                                                                                 |
| D5  | Free or Premium              | **Premium while cloud, free once on-device** | The Point here key is free from S1. Voice is Premium (signed in) while it uses the gateway; S6 drops the gate wherever `local_stt` is ready. macOS 25 and older keep the gateway and the gate (plan 278 D4: no on-device speech there) |
| D6  | Screen file                  | **Clean**                                    | The ISO legs never get the mark (as Focus zoom D10)                                                                                                                                                                                    |
| D7  | Linux OCR models             | **Downloaded on first use**                  | Through plan 278 F3b's model store. Matches plan 278 D1 (tiny models in the app, large ones such as OCR downloaded); no conflict                                                                                                       |
| D8  | Finding things with no words | **Research spike only**                      | S8 is a report; nothing ships from it without another owner decision                                                                                                                                                                   |

## Slices

Battle order:

1. S1 Look at this: the ring at the pointer, macOS (none)
2. S2 The Point control in the Studio (S1)
3. S3 Highlight and Zoom looks (S1)
4. S4 Name it: words on screen, macOS (S1, plan 278 F1 screen side)
5. S5 Windows and Linux: pointer phrases, names, the D3D11 mark (S4, plan
   269 S6, plan 278 F1 screen side, F3a and F3b)
6. S6 On-device hearing (S1, plan 278 F5)
7. S7 Accessibility names (S4) — later
8. S8 Research spike: finding things with no words (S4) — research
9. S9 One build and one smoke on main (S1 to S4 merged)

## Slice S1 — Look at this: the ring at the pointer, macOS

**Goal:** saying "look at this" while recording or live draws a ring where
the pointer was, on every output; the Point here key does the same. This is
the smallest thing a creator can use and feel, about a week.
**Depends on:** none (Focus zoom's macOS sampler is on main).
**Touches:** `crates/videorc-backend/src/say_point.rs` (new, pure: grammar,
pointer history, mark animator), `focus_zoom_pointer.rs` (a history
consumer), `compositor.rs` (mark request on the runtime, animator in the
render loop, draw after Focus zoom, both legs, not ISO), `overlay_raster/`
(the ring), `captions.rs` (run the pointing grammar beside the marker
grammar; `sync_listen_for_point`, the listen-only admission hook for Point
with `marker_audio_owned`'s gates), `main.rs` (`point.mark` and `point.clear` RPCs,
`point.status`, debug-only `test.point.utterance { text, atSeconds }`),
`videorc-protocol`, `videorc-app-core` (the `point-here` action and setting),
`apps/videorc/src/app/hotkeys.rs`, `CONTEXT.md` (glossary: "Point mark").
**Steps:**

1. Pure grammar with a table of 60+ phrases (pointing, clear, look words,
   and near misses that must not fire: "this is fine", "here we go",
   "look at the time").
2. Pointer history, sampled while the feature is on and a session runs.
3. The mark request and animator; draw on primary and vertical legs, on
   the CPU and Metal paths only (D3D11 is S5).
4. `sync_listen_for_point`: Point on opens the listen-only stream while a
   session runs, even with voice markers off and no Sidekick Live; Point
   off closes it only if no other listener holds it.
5. The RPCs; Hide screen clears and refuses; a takeover on air refuses.
6. The key, unset by default; Settings → Shortcuts lists "Point here". The
   key is free (D5): `point.mark` from the key or the RPC checks no
   entitlement; only voice goes through the Premium listen gates.

**Done when:** `cargo test -p videorc-backend --bin videorc-backend
say_point` passes (grammar table, history lookup at offsets, too-late
phrases dropped, ease and hold timings, Reduce Motion, Hide screen clears,
"okay" mid-sentence does not clear), a captions test shows Point alone
opens the listen-only stream and Point off leaves a marker-held stream
open,
a test shows the key marks without Premium and voice refuses without it,
a compositor test shows the primary and vertical snapshots carry the mark at
the same source point and the ISO snapshot none, and a raster golden test
pins the ring; fmt and clippy clean.
**Prove it:** debug app, test-pattern screen, `test.focusZoom.pointer` at
(0.25, 0.75), `test.point.utterance "look at this"`, record 3 s, extract the
frame 0.5 s after the utterance with ffmpeg and find the ring's accent
colour within 3 % of the expected canvas point; a second run with Hide
screen on finds no ring.
**Out of scope:** UI beyond the shortcuts row, Windows and Linux, names.

## Slice S2 — The Point control in the Studio

**Goal:** the Point toggle and settings popover under the Preview, the
status-bar chip while a mark is up, the private "Didn't find" line, ⌘K.
**Depends on:** S1.
**Touches:** `apps/videorc/src/point.rs` (new, copying
`apps/videorc/src/focus_zoom.rs`), the stage foot row
(`studio-stage-foot` in `apps/videorc/src/screens/studio/mod.rs:1061-1074`,
beside `ring_light::studio_control` and `focus_zoom::studio_control`), the
status-bar chip (`apps/videorc/src/app/shell.rs:3445`, beside
`focus_zoom::status_chip`), the install and events in
`apps/videorc/src/main.rs` (as `focus_zoom::install` and
`focus_zoom::EVENTS`), the command palette
(`apps/videorc/src/screens/command_palette/mod.rs`), app-core settings
(`point.enabled`, `point.look`, `point.holdMs`, `point.listen`),
`docs/ui-copy.md`.
**Done when:** view-model unit tests (the D1 words: "Point", "Point here",
"Pointing"; the honest lines for "Saying it needs Premium; the Point here
key works", "needs Sidekick's listening", "needs a screen or window",
Wayland; Look defaults to Circle (D3); the settings round trip) pass; design guards in `pnpm test:scripts` pass; clippy clean.
**Prove it:** `pnpm smoke:gpui-studio` (or the GPUI studio smoke of the day)
opens the popover and reads the control's a11y ids; a screenshot of the
foot row and popover in light and dark on the plan's Live page.
**Out of scope:** remote and MCP triggers.

## Slice S3 — Highlight and Zoom looks

**Goal:** "highlight this" dims the rest; "zoom in on this" eases Focus zoom
onto the spot and back after the hold.
**Depends on:** S1.
**Touches:** `say_point.rs` (look words), `overlay_raster/` (dimming plate
with a rounded hole), `focus_zoom.rs` (a target override: a `SourcePoint`
held for the mark's hold, then handed back to the pointer follow or 1×).
**Done when:** unit tests: the highlight hole lands on the same rect on both
legs; the zoom target hands back to the prior state (on or off); a scene
change during the hold keeps the zoom only if the new scene shows the same
screen.
**Prove it:** the S1 recording check with "zoom in on this": the corner
pattern's scale in the extracted frame is about 2× the unzoomed one, and
back to 1× after the hold.

## Slice S4 — Name it: words on screen, macOS

**Goal:** "the error at the bottom", "the Save button", "line 40" mark the
one matching place on the screen.
**Depends on:** S1, plan 278 F1's screen side (`screen_frames.rs`).
**Touches:** `say_point.rs` (name and place grammar), `say_point_match.rs`
(new, pure: matching, scoring, the one-clear-winner rule, box to source
fractions), `say_point_ocr.rs` (new; `VNRecognizeTextRequest` through
`objc2`, fed the frame's `CVPixelBuffer` by `initWithCVPixelBuffer:options:`
as `camera_effect_metal.rs:410-418` does; on demand, one at a time, a 300 ms
budget, warm-up on enable). The frame comes from
`screen_frames::read_latest_screen` (plan 278 F1's screen side)
(the newest admitted frame, never a hidden one). No Swift.
**Done when:** matcher table tests with OCR fixtures (JSON word boxes from
real screenshots of a terminal, VS Code, a browser and Finder) pass: right
box, place words, pointer tie-break, no mark on two equal matches, no mark
under the floor; the OCR adapter test reads a checked-in 1080p PNG of a
terminal error and finds "error" within 300 ms on the Mac CI runner; a test
proves a zero-copy frame (empty `bytes`, a pixel buffer) is read without a
CPU copy.
**Prove it:** a fixture app (the smart-scenes fixture apps draw text) shows
"Save" and "Deploy" buttons at known spots; `test.point.utterance "the
deploy button"`; the recorded frame has the ring on Deploy, not Save. A
second utterance "the frobnicate button" leaves no ring and emits
`point.notFound`.
**Out of scope:** accessibility trees, words not on screen.

## Slice S5 — Windows and Linux: pointer phrases and names

**Goal:** the S1 to S4 behaviour on Windows and Linux, and the mark on
the Windows D3D11 path.
**Depends on:** S4, plan 269 S6 (the pointer samplers), plan 278 F1's
screen side (`screen_frames.rs`, the D3D11 readback), plan 278 F3a
(`ml_runtime.rs`) and plan 278 F3b (`model_store.rs`).
**Touches:** `say_point_ocr.rs` (`cfg(windows)`: `Windows.Media.Ocr` via the
`windows` crate, fed a `SoftwareBitmap` from the bytes 278 F1's screen side reads off the
`d3d11_frame_store` texture once per phrase; `cfg(linux)`: PP-OCRv5 on
278 F3a's runtime (`ml_runtime.rs`), models from 278 F3b's `model_store.rs` per D7),
`windows_d3d11_session.rs` (the mark layer between the scene and the
banners), the honest Wayland line.
**Done when:** the Windows and Linux CI jobs compile and run the adapter
tests on the checked-in PNG; Linux reads it under 400 ms on the CI runner;
a Windows test proves a D3D11-only frame is read; the Windows D3D11 draw is
pinned by a test like `windows_html_banner_draws_its_latest_frame_on_each_leg`.
**Prove it:** the S4 smoke on a Windows box and on Warchief (X11 session
for pointer phrases, Wayland for names only), or a stated reason it could
not run.

## Slice S6 — On-device hearing

**Goal:** the feature hears without the gateway: free and offline.
**Depends on:** S1, plan 278 F5 (`local_stt`).
**Touches:** `say_point.rs` (take transcript parts from `local_stt` as well
as from the gateway stream, one grammar for both), `captions.rs`
(`sync_listen_for_point` prefers `local_stt` when it is ready and opens no
gateway lease then), the D5 gate (voice is free where `local_stt` is ready;
macOS 25 and older keep the gateway and Premium). No engine, model, Swift glue or runtime
here: `SpeechAnalyzer` on macOS 26+ and the Linux/Windows model, its
download and its CPU budget are plan 278's. This plan states what it needs
from 278: English pointing phrases, partial results under 1 s, and word
times where the engine has them (macOS `audioTimeRange`; Windows and Linux
F5's Zipformer, `timing: exact` or `timing: estimated`, see Risks).
**Done when:** with 278 F5's `local_stt` faked in tests, the grammar fires on
its `Words` events and uses their times when marked `timing: exact` and the
position estimate when `timing: estimated`;
a test asserts no gateway lease while `local_stt` is ready, and voice needs
no Premium then while the gateway path still does.
**Prove it:** the S1 smoke with a WAV fixture of the S1 phrases played into
the fixture microphone instead of `test.point.utterance`, on a Mac and on
Warchief; `pnpm perf:gpui` with listening on, within 278's budget.
**Out of scope:** the engine and models (plan 278); moving captions to
`local_stt` (278's call).

## Slice S7 — Accessibility names (later)

**Goal:** "the Save button" finds buttons that are icons with a label, and
finds exact control bounds, from the app's accessibility tree.
**Depends on:** S4.
**Touches:** `say_point_ax.rs`: macOS `AXUIElementCopyElementAtPosition` and
a bounded walk of the front window (needs the Accessibility grant: a new
prompt, so only on the user's click in the popover); Windows UI Automation
(no grant); Linux AT-SPI over D-Bus (X11 only; Wayland gives no screen
coordinates).
**Done when:** the matcher takes accessibility names as candidates beside
OCR words; fixture trees in tests.
**Prove it:** the S4 smoke with an icon-only button that has an
accessibility label.

## Slice S8 — Research spike: finding things with no words

**Goal:** numbers for "the red one", "the failing test", "that icon".
**Depends on:** S4.
**Steps:** on 50 labelled screenshots from the owner's streams, measure
(a) a small on-device GUI grounding model (UGround-V1-2B or GUI-Actor-2B,
both Qwen2-VL-2B based: 78 to 87 % on ScreenSpot, 27 % on the harder
ScreenSpot-Pro; check each licence on its model card) through llama.cpp or
MLX on an M-series Mac and on Warchief: accuracy, seconds per query, memory,
download size; (b) a cloud vision model through the gateway: accuracy,
latency, cost per call. Moondream 3's licence forbids hosting it as a
service but allows use in an app; Moondream 2 is Apache 2.0.
**Done when:** a report in `docs/acceptance/` with the table and a
recommendation; per D8 nothing ships from it until the owner decides again
on the numbers.
**Prove it:** the report itself; no app change.

## Slice S9 — One build and one smoke on main

**Goal:** prove the merged S1 to S4 in the real app once.
**Steps:** build the GPUI app from main; run the S1, S3 and S4 smokes as one
`pnpm smoke:say-it-see-it` (new, macOS, part of `smoke:recording-studio`
once stable): debug app, isolated profile, fixture app with known buttons,
`test.focusZoom.pointer`, scripted utterances, record and stream to a local
FFmpeg RTMP sink, read the ring from the recording, the sink and a Clips
save; Hide screen mid-mark leaves no ring in any of them; `pnpm perf:gpui`
on and off.
**Done when:** all green, and the owner tries it by eye on a real stream
("look at this" over code, "the error at the bottom" after a failed build).

## Review changes

Neon's cross-model review, its follow-up and its re-review (PR 3273, 2026-12-20), each
finding checked against `origin/main` `44d310486`:

| Finding                                                                                              | Verified                                                                                                       | Change                                                                                                           |
| ---------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| S2 named `app/shell.rs` for the foot row                                                             | Yes: `studio-stage-foot` is `screens/studio/mod.rs:1061-1074`; only the chip is in `shell.rs:3445`             | S2 Touches names both, plus `main.rs` install and the palette                                                    |
| A "Swift bridge" that does not exist; §3 and S4 disagreed                                            | Yes: no `.swift` in `crates/videorc-backend`                                                                   | S4 is `objc2` `VNRecognizeTextRequest`; any Swift (`SpeechAnalyzer`, `RecognizeTextRequest`) is plan 278's glue  |
| macOS zero-copy frames have empty `bytes`; Windows D3D11 frames are a texture in `d3d11_frame_store` | Yes: `preview_screen.rs:8964-8983`; `:848, 1089, 1572`                                                         | OCR reads through plan 278 F1's screen side; pixel buffer straight into Vision; one D3D11 readback per phrase    |
| Point alone never opens the listen-only stream                                                       | Yes: callers at `captions.rs:4114`, `cohost.rs:10968` only                                                     | S1 adds `sync_listen_for_point` with `marker_audio_owned`'s gates                                                |
| S1 should defer D3D11                                                                                | Agreed                                                                                                         | D3D11 mark layer moved to S5                                                                                     |
| sherpa-onnx runs Moonshine offline over VAD chunks, no token times                                   | Accepted (it is the offline recognizer there)                                                                  | S6 no longer promises word times on Linux/Windows; the model choice is plan 278's, with the requirement stated   |
| CPU budget for a 123M model unverified                                                               | Agreed                                                                                                         | Budget moved to plan 278's measurement                                                                           |
| Bare "okay" clears marks mid-sentence                                                                | Agreed                                                                                                         | Dropped; "never mind", "clear that"                                                                              |
| Two ONNX Runtimes (`ort` and sherpa-onnx's)                                                          | Agreed                                                                                                         | One runtime and one downloader from plan 278                                                                     |
| Shared `ort`, downloader and `local_stt` across plans                                                | Agreed                                                                                                         | Moved to plan 278; this plan depends on it                                                                       |
| Follow-up: 278 F1 is camera-only, not a screen reader                                                | Yes (278 `7c9247db6`, F1 touches `camera_frames.rs` only)                                                      | 278 F1 gained its screen side (`screen_frames.rs`, 278 `1b3dc0c30`); S4/S5 cite it                               |
| Follow-up: name 278's slices                                                                         | Agreed                                                                                                         | S4 F1 screen side; S5 F1 screen side, F3a (`ml_runtime.rs`), F3b (`model_store.rs`); S6 F5 (`local_stt/`)        |
| Re-review: stale "still to come" notes; F3 split into F3a and F3b                                    | Yes (278 `1b3dc0c30`: `screen_frames.rs`, F5's streaming Zipformer, F3a `ml_runtime.rs`, F3b `model_store.rs`) | Stale notes and the fallback read removed; S4/S5 cite `screen_frames.rs`, S5 F3a and F3b, S6 F5's `timing` marks |

## Sources

- Apple SpeechAnalyzer latency and word times:
  https://github.com/expo/exact/issues/2171 ,
  https://github.com/scosman/Biscotti/pull/131 ,
  https://rohitraj.tech/notes/apple-speechanalyzer-vs-whisper-on-device-stt-2026
- Moonshine v2 streaming (MIT; considered, not used: plan 278 F5 picked a streaming Zipformer) and sherpa-onnx (Apache 2.0):
  https://arxiv.org/html/2602.12241v1 , https://pypi.org/project/sherpa-onnx/
- Vision OCR timings and the macOS 27 stall:
  https://github.com/duongductrong/Snapzy/issues/847 ,
  https://github.com/sw33tLie/macshot/issues/439
- OCR engines compared, RapidOCR and PP-OCRv5 ONNX licences:
  https://github.com/rapidai/rapidocr ,
  https://huggingface.co/monkt/paddleocr-onnx ,
  https://note.com/mute_quince5942/n/n8bd0581a66fe?hl=en
- GUI grounding: https://huggingface.co/osunlp/UGround ,
  https://microsoft.github.io/GUI-Actor/ ,
  https://arxiv.org/html/2509.26539v1 (Ferret-UI Lite),
  https://www.perea.ai/research/gui-grounding-models-2026
- Moondream licences: https://news.ycombinator.com/item?id=45391444 ,
  https://www.orcarouter.ai/blog/molmo3-4b-vs-moondream-3
- Prior art: https://www.incredible.one/blog/ai-that-can-see-your-screen
  (Copilot Vision), https://www.voiceos.com/blog/ai-that-can-see-your-screen ,
  https://mjtsai.com/blog/2026/12/18/skydive/ ,
  https://clearcapture.pro/features/video-annotations
