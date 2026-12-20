# Plan 268: Video takeovers and a Starting soon countdown

> **Executor instructions**: work the slices in order. Plan PR first (docs
> only, draft), then one draft PR for V1-V4 and C1-C3 (one area: takeovers,
> `AGENTS.md` batching rules). No
> app runs while building: everything merges, then one build and one smoke on
> main (P1). Every cargo command goes through `node scripts/with-build-slot.mjs`,
> one at a time; backend tests only as `--bin videorc-backend -j 1`.

## Status

- **Asked by** the owner on 2026-12-20 (Q374, "plan out properly these
  features, execute and open prs"): play MP4/WebM intro, sponsor or B-roll
  clips with their sound on stream and in recordings, plus a customizable
  "Starting soon" countdown that switches to the main scene when it ends.
- **State:** planned 2026-12-20; V1-V4 and C1-C3 built in one draft PR (see
  As built); P1 waits for the merge.
- **Base:** `origin/main` `578f12c3a` (2026-12-20).
- **Route:** Orchestrator, then Implementation (recording-studio area),
  fit 9, Claude Hub Opus. Review by Neon (the other model).

## The answer in one paragraph

A **video takeover** is a takeover whose picture moves and has sound. It is
imported where takeovers already live (Images → Takeovers, now taking MP4,
MOV and WebM as well as pictures), and turned on where takeovers already go
on air (Studio's Takeover section, the deck, the phone, MCP). Under the hood
it is an ordinary takeover with a video behind its still: the import saves
the video's first frame as the takeover's picture (so every path that knows
takeovers today, the startup barrier, the watchdog's luma, the cloud room,
the legacy FFmpeg overlay, keeps working on a real picture), extracts its
sound to a levelled WAV, and keeps the video. When it goes on air the backend
decodes the video with the bundled FFmpeg into the takeover layer, one frame
per tick, on all four render paths, and places its sound on the session audio
bus at the sample of the press, the way the soundboard places a sound, so the
picture and the sound land together. When it ends it comes off by itself
(or loops, if the streamer asked). The **countdown** is the same moving
takeover layer with a clock drawn on it: "Starting soon" and 4:59 over a
designed still or any takeover picture, and at 0:00 the takeover comes off
and the chosen scene goes on stream.

## Why not "clips"

"Clip" is taken: a clip is the 30-second or 1-minute stretch Clips saves
(CONTEXT.md, plan 181/199). A second meaning on the same Studio would make
"Save a clip" and "Play a clip" two different things. The product word is
**video takeover** (and "video" where the kind is obvious, "Import videos…").
CONTEXT.md gets the change in V1: a takeover is "a full-frame image or video".

## What exists (facts, `origin/main` `578f12c3a`)

### Takeovers (reused whole)

- Wire type `StreamScreen { id, name, image_path, thumbnail_path,
  sort_order, status, created_at, updated_at }`
  (`crates/videorc-protocol/src/lib.rs:6084`). RPCs `screens.list`,
  `screens.active`, `screens.importImage`, `screens.rename`,
  `screens.delete`, `screens.reorder`, `screens.activate`, `screens.clear`
  (`crates/videorc-backend/src/main.rs:18099-18330`); events
  `screens.active.changed` and `screens.changed`.
- Activation is `commit_active_screen_transition` (main.rs:10904) →
  `apply_active_screen_output` (main.rs:10823): legacy overlay, cloud room
  forward, `update_compositor_active_screen` (compositor.rs:6620), watchdog.
- Storage: `storage.rs` `import_screen_image` (7347), table
  `stream_screens`, files `<db dir>/Screens/{id}.png`, each optimised to a
  3840×2160 PNG (`optimize_screen_image`, 11175).
- Compositor: the takeover is one cached still (`CompositorImageSource`,
  compositor.rs:3532, keyed by `content_revision`), read per tick by
  `CompositorRenderCache::from_runtime` (1674) as `active_image_source` and
  drawn full-frame, cover fit, on Metal (`try_gpu_compose_with_chrome`,
  9534), CPU (`render_compositor_yuv420p_scene`, 13085), Linux GL
  (`linux_scene_layers`, 12632) and Windows D3D11
  (`windows_d3d11_takeover_layer`, `windows_d3d11_session.rs:256`, fed by
  `windows_scene_images`, compositor.rs:6351, as an `immutable` upload).
  Every leg draws it: the recording, the stream and vertical legs, the
  Preview, the Screen file, and through the primary leg Clips and Videorc
  Camera. Z order: scene → takeover → banners → captions → card.
- While a takeover is on air the microphone is muted and given back after
  (`crates/videorc-app-core/src/studio/takeover_mute.rs`), driven by
  `screens.active.changed`, so a takeover the backend takes off itself
  gives the microphone back with no new code.
- App: Images → Takeovers (`apps/videorc/src/screens/images_sounds/images.rs`,
  `import_takeovers` 956, words in `crates/videorc-app-core/src/assets/copy.rs`,
  extensions in `assets/view.rs`); Studio's Takeover section
  (`apps/videorc/src/screens/studio/takeover.rs`); remote `TakeoverShow`
  / `TakeoverHide` (`remote_control.rs:93`); MCP `set_takeover`.

### Moving pictures in the compositor (the pattern)

- HTML banners hand the compositor a new frame per tick:
  `HtmlOverlayService::latest_frame` (`html_overlay.rs:724`) returns an
  `Arc` under a short mutex, and a fresh `revision` makes Metal
  (`ensure_keyed_texture`), Linux GL (`frame_id`) and Windows re-upload. The
  macOS unchanged-tick hold (`compositor_unchanged_tick.rs`) must see the
  change (`ImageIdentity`, `TickMotion::animated`).
- Nothing decodes a video file into the compositor today.

### Video decode (the pattern)

- Library playback on Windows and Linux (`playback.rs`) decodes with the
  bundled FFmpeg (`ffmpeg.rs:211` `default_ffmpeg_path`): constant-rate raw
  frames on a pipe (`-r <fps>`, so frame *n* is at *n / fps*), paced to a
  wall clock from the last play, late frames dropped, sound as 48 kHz stereo
  f32 from a second FFmpeg. macOS plays the Library with AVFoundation
  (`playback_avf.rs`), whose sound goes to the speakers, not the bus.
- The bundled FFmpeg is LGPL with every native decoder: H.264, HEVC,
  ProRes, VP8 and VP9 pictures; AAC, Opus, Vorbis, MP3 and PCM sound. There
  is no software AV1 decoder (no libdav1d), so an AV1 file is refused at
  import by a real test decode, not by its extension.

### Sound on the bus (the pattern)

- The session bus (`session_audio.rs`) is 48 kHz stereo in 10 ms chunks,
  one writer thread per session; bus sample *n* is dated `epoch + n/48000`
  by the muxers, where `epoch` is the first video frame fed.
- The soundboard (`sound_player.rs`, `sound_mix.rs`) places a voice at
  `(received_at - epoch) * 48000`, ahead of the cursor by the playout delay
  (50 ms, 150 ms with system audio), "so the sound lands on the frame the
  streamer saw". Voices are summed after the microphone ISO tap, captions,
  the echo guard and Sidekick's ears, before the limiter: they are in the
  Combined recording and every stream, never in the Microphone file. With no
  voice the bus writes byte-identical PCM (`MIC_ONLY_GOLDEN_SHA256`).
- Voices are pre-decoded s16 stereo PCM (`Arc<[i16]>`), at most 30 s each.
  A video's sound is minutes long, so it streams (V3).
- No bus exists while idle; the Clips ring's bus is kept off the player.
  Idle presses are heard by the streamer only (`sound_monitor.rs`,
  CoreAudio / PipeWire / WASAPI).

### Countdown pieces

- `overlay_raster/` draws text (parley + swash on tiny-skia), which
  captions, the highlight card and chat already use.
- `screen_privacy.rs:660` `hidden_still_bgra` paints a designed on-stream
  still (the Hide screen picture); the countdown's default still follows
  its recipe.
- The backend cannot put a saved scene on stream: scenes are the app's
  (`crates/videorc-app-core/src/studio/scene_switch.rs`
  `apply_saved_scene_by_id`). MCP's `switch_scene` already relays to the
  Studio (`agent.intent`), so the countdown's end is an event the Studio
  acts on.
- `banner_timers.rs` is the timed show/hide of banners; it has no clock to
  draw.

### Earlier plans

- Plan 258 S6 (video camera backgrounds) is still planned and separate: a
  looping picture behind the person. Nothing here plays behind the camera.
- Plan 209 described `set_takeover` as "BRB, Starting soon"; plan 202 gave
  Sidekick a "Show on takeovers" switch. Both keep working: a video takeover
  and a countdown are takeovers.
- Plan 182: takeovers import while recording or live. Videos follow it.

## What the user sees

### Images → Takeovers

- The section's description: "Full-frame images and videos that cover the
  output, turned on from the Studio. Turning one on mutes your microphone
  until you turn it off. Drop files here to import them."
- The import button reads **"Import…"** (it takes both kinds); the file
  dialog lists PNG, JPEG, WebP, MP4, MOV and WebM. Drops take the same.
- A video's tile is the takeover tile with its first frame, a small play
  glyph and its length in the corner ("0:42", `format_duration`). Its ⋯
  menu adds **Loop** (a checkbox item; off by default) beside Rename and
  Delete, and a **Volume** item that opens the same small slider popover the
  Sounds rows use (−24 to +12 dB, 0 by default, on top of the levelling).
- While a video imports the tile shows "Preparing…" with the spinner; a
  refusal is a warning toast with the one sentence:
  - "This video is longer than 10 minutes. Trim it and try again."
  - "Videorc can't play this video's format. Export it as MP4 (H.264) and
    try again." (AV1, a broken file, no picture stream.)
  - "Choose at most 32 files at a time."
  - "This video is bigger than 2 GB."
- Empty state: "Import or drop images or videos (MP4, MOV, WebM) to make the
  first ones."

### Studio → Takeover

- A video takeover's button wears the play glyph before its name. A click
  puts it on air (and mutes the microphone, as today). While it plays the
  button is filled and draws a thin progress bar along its foot (the sound
  pad's bar), and the hint line reads "Intro is playing · 0:31 left. Click
  it to return." A click stops it and returns to the scene at once.
- When it ends it comes off by itself and the scene is back; with Loop it
  plays again until clicked. No toast either way: the stage confirms it.
- **Countdown** sits in the section's header, beside the Open Images cog:
  a `ghost` button with the timer icon, "Countdown". It opens a 320 px
  popover:
  - **Title**: a text field, "Starting soon" by default (up to 40
    characters, an empty field shows no title).
  - **Length**: chips 1, 3, 5 and 10 min (5 selected) and a "mm:ss" field
    for anything else (0:10 to 59:59).
  - **Behind it**: "Starting soon still" (the default, a designed
    gradient) or any picture takeover, as a Select.
  - **When it ends**: a Select with "Show scene: <name>" for every scene
    (the scene on stream when the popover opened is chosen) and "Stay on the
    countdown". Its line: "The countdown comes off and this scene goes on
    stream."
  - **Start countdown** (primary). While one runs the popover shows the
    time left, **+1 min** and **Stop countdown**, and the header button
    reads "4:59" with the timer icon.
- On stream: the still (or the chosen picture) full-frame, the title in
  semibold white at about 5 % of the frame's height, the time under it at
  about 16 %, tabular figures, centred, with a soft shadow so it reads on
  any picture. It counts down every second: 4:59 … 0:01, then the chosen
  scene. With "Stay on the countdown" it holds 0:00 until taken off.
- ⌘K: "Start countdown", "Stop countdown" (while one runs), and "Play
  takeover: Intro" for each video next to the existing takeover keywords.

### Words (docs/ui-copy.md)

"Import…", "Preparing…", "Loop", "Volume", "Countdown", "Starting soon",
"Start countdown", "Stop countdown", "+1 min", "Behind it", "When it ends",
"Show scene: Figma", "Stay on the countdown", "Starting soon still". The
refusal sentences above. No "clip", "media", "B-roll" or "intro video" in
copy; a user names their own takeovers.

## How it works

### Data and protocol

- `StreamScreen` gains `video: Option<StreamScreenVideo>` with
  `#[serde(default, skip_serializing_if = "Option::is_none")]` (an image
  takeover's JSON is byte-identical; the serde null trap):
  `StreamScreenVideo { file_path, duration_ms, width, height, fps_milli,
  has_audio, audio_offset_ms, level_db, volume_db, loop_playback }`.
- SQLite `stream_screens` gains nullable columns (`video_path`,
  `video_meta_json`), migrated additively; an older build reads the row as
  an image takeover showing the first frame (safe downgrade).
- RPCs: `screens.importVideo {sourceCapability | path(admin), ffmpegPath?}`
  (the `importImage` lane and capability rules), `screens.setVideoOptions
  {screenId, loopPlayback?, volumeDb?}`. `screens.activate` is unchanged: it
  plays a video takeover from the start.
- Event `screens.playback {screenId, positionMs, durationMs, playing}` on
  every change and four times a second while playing; `screens.playback`
  RPC reads it.
- Countdown: `countdown.start {title, durationMs, backgroundScreenId?,
  thenSceneId?}`, `countdown.extend {deltaMs}`, `countdown.stop`,
  `countdown.status`; events `countdown.changed {running, title, endsAtMs,
  remainingMs, backgroundScreenId, thenSceneId}` once a second while
  running and `countdown.finished {thenSceneId}`.

### Import (V1)

1. Probe with ffprobe (`repair::probe_media`): one video stream required;
   duration ≤ 10 min; size ≤ 2 GB; record width, height, average fps (capped
   at 60), the first audio stream, and `audio_offset_ms` = audio start time
   − video start time (edit lists and priming make this non-zero; V3 places
   the sound by it).
2. Test-decode the first frame with FFmpeg to a PNG. A failure is the
   format refusal. That PNG goes through `optimize_screen_image` exactly
   like an imported picture: it becomes the takeover's `image_path` and
   thumbnail.
3. With a sound stream, extract it to `Screens/{id}.wav`, 48 kHz stereo s16
   (`-map 0:a:0 -vn -ac 2 -ar 48000`), and measure its loudness with
   `sound_loudness` (−18 LUFS target, +12 dB at most, −1 dBFS ceiling: the
   soundboard's levelling) into `level_db`.
4. Copy the video into `Screens/{id}.{ext}` (no transcode: the import stays
   fast and lossless). Delete removes all three files.

### Playback (V2, V3)

- **One clock.** Pressing a video takeover takes one instant, `started_at`.
  The picture shows frame `floor((now − started_at) × fps)` on each tick;
  the sound starts at bus sample `(started_at − epoch) × 48000 +
  audio_offset`, ahead of the cursor by the playout delay, exactly as a
  sound press does. The muxers date a frame drawn at wall time *t* and a
  sample placed for *t* the same, so they land together (the soundboard
  smoke's "one chunk plus 5 ms" budget).
- **The picture.** A decoder thread runs the bundled FFmpeg: `-nostdin
  -i <file> -an -sn -vf scale=<fit>:flags=bilinear,format=bgra -r <fps> -f
  rawvideo pipe:1`, where `<fit>` keeps the aspect inside the canvas size
  (never enlarged, even sides). It reads whole frames into a bounded queue
  (4 frames; the pipe blocks FFmpeg when full) and publishes the frame due
  now as the **takeover frame** (`TakeoverFrames`, a latest-wins slot like
  `html_overlay`'s, `Arc<TakeoverFrame { bgra, width, height, revision }>`).
  Late frames are dropped, never played behind. macOS adds `-hwaccel
  videotoolbox` (falls back to software on refusal).
- **Into the compositor.** `CompositorRenderCache::from_runtime` asks
  `TakeoverFrames` for a frame for the active screen; when there is one it
  stands in for the cached still as `active_image_source` with its own
  `content_revision`, so the four existing takeover draws re-upload and draw
  it with no new draw code. Windows' upload is marked mutable for a moving
  takeover. Until the first decoded frame arrives the still (the video's
  first frame) is drawn: no black frame at the start, and the startup
  barrier and watchdog see a real picture. The unchanged-tick key includes
  the frame revision, and a playing video makes the tick Animated.
- **The sound.** A feeder thread reads the WAV in 1 s `Arc<[i16]>` blocks
  into a bounded channel (3 s ahead). The bus renders a **video voice** in
  the soundboard's place (after the microphone ISO tap, captions, the echo
  guard and Sidekick; before the limiter), at `level_db + volume_db`; a
  late block is silence counted as `videoAudioUnderrunFrames`, never a
  stretch. With no video voice the bus writes the same bytes as today (the
  mic-only golden tests hold). The `sounds` level meter carries it.
- **Idle.** No bus: the streamer hears the sound through the soundboard's
  monitor output (`sound_monitor`), and the Preview shows the picture.
  The Clips ring keeps the picture and, like the soundboard, not the sound.
- **During a session**, the streamer hears it when "Hear sounds yourself"
  is on (one switch for everything the soundboard path plays). The
  microphone is muted by the takeover, so speakers can't feed it back.
- **The end.** At the last frame the backend takes the takeover off itself
  (`commit_active_screen_transition` to none, with
  `screens.active.changed`), which gives the microphone back; with
  `loop_playback` it restarts at frame 0 and the sound at the next sample
  boundary (a 5 ms ramp at the seam). A stop ramps the voice out over 5 ms.
- **Failure.** FFmpeg dying or the file vanishing mid-play: the still holds
  for the rest of the length, the sound stops with a ramp, and a warning
  `notices` entry says "Intro stopped playing: <reason>". Never black.

### Countdown (C1-C3)

- The backend owns the timer (it runs whatever window is in front, and the
  deck, phone and MCP see one state). Start puts the background takeover on
  air (the chosen picture takeover, or the built-in still as a synthetic
  takeover `builtin-countdown`, a PNG written once to the managed Screens
  folder so the barrier, watchdog and cloud room have a file) and draws the
  title and time onto it once a second into `TakeoverFrames`: the still's
  BGRA is cached at canvas size, the text is rasterised by `overlay_raster`
  into a small RGBA block and blended onto a copy at 1 Hz. The compositor
  sees a takeover frame with a new revision once a second.
- At 0:00 with a scene chosen: the backend takes the takeover off and emits
  `countdown.finished {thenSceneId}`; the Studio puts that scene on stream
  through `apply_saved_scene_by_id`. A scene that was deleted meanwhile
  leaves the scene on stream as it is. With "Stay on the countdown" it holds
  0:00.
- Turning another takeover on, or taking the countdown's takeover off by
  hand, stops the countdown (one takeover at a time).

## Platforms

- **macOS:** everything; decode with VideoToolbox when it takes the file.
- **Linux:** the same FFmpeg decode (software; VAAPI decode is later);
  Linux GL draws the takeover layer by `frame_id`, which the revision
  changes. The monitor is PipeWire.
- **Windows:** the same FFmpeg decode (the full LGPL build, never the
  capture worker); the D3D11 session reads the takeover each tick from
  `WindowsLiveSnapshot`; V2 marks a moving takeover's upload mutable. The
  D3D11 media path is pinned by a Windows test (`windows_d3d11_*`, and it
  joins `WINDOWS_D3D11_REQUIRED_RUST_TESTS`). Proven on the Windows runner,
  not on this Mac.
- **Cloud talk-show rooms and cloud shows:** a video takeover forwards its
  still, as a picture takeover does; video and its sound in rooms are out of
  scope (said in the Studio's hint while a room is open: "Rooms show this
  video's first frame.").

## Risks and unknowns

1. **A/V offset in the file.** MP4 edit lists and AAC priming shift sound
   from picture by tens of ms. Measured at import (`audio_offset_ms`) and
   pinned by a fixture with a known offset (V3 test).
2. **Pipe bandwidth.** 1080p BGRA at 60 fps is ~500 MB/s through a pipe;
   1080p30 is half. Decode is capped at the canvas size and 60 fps; a 4K
   canvas with a 4K video at 60 fps is the worst case and is measured in P1
   (`perf:gpui` while one plays). If it does not hold, decode to I420 and
   convert in the compositor (a later slice), never on the render thread.
3. **Upload per tick on Metal.** A moving takeover re-uploads one texture
   per new frame (8 MB at 1080p), as HTML banners do at 30 fps. Measured in
   P1.
4. **VFR phone videos.** `-r <fps>` makes them constant rate (duplicates
   or drops); the sound is not resampled, so length and sync hold.
5. **Long sessions.** A 10-minute video's sound streams; nothing grows in
   memory beyond 3 s of PCM and 4 frames.
6. **Windows proof.** The D3D11 path cannot be run here; the Windows
   runner's test is the gate, then a Windows box by eye.
7. **Countdown accuracy.** The clock is the backend's monotonic clock;
   drawn on whole seconds, so the on-stream time may read up to one tick
   late. Budget: the "0:00 → scene" switch within 300 ms of the end.

## Out of scope

- Video in the camera's background (plan 258 S6), video banners or
  picture-in-picture videos (a video placed on the canvas like a banner),
  WebM alpha.
- A playlist or queue of videos, scrubbing, pause, seek, trimming in app.
- Video and its sound in cloud rooms and cloud shows (the still shows).
- Countdown to a wall-clock time ("starts at 18:00"), countdown sounds,
  styles or fonts, a countdown over a video background (later; the still
  or a picture takeover only).
- Starting the countdown from Go Live ("Start a countdown when I go live")
  — a later slice once the basic one is used.
- Hardware decode on Linux and Windows.

## Owner decisions (recommended choice is being built; all reversible)

- **D1 Name and home.** Recommended: **video takeovers** in Images →
  Takeovers, played from Studio's Takeover section. Alternatives: a
  separate Videos section, or "Clips" (taken by the replay buffer).
- **D2 When a video ends.** Recommended: it comes off and the scene is back;
  a per-video **Loop** (off by default) for loops. Alternative: hold the last
  frame.
- **D3 Microphone during a video.** Recommended: muted, as every takeover
  (no echo, no talking over the intro). Alternative: keep it live for video
  takeovers.
- **D4 Loudness.** Recommended: level to −18 LUFS like sounds, plus a
  per-video Volume. Alternative: play as authored.
- **D5 Limits.** Recommended: 10 minutes and 2 GB per video. Alternatives:
  5 minutes; no limit.
- **D6 Countdown home and end.** Recommended: Studio's Takeover header,
  "Countdown" popover; at 0:00 it comes off and the chosen scene (default:
  the scene on stream) goes on. Alternative: its own Studio section.
- **D7 Countdown look.** Recommended: a designed "Starting soon still" or
  any picture takeover behind a centred title and time. Alternative: a
  picture takeover only.
- **D8 Paid or free.** Recommended: free for everyone, like the soundboard.

## Slices

Battle order:

1. V1 Import a video takeover (shows its still). Size M. Depends: none.
2. V2 It plays on every output. Size L. Depends: V1.
3. V3 Its sound, in sync, on the bus and the monitor. Size M. Depends: V2.
4. V4 Loop, Volume, Studio progress, ⌘K and mirrors. Size M. Depends: V3.
5. C1 Countdown in the backend. Size M. Depends: V2.
6. C2 Countdown popover in the Studio and the end switch. Size M. Depends: C1.
7. C3 Countdown mirrors: ⌘K, deck, MCP. Size S. Depends: C2.
8. P1 One build and one smoke on main. Size S. Depends: all merged.

### V1 — Import a video takeover

**Goal:** a video can be imported in Images → Takeovers and put on air,
where it shows its first frame (the smallest piece a user feels: their intro
is in the list and covers the output).
**Depends on:** none.
**Touches:** `crates/videorc-protocol/src/lib.rs` (`StreamScreenVideo`,
`ImportScreenVideoParams`), `crates/videorc-backend/src/storage.rs`
(columns, `import_screen_video`, delete), `main.rs` (`screens.importVideo`
dispatch, role/lane tables), new `crates/videorc-backend/src/video_takeover.rs`
(probe, first frame, WAV extraction, loudness), app-core `assets/view.rs`
and `assets/copy.rs` (extensions, words), `images.rs` (route a video file to
the new RPC; small change), `CONTEXT.md` (Takeover), `docs/ui-copy.md`.
**Steps:**
  1. Protocol type with `skip_serializing_if`; a fixture test proving an
     image takeover's JSON is unchanged.
  2. Additive migration; import probes, test-decodes the first frame,
     optimises it as the still, extracts and levels the sound, copies the
     file; refusals are the plan's sentences.
  3. The Images import and drop accept the video extensions and call
     `screens.importVideo` for them; the tile shows the play glyph and
     length.
**Done when:** backend tests import a lavfi-made MP4 (H.264 + AAC) and WebM
(VP9 + Opus) fixture (made at test time by the bundled FFmpeg; skipped with
a reason when no FFmpeg) and assert the row, the still, the WAV's length and
level, and refuse an 11-minute and a no-video file with the exact
sentences; app-core tests cover the extension routing and words;
`cargo fmt --check --all`, clippy on touched crates `-D warnings`.
**Out of scope:** playing the video.

### V2 — It plays on every output

**Goal:** a video takeover on air plays its picture on every leg, then comes
off at the end.
**Depends on:** V1.
**Touches:** `video_takeover.rs` (decoder thread, queue, clock,
`TakeoverFrames`), `compositor.rs` (`from_runtime` stand-in,
unchanged-tick key, Windows mutable upload), `windows_d3d11_session.rs`
(mutable takeover upload), `main.rs` (start/stop with
`apply_active_screen_output`; end → clear; `screens.playback`).
**Steps:**
  1. `TakeoverFrames` slot and the pure frame-due function
     (`frame_index(now, started_at, fps)`), with tests.
  2. The decoder: spawn, fit size, read into the queue, publish due frames,
     drop late ones, stop and reap on clear (the owned PID only).
  3. The compositor stand-in on all paths; the still until the first frame.
  4. End of file → clear the takeover; `screens.playback` four times a
     second.
**Done when:** a compositor test renders the CPU path with a moving
takeover and reads two different frames at two ticks; Metal's keyed path
re-uploads on a new revision (macOS GPU test where a GPU is present); the
unchanged-tick test shows a playing takeover is never held; a decoder test
plays a 2 s lavfi fixture to its end and sees the clear; Windows test added
to the manifest. Gates as V1.
**Out of scope:** sound, Loop, UI progress.

### V3 — Its sound, in sync

**Goal:** the video's sound is in the recording and every stream, in sync
with its picture, and the streamer hears it.
**Depends on:** V2.
**Touches:** `video_takeover.rs` (WAV feeder), `session_audio.rs` (a
`VideoVoice` ingredient beside the soundboard's, a command like
`SoundCommand`), `sound_mix.rs` (streaming voice render), `sound_monitor.rs`
(monitor the video voice), `recording.rs` only to hand the handle over.
**Steps:**
  1. A streaming voice: blocks through a bounded channel, rendered in the
     sound slot, 5 ms ramps at start/stop/loop seam, underrun counted.
  2. Placement at `(started_at − epoch) × 48000 + audio_offset`.
  3. Monitor at idle; during a session per "Hear sounds yourself".
**Done when:** a bus fixture test (the soundboard fixture's shape) plays a
fixture whose picture flashes white and whose sound beeps at 1.000 s and
2.000 s, and asserts the beep lands within one chunk plus 5 ms of the
flash's frame time, is in the Combined PCM and absent from the Microphone
tap; a fixture with a 120 ms audio start offset lands within the same
budget; the mic-only golden tests and
`armed_soundboard_without_a_press_writes_the_mic_only_bytes` still pass.
Backend tests `--bin videorc-backend -j 1`, gates as V1.
**Out of scope:** per-video volume UI.

### V4 — Loop, Volume, progress and mirrors

**Goal:** the streamer controls a video takeover's loop and volume and sees
its progress.
**Depends on:** V3.
**Touches:** `screens.setVideoOptions`, Images tile ⋯ (Loop, Volume), Studio
`takeover.rs` (play glyph, progress bar, "· 0:31 left" hint), ⌘K ("Play
takeover: <name>"), the remote list (already lists takeovers; mark videos),
MCP `set_takeover` docs line.
**Done when:** app-core view tests for the hint and progress words; Studio
`TakeoverView` tests for a playing video; a backend test for Loop restarting
at frame 0 with the voice re-placed; gates as V1.
**Out of scope:** pause, seek.

### C1 — Countdown in the backend

**Goal:** a countdown runs in the backend and draws "Starting soon 4:59" on
the takeover layer.
**Depends on:** V2 (`TakeoverFrames`).
**Touches:** new `crates/videorc-backend/src/countdown.rs` (timer book,
text block via `overlay_raster`, the built-in still), protocol types,
`main.rs` (RPCs, events), the synthetic `builtin-countdown` takeover.
**Done when:** pure tests for the book (start, extend, stop, the second
boundaries, end with and without a scene); a raster test that the drawn
time changes between two seconds and stays inside the frame at 16:9 and
9:16; an RPC test that start → takeover active → finish clears it and emits
`countdown.finished`. Gates as V1.
**Out of scope:** the app.

### C2 — Countdown popover and the end switch

**Goal:** the streamer sets up and runs a countdown from the Studio, and at
0:00 their scene goes on stream.
**Depends on:** C1.
**Touches:** new `apps/videorc/src/screens/studio/countdown.rs` (popover),
`takeover.rs` (header button), app-core `studio/countdown.rs` (view model,
copy, the `countdown.finished` → `apply_saved_scene_by_id` handler),
`backend.rs` trait methods.
**Done when:** app-core tests for the view (defaults, chips, mm:ss parse
and limits, running state words) and for the finish handler (switches to an
existing scene, ignores a deleted one, does nothing for "Stay"); gates as
V1. GPUI design guards pass (`pnpm test:scripts`).
**Out of scope:** mirrors.

### C3 — Countdown mirrors

**Goal:** ⌘K, the deck and agents run the same countdown.
**Depends on:** C2.
**Touches:** `command_palette/mod.rs`, `remote_control.rs`
(`CountdownStart {seconds?}`, `CountdownStop`), app-core remote dispatch,
`protocol-fixtures/agent-tools.json` + `agent_tools.rs`
(`start_countdown`, `stop_countdown`, with the allowlisted projection),
`docs/remote-control.md`, `docs/agents-mcp.md`.
**Done when:** remote allowlist tests and the agent catalog fixture test
pass; gates as V1. (`smoke:remote-control` and `smoke:agent-mcp` run in P1.)

### P1 — One build, one smoke on main

**Goal:** prove it in the real app after everything merges.
**Steps:** one `pnpm build:gpui` and, on the fixture camera with an
isolated profile, import the fixture video and record a take with it
playing, then run the countdown with a 0:10 length into a scene switch;
analyse the take with ffprobe/ffmpeg (flash and beep within one frame, no
black frame at the start, the scene after the countdown); run
`pnpm smoke:soundboard-fixture`, `pnpm smoke:recording-studio` and
`pnpm perf:gpui` with a video playing. Windows: the runner's test, then a
Windows box by eye.
**Done when:** the analyzer passes and the numbers are in the plan's As
built.

## As built (2026-12-20, draft PR on `feat/268-video-takeovers`)

V1-V4 and C1-C3 are in one draft PR (one area: takeovers). Every choice is
the recommended one (D1-D8). Where the build differs from the text above:

- **V3, the sound, uses the soundboard voice with the whole WAV in memory**
  instead of a streamed voice. `SoundPlayer::play_takeover_sound` places it
  at the pass instant plus `audio_offset_ms` on the bus (the soundboard's
  placement, ramps and monitor), as a voice `takeover:<id>` that "Stop all
  sounds" never stops. Memory is the cost: up to ~115 MB at the 10-minute
  limit (48 kHz stereo s16), freed when the takeover comes off. A streamed
  voice is the follow-up if long videos are common. The board's Level
  (Sources → Sounds) applies to it, as to every sound.
- **Loop re-places the sound at each pass** (the picture's exact end), so the
  two never drift apart across loops.
- **`screens.playback` is an event only** (no RPC); the Studio reads it.
- **Volume** is in the backend (`screens.setVideoOptions {volumeDb}`, −24 to
  +12 dB) but has no control in Images yet; Loop is a toggle on the row.
- **Countdown**: no custom "mm:ss" field (the 1/3/5/10 min chips and +1 min
  while running); a picture takeover or the designed still behind it; the
  header button uses the counter-clockwise arrow icon (the kit has no timer
  icon; adding one needs a videorc-ui twin PR).
- **C3**: ⌘K "Start countdown" (5 min, Starting soon, the still, ending on
  the scene on stream) and "Stop countdown" are built. The Stream Deck
  intents and the MCP tools are not: each needs its allowlist and leak
  argument (`docs/remote-control.md`, `docs/agents-mcp.md`), a follow-up.
- **The countdown in cloud rooms** forwards its still without the clock
  (the room takes static takeover pictures).

Proof in the PR: backend unit tests (import of real lavfi MP4/WebM, refusals,
the file-level A/V check: the first white frame and the tone's first sample
within one frame plus 5 ms; frame timing; a real 1 s play to its end; the
takeover slot standing in for the still on the CPU path; the sound placed at
the pass instant with the offset; the countdown book, clock and frames on
16:9 and 9:16), app-core and app view tests. Not run: any app, the recording
proof (P1), Windows and Linux.
