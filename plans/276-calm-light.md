# Plan 276: Calm light, breathe with the Ring light before Go Live

> **Executor instructions**: this is a plan. Nothing here is built. Work the
> slices in [Slices](#slices) in order, one draft PR per batch (the
> `AGENTS.md` rules apply: drafts first, push when the batch is done, a few
> minutes between merges). Each slice has its own "Done when" and "Prove
> it". Read [STOP conditions](#stop-conditions) before each slice. Every
> decision in [Owner decisions](#owner-decisions) is settled as a default
> (the owner did not choose; see there); build to it until the owner says
> otherwise (all are reversible).

## Status

- **Asked by** the owner on 2026-12-20: one of four ideas picked from "10
  crazier things only Videorc could invent" (round 2, idea 8), "lets plan
  out these 4". W44.
- **State:** PLANNED 2026-12-20. No product code. Decisions D1 to D9 are
  defaults: the owner closed the Live page without answering its questions
  (Q7 to Q12), so each takes the recommended answer.
- **Base:** `origin/main` `44d310486` (2026-12-20).
- **Reviewed** 2026-12-20 by Neon (cross-model, PR #3272 comment
  `7892656773`, NEEDS CHANGES). Every finding was checked against
  `origin/main` `44d310486` and taken; see
  [Review (Neon, 2026-12-20)](#review-neon-2026-12-20).
- **Depends on plan 278, Camera vision foundation** (written by the B-cam
  thread, plan 277; PR #3275) for every shared camera-vision piece. This
  plan brings none of its own. By 278's slice IDs:
  - C1 needs nothing from 278.
  - C2 needs **278 F1 camera side** (`camera_frames.rs`, the zero-copy frame reader:
    CPU `Bgra8` bytes or a `RetainedPixelBuffer`) and **278 F2**
    (`camera_face` on macOS, Vision landmarks).
  - C4 needs **278 F4** (`camera_face` on Windows and Linux: YuNet, which
    278 D1 **bundles in the app**, about 230 kB, no download), on **278
    F3a**'s one `ort` runtime (`ml_runtime.rs`; Calm light needs
    nothing from F3b's model store).
- **Route:** Claude Hub Opus for C1 to C3 (UI and the pulse reader);
  Neon reviews each PR (cross-model).
- **Builds on** the Ring light (plan 263, built: `crates/videorc-app-core/src/ring_light/`,
  `apps/videorc/src/ring_light/`), the camera frame store and effect stage
  (plan 258, `crates/videorc-backend/src/preview_camera.rs`,
  `camera_effect_stage.rs`), the Go Live dialog (`apps/videorc/src/screens/go_live/mod.rs`)
  and the Starting soon countdown (plan 268, `apps/videorc/src/screens/studio/takeover.rs`).

## The user problem

The minute before Go Live is the worst one. The heart races, the breath gets
short and high, and the first two minutes of the show sound rushed. Streamers
know the fix (slow breathing, a longer breath out) but nothing in the studio
helps them do it, and a phone timer means looking away from the setup.

Videorc already has a large, soft light right in front of the creator's
face: the Ring light. It can pace a breath without a single word on screen.
And the camera is already pointed at the face, which is enough to read a
pulse from the tiny colour changes of the skin (remote photoplethysmography,
rPPG), with no watch and no strap.

## What the creator gets

1. **Breathe with the light.** In the Go Live dialog: "Take a calm minute
   first". The Ring light slowly brightens as you breathe in (4 s) and
   softens as you breathe out (6 s), six breaths a minute. A small pacer in
   Videorc's own window shows the same rhythm with the words "Breathe in" /
   "Breathe out", for anyone without a Ring light or looking away from the
   screen edge. One minute by default; 2 or 3 if you want.
2. **It reads you, quietly** (C2 onward). If your camera is on, Videorc
   reads your pulse from your face while you breathe. You see words, not a
   chart: "Reading…", "Settling", "Steady". When the minute ends, the card
   says "You've settled. Ready when you are." with Go Live right there. If
   it cannot read you (too dark, moving, no face, camera off), it says why
   in one line and keeps being a plain breathing guide. It never blocks Go
   Live.
3. **Nothing of it is captured.** The pulse never leaves the computer, is
   never saved, never in a recording, a log, a stream, Sidekick, an agent,
   the Phone remote or Videorc Cloud. The Ring light stays out of Videorc's
   own screen capture as it does today (macOS, Windows; on Linux it shows in
   a capture of that screen, as the Ring light already says).
4. **Optionally during** (C5): run it under the Starting soon countdown, and
   while live keep the pacer in the status bar only (the light holds still,
   so viewers never see your face slowly brighten and dim).

It is a breathing guide that a pulse helps. It is never a health product:
no diagnosis, no "heart rate monitor", no stress score.

## What exists today (reused)

| Piece                                                                                                   | Where                                                                           | Used for                                                               |
| ------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------- | ---------------------------------------------------------------------- |
| Ring light model: settings, state machine, `Look`, `FlashLimiter`, auto-on                              | `crates/videorc-app-core/src/ring_light/`                                       | Calm light drives the brightness inside `Look`; the model is untouched |
| Ring light controller, `Presenter` trait (`show(display, look, lit)`, `fade_out`, `read_back`)          | `apps/videorc/src/ring_light/mod.rs:175-217`                                    | C1 adds one call: a brightness scale per tick                          |
| macOS presenter: Core Animation layers in a click-through `NSPanel`, out of SCK capture via the filter  | `apps/videorc/src/ring_light/macos.rs`                                          | Opacity changes inside a `CATransaction`, no new panel                 |
| Windows presenter: layered popups, `WDA_EXCLUDEFROMCAPTURE`, "lit or clear is the constant alpha alone" | `apps/videorc/src/ring_light/windows.rs:1-20`                                   | The breath is the constant alpha: no new bitmap per tick               |
| Linux presenter: GPUI layer-shell or X11 windows with an opacity fade                                   | `apps/videorc/src/ring_light/linux/view.rs`                                     | The breath reuses the fade's opacity path                              |
| Ring light popover, status bar chip, ⌘K, smoke commands `ring-light-set` / `ring-light-state`           | `apps/videorc/src/ring_light/ui.rs`, `apps/videorc/src/smoke/windows.rs:58-101` | C1's entry point and its proof                                         |
| Camera frame store (depth 1, `latest()`, capture time per frame) and the effect stage                   | `preview_camera.rs:776-800`, `frame_store.rs:565-731`, `camera_effect_stage.rs` | C2 reads frames from the store, never from the capture thread          |
| Plan 278: F1 camera side frame reader, F2/F4 `camera_face`, F3a `ort` runtime (YuNet bundled)           | plan 278 (Camera vision foundation)                                             | C2's face box and frame access; C4's Windows and Linux face box        |
| Fixture camera (`VIDEORC_FIXTURE_CAMERA`, refused in packaged builds)                                   | `camera_fixture.rs`                                                             | C2's smoke: a fixture with a known pulse                               |
| Go Live dialog and its view model                                                                       | `screens/go_live/mod.rs`, `videorc_app_core::livestream::golive`                | C1's "Take a calm minute first"; C3's "settled" line                   |
| Starting soon countdown                                                                                 | plan 268, `studio::countdown`                                                   | C5 runs Calm light under it                                            |
| `pnpm perf:gpui`, `pnpm smoke:ring-light`, `pnpm smoke:ring-light:linux`                                | `scripts/`                                                                      | Every slice's cost and capture proof                                   |

**New:** a pure pacer and session model (`videorc-app-core/src/calm_light/`),
the Calm light card and pacer (`apps/videorc/src/calm_light/`), a backend
pulse reader (`crates/videorc-backend/src/calm_pulse/`: skin patches from
278's face landmarks, skin mean, POS, spectrum, quality; no face detector
and no ML runtime of its own) with `calm.pulse.start` / `calm.pulse.stop` and a
`calm.pulse` event, a fixture pulse for the smoke.

## What the user sees

### Where it starts (D3)

- **Go Live dialog**: a quiet secondary button above the destinations,
  "Take a calm minute first". It closes the dialog into the Calm light card
  under the Preview; the card ends with a Go Live button that reopens the
  dialog as it was. Hidden while Go Live is preparing or starting.
- **Ring light popover**: a row "Calm light" with a Start button.
- **⌘K**: "Start Calm light", "Stop Calm light".
- **Global shortcut**: an unset action "Start or stop Calm light" in
  Settings, Shortcuts (like Ring light's).

### The Calm light card

Under the Preview, in the stage foot row next to Ring light (plan 263's
place), a 320 px card (kit `Popover` recipe, opening below so the Preview
stays in view):

- The pacer: a ring that grows over the breath in and shrinks over the
  breath out (kit tokens, monochrome, no gradient show), with "Breathe in" /
  "Breathe out" under it, and the time left ("0:42").
- Length: a toggle group 1 min, 2 min, 3 min (default 1).
- From C3, one status line: "Hold still for a moment…" (the first 15 s),
  then "Settling" / "Steady", or the honest reason it cannot read: "Too dark
  to read your pulse.", "Keep your face in view.", "Hold still to read your
  pulse.", "Turn on your camera to read your pulse." Never a red alert.
- From C3, "Show my pulse" (switch, off, D2): the number, small, beside the
  status word. Never on a chart, never kept.
- At the end: "You've settled. Ready when you are." (or "Nice. Ready when
  you are." when nothing could be read) and **Go Live** (primary) and
  **Another minute**.
- Stop: the card's × or Escape. The light goes back to how it was.

### Status bar

While a session runs on any page: a "Calm light 0:42" chip; a click opens
the card. While live (C5, D4): the chip shows the pacer as a small growing
and shrinking dot and nothing else.

### Words (for `docs/ui-copy.md`)

- Feature name **Calm light**, sentence case. Glossary (`CONTEXT.md`):
  "**Calm light**: a guided slow breath before Go Live, paced by the Ring
  light, that may read the creator's pulse from the camera to say when they
  have settled. The pulse is never saved or sent. _Avoid_: heart rate
  monitor, stress test, biofeedback (in UI copy)."
- First use of the pulse (C3) asks once: "Read your pulse from the camera
  while you breathe? It stays on this computer and is never saved." Buttons
  **Read my pulse** and **Just breathe**. Changeable in Settings, General.
- Never: "heart rate monitor", "stress", "anxiety", "health", a diagnosis,
  a number in red, or any claim that it lowers anything.

## How it works

### The breath (C1, all in the app)

- **Pace (pure, app-core `calm_light/pace.rs`):** `breath_at(elapsed, pace)
-> Breath { phase: In | Out, progress: 0..1, level: 0..1 }`. Default pace
  4 s in, 6 s out (6 breaths a minute, the longer breath out the evidence
  favours, [Evidence](#evidence-for-the-breath)). `level` follows an eased
  sine over each half so the light never steps. Unit-tested at the
  boundaries and for drift over 3 minutes (no accumulated error: computed
  from the session start, never by summing ticks).
- **Session (pure, `calm_light/session.rs`):** `Idle → Preparing (C3: 15 s
steady light, reading) → Breathing → Done`, with the length, the start
  time, and what the Ring light was before (off, or on with its settings),
  restored at the end or on stop.
- **The light:** while a session runs, the Ring light controller multiplies
  `Look::brightness` by `0.55 + 0.45 × level` (D6: the dim end is 55 % of
  the creator's own brightness, so the face never goes dark on camera). The
  controller ticks at 20 Hz (the breath is 0.1 Hz: 20 steps a second is
  smooth; 60 would only cost more). A new `Presenter::set_scale(f32)`
  method with a default that calls `show` again; each platform overrides it
  with the cheap path:
  - macOS: `self.light.setOpacity(scale)` on the container layer, the one
    property `set_lit` already animates (`macos.rs:819-827`), inside a
    `CATransaction` with actions disabled. The gradients' `CGColor`s, where
    the EDR `gain` is baked (`macos.rs:237-249`, `:691-728`), are never
    rebuilt per tick. On a standard screen opacity scales the light exactly.
    On an EDR screen the container's opacity blends the extended colours
    with what is under the panel, which should dim smoothly too, but this is
    unproven: C1's prove-it includes a by-eye check on an XDR display, and
    if it steps or clips, the breath on EDR screens caps the scale's top at
    standard white (no boost while breathing) rather than rebuilding
    colours 20 times a second.
  - Windows: `UpdateLayeredWindow` with only the blend's constant alpha
    (null source and size), as the presenter already does for lit/clear.
    C1 adds the current constant alpha to the presenter's `read_back`
    (`windows.rs:520-545` reports style and capture affinity today, not the
    alpha), so a smoke can read the breath.
  - Linux with a compositor (layer shell, X11 ARGB): the view's existing
    fade opacity; GPUI redraws the ring window at 20 Hz while breathing.
  - Linux X11 without a compositor: solid strip windows with no alpha. The
    breath there varies the strips' colour luminance inside `LightView`
    (the same RGB scaled toward black: a cheap redraw), and never the band
    width: `frame_for` keys the strip frame on `(band_pixels, edges)`
    (`linux/mod.rs:463-482`) and any change closes and reopens all four
    X11 windows (`:504-550`), which at 20 Hz would thrash and flicker. A
    test pins that a breathing tick leaves the frame equal.
- If the Ring light was off, Calm light turns it on for the session (on the
  screen Ring light would pick) and off at the end. If the Ring light is
  unavailable (GNOME Wayland, a refused panel), the card's pacer runs alone
  with the line "The Ring light isn't available here, so follow the circle."
- The `FlashLimiter` is untouched: a 0.1 Hz change is not a flash. Reduce
  Motion keeps the light's breath (it is light, not motion) and stops the
  card's ring from scaling (it fills instead).

### The pulse (C2 backend, C3 app)

One reader, in the backend, because the frames are there. It never touches
the capture thread or the effect stage.

1. **Frames.** A `calm_pulse` worker thread, started by `calm.pulse.start`,
   reads the camera's `FrameStore::latest()` at the camera's own rate and
   skips a frame it has already seen (by capture time). It reads what the
   store holds: with a background effect on, that is the processed frame,
   whose person pixels are the camera's own (plan 258 keeps the person and
   blurs the room); the stage's cover state (`CameraBackgroundStageState`)
   marks those seconds unreadable. So the reader never asks for raw frames
   and plan 258's D2 promise is unchanged.
   - **What a stored frame holds.** `PreviewCameraPixelFormat` has only
     `Bgra8` (`preview_camera.rs:587-589`): the capture converts NV12 and
     UYVY to BGRA when it makes a CPU copy (`:9340-9352`). Under macOS's
     default zero-copy path, and whenever the effect stage takes the buffer,
     the stored frame's `bytes` are **empty** (`:9295-9313`;
     `camera_effect_stage.rs:226`, `:1018`) and the pixels live only in the
     `RetainedPixelBuffer` (a BGRA `CVPixelBuffer`). So the reader goes
     through **278 F1 camera side's frame reader** (`camera_frames.rs`), which hands it either
     the CPU `Bgra8` bytes or a locked view of the `RetainedPixelBuffer`
     (`CVPixelBufferLockBaseAddress`, read-only, unlocked before the next
     frame), and never forces the capture to copy.
2. **Face box and landmarks** (≤ 5 times a second, on the worker): plan
   278's `camera_face`. On macOS (**278 F2**) it runs Vision's
   `VNDetectFaceLandmarksRequest` on the `CVPixelBuffer` itself (no copy);
   on Windows and Linux (**278 F4**, C4) the YuNet model bundled in the app
   on **278 F3a**'s `ort` runtime, which gives the box and five landmarks
   (eyes, nose tip, mouth corners). If F3a reports the runtime unavailable
   (a missing or broken ONNX Runtime library, with its named reason), the
   reader reports `noReading` with reason `unavailable` and the breath runs
   on. Calm light adds no detector, no model and no runtime. Between detections the box
   is smoothed (EMA) and held.
3. **Skin patches:** forehead and both cheeks, placed from the landmarks
   (Vision's contours on macOS; from YuNet's eyes and mouth corners on
   Windows and Linux), each pixel kept only inside a loose YCbCr skin range
   (drops hair, glasses rims, eyebrows).
4. **One number per channel per frame:** the mean R, G, B over the patches,
   sampled from the BGRA pixels on a ≤ 128 px grid (every nth pixel of the
   patch, read in place). Under 0.3 ms a frame.
5. **Signal:** the means resampled to an even 30 Hz by capture time; POS
   (Wang et al. 2017: temporal normalisation, projection on the plane
   orthogonal to skin tone, 1.6 s overlap-add); band-pass 0.7 to 3.0 Hz (42
   to 180 per minute), which removes the breathing light's own 0.1 Hz
   change. It does **not** remove what a real webcam does about that change:
   auto-exposure and auto-white-balance often hunt in discrete steps at 1
   to 2 Hz when the light moves by tens of percent, and those steps land
   inside the pulse band. Hence the step gate in 6, the steady-light
   baseline first (the session's first 15 s), and C2's real-face check with
   the light breathing.
6. **Pulse and quality**, once a second over the last 12 s: Welch spectrum,
   the peak, and an SNR (power near the peak and its harmonic against the
   rest of the band). Gates: face found in ≥ 90 % of the window, head
   movement under a limit, patch brightness in range, no exposure or
   white-balance step (a frame-to-frame jump in the patch mean or the
   G/R ratio beyond a limit marks that second unread), SNR over a
   threshold calibrated in C2. A failed gate gives a reason, never a
   number. A median of the last 5 readings smooths it.
7. **Out:** `calm.pulse` events, once a second, only to the app's own
   socket: `{ state: "warming" | "reading" | "noReading", perMinute?,
trend?: "falling" | "flat" | "rising", reason?: "dark" | "noFace" |
"moving" | "noCamera" | "covered" | "unavailable" }`. `perMinute` is rounded and sent
   only while `state = reading`.
8. **Settled** (app-core, pure): the first 15 s with the light steady give a
   baseline; "Steady" when the last 20 s are within ±3 of each other, or
   when they sit ≥ 5 under the baseline. This is a soft word, not a
   measurement claim, and it never gates Go Live.

### Privacy, as code rules

- The pulse lives in two places: the worker's rolling buffers (12 s of
  three means, overwritten) and the app's last event. Both are dropped on
  stop. Nothing is written to disk, `app_settings`, the session timeline,
  the recording's metadata or Library.
- **Logs:** the reader logs start, stop and the count of seconds read or
  unread by reason; never a per-minute value. A unit test scans the log
  lines a fixture run writes for digits after "perMinute".
- **Surfaces:** `calm.pulse.*` and the `calm.pulse` event are in no remote
  allowlist (`remote_control.rs`, `remote_lan*.rs` `LAN_EVENTS`), no MCP
  tool, no Sidekick context, no agent look, no cloud call. A test pins each
  allowlist without them, like the other leak arguments (`docs/agents-mcp.md`).
- **Camera:** Calm light never opens the camera. It reads only a camera the
  Studio already runs (D7); with none it is a plain breathing guide.
- **Consent:** the first-use question above; "Just breathe" never starts
  the reader.
- **Diagnostics and crashes:** the reader's buffers are never in a support
  bundle, `diagnostics.*` answer or debug route; C2 checks what the app's
  crash reporting sends and confirms it carries no heap contents (or keeps
  the buffers out of it), so a crash cannot carry them off the computer.

### Law and claims

- **Not a medical device.** The FDA's general wellness guidance (revised
  2026-01-06) leaves alone low-risk products meant only for general
  wellness, including ones that estimate a physiological value, when the
  claims stay wellness ones. Our copy says "breathe" and "settled", never a
  condition. The EU MDR reads the same way for software with no medical
  purpose. No claim it lowers anything.
- **Health data.** A pulse is "consumer health data" under Washington's My
  Health My Data Act and special-category data under GDPR. Videorc never
  receives it (nothing leaves the device), and the opt-in plus "never
  saved" keeps it to what the creator asked for. Owner to confirm with
  counsel before C3 ships (STOP), with this checklist:
  - MHMDA defines "collect" broadly (it includes accessing, inferring and
    any processing), so even purely local processing may need a separate
    **Consumer Health Data Privacy Policy** linked from the app and the
    site, not only the in-app opt-in.
  - GDPR Art. 9 and Art. 25: local, short-lived processing with no access
    by Videorc and no telemetry is the privacy-by-design case, provided
    crash dumps and support bundles cannot carry the buffers (the rule
    above).
- **Patents.** POS and CHROM come from Philips Research (de Haan, Wang).
  Philips family EP3402402A1 / US20200178809A1 / US11191489B2 (inventors
  include Wang and de Haan, priority 2016-01-15, running to about 2036) is
  real; whether its claims, or Philips' broader CHROM and rPPG patents,
  cover our use of POS is for counsel. **Check before C2 merges** (STOP).
  The reader sits behind a `PulseMethod` trait with a GREEN-channel method
  (Verkruysse 2008, the plain public baseline) as the fallback, so a patent
  answer changes one line. GREEN is weaker: it loses POS's rejection of
  light and motion changes, which matters most while the Ring light
  breathes. If counsel blocks POS, C2 recalibrates its accuracy gate for
  GREEN and C3's copy reads the pulse only in the steady-light first 15 s.
- **Licences we will not use:** rPPG-Toolbox (Responsible AI Licence, which
  forbids using it or its models to infer health conditions), pyVHR (GPL-3),
  and any deep rPPG model trained on UBFC-rPPG, PURE or similar research
  datasets (their terms are research-only or unclear). No new paid service.
  The only model is plan 278's YuNet (MIT, about 230 kB) on Windows and
  Linux, bundled in the app (278 D1, F4): nothing is downloaded for Calm
  light, on any platform. Its MIT notice goes into
  `THIRD_PARTY_NOTICES.md` by hand (there is no automated licence
  allowlist: `pnpm audit:rust` checks advisories only,
  `scripts/audit-rust.mjs:76-90`). 278 owns that entry.

## Platforms

|                          | macOS                         | Windows (GPUI)                                       | Linux X11, wlroots, KDE                                   | Linux GNOME Wayland            |
| ------------------------ | ----------------------------- | ---------------------------------------------------- | --------------------------------------------------------- | ------------------------------ |
| Breathing light (C1)     | yes, out of Videorc's capture | yes, out of every capture (`WDA_EXCLUDEFROMCAPTURE`) | yes; shows in a capture of that screen (said in the card) | no Ring light: the pacer alone |
| In-window pacer (C1)     | yes                           | yes                                                  | yes                                                       | yes                            |
| Pulse (C2 / C4)          | C2, 278's Vision landmarks    | C4, 278's YuNet (box and 5 landmarks)                | C4, 278's YuNet (box and 5 landmarks)                     | C4, same                       |
| Under the countdown (C5) | yes                           | yes                                                  | yes                                                       | pacer only                     |

The Electron app gets nothing (retired for Mac and Linux).

## Performance budget

Measured with `pnpm perf:gpui` on the owner's Mac at 1080p30 recording, and
on Warchief for Linux, before and after each slice:

| Part                                  | Budget                                                          | Why it fits                                                    |
| ------------------------------------- | --------------------------------------------------------------- | -------------------------------------------------------------- |
| Breath tick, 20 Hz, macOS and Windows | < 0.2 % of a core                                               | one opacity or constant-alpha change; no draw                  |
| Breath tick, Linux                    | < 1 % of a core, no dropped Preview frames                      | the ring window redraws 20 times a second while breathing only |
| Skin means, 30 fps                    | < 0.3 ms a frame                                                | ≤ 128 px grid over three patches, read in place (no copy)      |
| Face landmarks, 5 Hz                  | < 8 ms each, on the worker                                      | 278's `camera_face`: Vision on the Neural Engine; YuNet 230 kB |
| POS + spectrum, 1 Hz                  | < 1 ms                                                          | 360 samples                                                    |
| Total while reading                   | < 2 % of a core, no change in camera fps or the compositor tick | gated in C2/C4                                                 |
| While not running                     | zero                                                            | no thread, no tick                                             |

The reader runs only during a session. During a live show (C5) it stays off
unless the creator starts a session.

## Evidence for the breath

Slow breathing under 10 breaths a minute is linked with higher heart-rate
variability and lower self-reported arousal and anxiety in healthy people
(Zaccaro et al. 2018, a systematic review of 15 small studies). Breathing
near 6 a minute is "resonance" breathing (Lehrer and Gevirtz 2014). Balban et
al. 2023 (108 people, 5 minutes a day for a month) found exhale-weighted
cyclic sighing improved mood more than mindfulness. The effects are modest
and short-term, which is all Calm light promises: a calmer start.

## How well can a webcam read a pulse (honest)

- **Good case:** still face, steady light, lighter skin: classic methods
  like POS reach 2 to 4 per minute mean error on lab sets.
- **Darker skin:** Nowara et al. 2020 (meta-analysis, Fitzpatrick I to VI)
  saw error rise to 13.6 per minute for type VI across all methods; more
  light narrows the gap (Behavior Research Methods 2026). The Ring light
  helps here, and the quality gate must say "can't read" rather than guess.
  C2's calibration needs testers across skin tones before C3 ships (STOP).
- **Talking, moving, nodding:** error grows fast. Before Go Live the creator
  is still, which is the method's best case; during a live show it is the
  worst, which is why C5 keeps the reader off while live.
- **Research-grade, not planned:** heart-rate variability from a 30 fps
  webcam, respiration from the pulse, and "are you breathing with it"
  detection. Listed under [Later](#later-research-not-planned).

## Risks and unknowns

- **The breathing light shows on the face.** Before Go Live nobody sees it;
  while recording or live it does (D4), so the light holds still then,
  except under the countdown's takeover (C5).
- **Camera auto-exposure and white balance** follow the breathing light.
  The light's 0.1 Hz is out of the pulse band, but real webcams step AE and
  AWB at 1 to 2 Hz when the light changes by tens of percent, and those
  steps sit inside it. The step gate drops those seconds, the baseline is
  read with the light steady, and C2's real-face check runs with the Ring
  light breathing (not only a synthetic ramp). If that check fails, the
  reader reads only in the steady first 15 s and the breath runs with no
  reading (a constant in `session.rs`).
- **EDR breathing on macOS** may step or clip (see the breath); C1 checks
  on an XDR display and caps at standard white while breathing if needed.
- **Screen PWM flicker or a 50/60 Hz room light** can alias into the band.
  The spectrum quality gate catches a steady alias peak only partly; C2
  tests under the owner's desk lamp and a dimmed laptop screen.
- **A wrong "Steady"** is harmless (a word before Go Live) but must never
  read as a measurement. Copy review in C3.
- **Patent and law** checks above, both STOP gates.
- **Plan 278 timing.** C2 and C4 wait for 278's pieces. If 278 slips, C1
  still ships alone (it needs nothing from 278), and C2 waits rather than
  bring a second face detector, runtime or frame reader.

## Out of scope

- Any number on stream, in a recording, in Library or in a report.
- Breathing during a live show with the Ring light (D4) and any nudge while
  live ("you're racing").
- A pulse from a watch or strap (HealthKit, BLE). A later plan if wanted.
- Remote, Phone remote, Stream Deck and MCP control of Calm light.
- Talk-show guests (their camera is in the cloud room).

## Owner decisions

**Defaults, not owner choices.** The Live page "Plan: Calm light" asked D2,
D3, D4, D6, D7 and D8 as Q7 to Q12 on 2026-12-20; the owner dismissed it
without answering. Each takes the recommended answer below as the plan's
default. D1, D5 and D9 were never asked and are defaults too. The owner did
not choose any of them; each is a constant or a setting, so any can change
later without reworking a slice.

| Asked as | Decision | Default taken                            |
| -------- | -------- | ---------------------------------------- |
| Q7       | D6       | Dims to 55 % of your brightness          |
| Q8       | D2       | Words, number behind a switch (off)      |
| Q9       | D4       | Pacer only, light holds still while live |
| Q10      | D3       | Go Live dialog, Ring light popover, ⌘K   |
| Q11      | D8       | Show a Go Live button                    |
| Q12      | D7       | Only a camera already running            |

| #   | Question                   | Choices                                                            | Default (recommended; owner did not choose)                    |
| --- | -------------------------- | ------------------------------------------------------------------ | -------------------------------------------------------------- |
| D1  | Name                       | Calm light / Calm minute / Breathe                                 | **Calm light**                                                 |
| D2  | Show the pulse as a number | Words only / Words, number behind a switch (off) / Number always   | **Words, number behind a switch (off)**                        |
| D3  | Where it starts            | Go Live dialog + Ring light + ⌘K / Ring light only / Go Live only  | **Go Live dialog + Ring light + ⌘K**                           |
| D4  | While recording or live    | Pacer in the status bar, light still / Light breathes gently / Off | **Pacer only, light still** (viewers would see the face pulse) |
| D5  | Breath pattern             | 4 in, 6 out / Box 4-4-4-4 / Cyclic sigh / Creator picks            | **4 in, 6 out** (cyclic sigh a later option)                   |
| D6  | How far the light dims     | To 55 % of your brightness / To 30 % / Width breathes instead      | **55 %**                                                       |
| D7  | Camera for the pulse       | Only a camera the Studio already runs / Open it for Calm light     | **Only one already running**                                   |
| D8  | When the minute ends       | Show Go Live / Open the Go Live dialog itself / Go live by itself  | **Show Go Live** (never go live by itself)                     |
| D9  | Free or Premium            | Free / Premium                                                     | **Free** (all on the computer, no cost to us)                  |

The face detector and runtime (the first draft's D10) are no longer this
plan's choice: plan 278 picks them for every camera-vision feature.

## Slices

Battle order:

1. C1 Breathe with the light (none) — **the week-one slice**
2. C2 Pulse reader in the backend, macOS (278 F1 camera side, 278 F2; parallel with C1)
3. C3 Pulse in the card and Go Live's settled line (C1, C2)
4. C4 Pulse on Windows and Linux (C2, 278 F4 on 278 F3a)
5. C5 Under the countdown, and the pacer while live (C1)
6. C6 One build and one smoke on main (all merged)

### C1. Breathe with the light. Size S to M (about a week).

**Goal:** a creator presses "Take a calm minute first" and breathes with
the Ring light and the pacer for a minute, then goes live. No camera.
**Touches:** `crates/videorc-app-core/src/calm_light/` (new: `pace.rs`,
`session.rs`, `copy.rs`), `apps/videorc/src/ring_light/mod.rs` (scale per
tick, `Presenter::set_scale`), `macos.rs`, `windows.rs`, `linux/view.rs`,
(Windows: the constant alpha in `read_back`; Linux X11 without a
compositor: luminance in `LightView`, never the band width),
`apps/videorc/src/calm_light/` (new: controller, card, status chip),
`screens/go_live/mod.rs` (the button), `ring_light/ui.rs` (the row), the
command palette, `GPUI_ACTIONS` (`calm-light-toggle`, unset), the smoke
commands `calm-light-set` / `calm-light-state`, `CONTEXT.md`,
`docs/ui-copy.md`.
**Done when:** app-core tests: pace levels at 0, 2, 4, 7 and 10 s, no drift
after 180 s, the session restores a Ring light that was off, on, or on
another screen, stop mid-breath restores at once, the scale stays in 0.55 to
1.0; controller tests with the fake presenter: 20 scale calls a second while
breathing and none after; Linux: a breathing tick on X11 without a
compositor leaves `frame_for`'s frame equal (no window closed or opened),
only the views' luminance changes; Windows: `read_back` reports the
constant alpha; the copy tests; clippy, fmt, `pnpm test:scripts` design
guards.
**Prove it:** extend `pnpm smoke:ring-light` (macOS) and
`pnpm smoke:ring-light:linux` with a Calm light step: `calm-light-set
{on, lengthMs: 12000}`, read `ring-light-state` every 250 ms and require the
container layer's opacity (macOS), the view opacity or strip luminance
(Linux; X11 also with the compositor off, counting zero window re-creations)
to rise and fall with the pace within 5 %, end where it started, and the
panel stay out of the capture filter's matched ids throughout. Windows has
no ring light smoke script yet: on a Windows box, the same step through the
`ring-light-set` / `calm-light-set` smoke commands, reading the strips'
constant alpha and `excludedFromCapture` from `read_back`. Plus
`pnpm perf:gpui` breathing vs not. Owner checks by eye: one minute in the
dark with the Ring light, and once on an XDR display at full brightness
(the EDR case).
**Out of scope:** the camera, the pulse.

### C2. The pulse reader, macOS. Size M.

**Goal:** `calm.pulse.start` reads a pulse from the running camera on
macOS and reports words, a number and reasons once a second.
**Depends on:** **278 F1 camera side** (`camera_frames.rs`, the zero-copy frame
reader) and **278 F2** (`camera_face` on macOS) merged.
**Touches:** `crates/videorc-backend/src/calm_pulse/` (new: `reader.rs`
worker on 278 F1 camera side's reader, `skin.rs` patches from 278 F2's landmarks,
`pos.rs`, `spectrum.rs`, `quality.rs` with the AE/AWB step gate,
`method.rs` with POS and GREEN), `main.rs`
(the RPCs and event, the debug `test.calmPulse.roi` override refused in
packaged builds), `videorc-protocol` (`CalmPulseEvent`), `camera_fixture.rs`
(a pulse fixture: a skin-coloured patch whose colour moves at a set rate
with noise and a slow brightness ramp), the remote and LAN allowlist tests.
**Done when:** unit tests: POS on synthetic means at 55, 72 and 110 per
minute with noise and a 0.1 Hz light ramp within ±2; the band-pass rejects
0.1 Hz; synthetic 1.5 Hz exposure and white-balance steps are caught by the
step gate (that second unread, never a 90 per minute reading); the quality
gate refuses noise-only input and gives each reason; the means agree
whether 278 F1 camera side's reader hands CPU `Bgra8` bytes or a `RetainedPixelBuffer`
(and the capture never makes a CPU copy for the reader); resampling holds
with dropped frames; the log scan finds no per-minute value; the
allowlists exclude `calm.pulse`; the crash-report check is written down.
**Prove it:** new `pnpm smoke:calm-pulse` (macOS): dev app, isolated profile,
the pulse fixture camera at 72, `test.calmPulse.roi` pinned on the patch,
`calm.pulse.start`; require `reading` within 20 s, 72 ± 3 for 10 s, the
camera fps and compositor tick unchanged within 5 %, `noCamera` after the
camera stops, and zero `calm` lines with numbers in the backend log. Owner
checks: a real face against a watch at rest, within 5 in 4 of 5 tries, with
the light steady **and again with the Ring light breathing** (real AE/AWB
behaviour, not a synthetic ramp); testers across skin tones (STOP before
C3). With GREEN instead of POS (if counsel says so), the gate is
recalibrated and written down here.
**Out of scope:** UI, Windows, Linux.

### C3. The pulse in the card, and Go Live's settled line. Size S.

**Goal:** the card shows Reading / Settling / Steady or the reason; the end
of the session says "You've settled"; the first-use question.
**Touches:** `calm_light/settled.rs` (pure), the card, the consent setting
in Settings, General, the Go Live dialog's line.
**Done when:** app-core tests for the settled rule (baseline, steady band,
drop, no reading), the consent gate (Just breathe never sends
`calm.pulse.start`), the number switch; view-model tests for each reason's
words.
**Prove it:** `pnpm smoke:calm-pulse` gains the app step: `calm-light-set
{on}` with consent seeded, the card's state through `calm-light-state`
reaching Steady on the fixture; one run with consent refused asserting no
`calm.pulse.start` in the backend log.

### C4. The pulse on Windows and Linux. Size M.

**Goal:** the same reader on Windows and Linux, on plan 278's YuNet face
box and five landmarks.
**Depends on:** C2, and **278 F4** (`camera_face` on Windows and Linux:
YuNet bundled in the app, 278 D1) on **278 F3a** (`ml_runtime.rs`, the one
`ort` runtime) merged.
**Touches:** `calm_pulse/skin.rs` (patches from YuNet's five landmarks:
forehead above the eye line, cheeks between eyes and mouth corners), the
reader's `cfg` gates, and the `unavailable` reason when 278 F3a reports the
ONNX Runtime missing or broken ("Can't read your pulse on this computer
right now." in the card; the breath runs on). No detector, model, runtime,
download or licence entry of its own.
**Done when:** Windows and Linux CI compile and run the reader's unit tests;
the patch placement tests on 278 F4's landmark fixtures put all three
patches on skin; with 278 F3a's runtime reported unavailable, the reader
answers `noReading` / `unavailable` at once, the card says the line above,
and the breath runs.
**Prove it:** `pnpm smoke:calm-pulse` on Warchief (Linux, fixture camera)
and on a Windows box; `pnpm perf:gpui` on Warchief within budget.

### C5. Under the countdown, and the pacer while live. Size S.

**Goal:** "Breathe during the countdown" in the countdown popover runs Calm
light for the countdown's length with the light breathing, even while live:
the countdown is a full-frame takeover (plan 268), so the program shows the
countdown, not the face. Outside the countdown, while recording or live,
the session runs with the pacer in the status bar and the light still (D4).
Two exceptions keep the light still even under the countdown, because they
carry the raw camera: a recording with separate source recordings on (the
Camera file) and Videorc Camera on.
**Touches:** `studio/takeover.rs` (the countdown popover's switch),
`calm_light/session.rs` (the still-light rule), the status chip.
**Done when:** session tests: live or recording forces the still light
unless the countdown's takeover is on air; the Camera file and Videorc
Camera force it still regardless; the countdown's end ends the session (or
turns the light still if the creator keeps breathing); the countdown never
waits for it.
**Prove it:** a step in `pnpm smoke:calm-pulse`: start a local recording,
start a countdown with the switch on, read the light's scale moving; let the
countdown end and read the scale hold at 1.0 while the recording continues.

### C6. One build and one smoke on main.

**Goal:** prove the merged work once in the real app.
**Steps:** build the GPUI app from main; `pnpm smoke:ring-light`,
`pnpm smoke:calm-pulse`, `pnpm perf:gpui:gate`; on Warchief
`pnpm smoke:ring-light:linux`; the owner breathes one real minute before a
test-channel Go Live (only with the owner's go, per the live-lab rules).
**Done when:** all green and the owner says it helps.

### Later (research, not planned)

- Is the creator breathing with the light (shoulder or chest motion).
- Resonance-rate finding from heart-rate variability (needs a cleaner pulse
  than a webcam gives).
- Cyclic sigh as a second pattern (D5).

## STOP conditions

- Before C2 merges: the owner (or counsel) clears the POS patent question;
  otherwise ship GREEN only and say so.
- Before C3 ships: consent copy and health-data wording checked (including
  whether MHMDA needs a separate Consumer Health Data Privacy Policy);
  testers across skin tones show the quality gate says "can't read" rather
  than a wrong number.
- Any slice that would store, log, send or show the pulse outside the card:
  stop and ask.
- Any slice about to add its own face detector, ML runtime, model download
  or frame-copy path: stop; it belongs in plan 278.
- Calm light must never open a camera or block Go Live.

## Review (Neon, 2026-12-20)

PR #3272 comment `7892656773`, verdict NEEDS CHANGES. Each finding was
checked against `origin/main` `44d310486`; all were right and all are taken.

| Finding                                                                                                       | Checked                                                                                        | Change                                                                                                               |
| ------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| The store never holds NV12; macOS zero-copy stores empty `bytes` and the pixels only in `RetainedPixelBuffer` | `preview_camera.rs:587-589`, `:9295-9313`, `:9340-9352`; `camera_effect_stage.rs:226`, `:1018` | The pulse's step 1 and 4 rewritten; frames come through plan 278's zero-copy reader; Vision gets the `CVPixelBuffer` |
| X11 without a compositor: changing the band width closes and reopens all four windows                         | `linux/mod.rs:463-482`, `:504-550`                                                             | The breath varies strip luminance in `LightView`; a test pins no window churn                                        |
| EDR gain is baked into the gradient colours; only the container's opacity is animated                         | `macos.rs:237-249`, `:691-728`, `:819-827`                                                     | The breath sets the container's opacity only; an XDR by-eye check, with a cap at standard white if needed            |
| "The licence list" is `THIRD_PARTY_NOTICES.md`; no automated licence allowlist                                | `scripts/audit-rust.mjs:76-90`                                                                 | Named; plan 278 owns YuNet's entry                                                                                   |
| Windows `read_back` must expose the breath for the proof                                                      | `windows.rs:520-545` (style and affinity only)                                                 | C1 adds the constant alpha; a Windows-box smoke step                                                                 |
| Real webcams step AE/AWB at 1 to 2 Hz under a breathing light                                                 | (camera behaviour)                                                                             | Step gate, steady-light baseline, real-face check with the light breathing                                           |
| GREEN fallback loses POS's light and motion rejection                                                         | (method)                                                                                       | Recalibration and a steady-light-only reading if POS is blocked                                                      |
| Philips family EP3402402A1 / US20200178809A1 / US11191489B2 is real, priority 2016-01-15                      | (Google Patents)                                                                               | Stated in Law and claims; the STOP gate stays                                                                        |
| MHMDA "collect" may need a standalone Consumer Health Data Privacy Policy; GDPR needs crash dumps clean       | RCW 19.373                                                                                     | On the counsel checklist; a diagnostics and crash rule                                                               |
| Do not build a second face detector or runtime (overlap with plan 277 B-cam)                                  | plan 277 branch                                                                                | Face, runtime and frame reader moved to plan 278 (F1 to F4, YuNet bundled); C2 and C4 depend on it                   |

## Sources

- Wang, den Brinker, Stuijk, de Haan, "Algorithmic principles of remote
  PPG", IEEE TBME 2017: https://pure.tue.nl/ws/files/31563684/TBME_00467_2016_R1_preprint.pdf
- Philips rPPG patent family (EP3402402A1, US20200178809A1, US11191489B2):
  https://patents.google.com/patent/US20200178809A1/en
- rPPG-Toolbox and its Responsible AI licence: https://github.com/ubicomplab/rPPG-Toolbox/blob/main/LICENSE
- YuNet (MIT): https://github.com/opencv/opencv_zoo/blob/main/models/face_detection_yunet/LICENSE
- Nowara, McDuff, Veeraraghavan 2020, skin type and rPPG: https://www.researchgate.net/publication/343275736
- rPPG in the wild via webcams (Behavior Research Methods): https://link.springer.com/article/10.3758/s13428-026-02953-x
- FDA General Wellness guidance (2026-01-06): https://www.hhs.gov/guidance/document/general-wellness-policy-low-risk-devices-guidance-industry-and-food-and-drug
- Washington My Health My Data Act, RCW 19.373: https://app.leg.wa.gov/RCW/default.aspx?cite=19.373&full=true
- Zaccaro et al. 2018, slow breathing review (Frontiers in Human Neuroscience);
  Balban et al. 2023, Cell Reports Medicine; Lehrer and Gevirtz 2014.
- Prior art named in the idea: Elata breathing (https://app-dev.elata.bio/app/ptsdv-vagal-breathing/play),
  CamHeart (https://github.com/PavanB9/CamHeart).
