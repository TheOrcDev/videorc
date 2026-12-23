# Plan 282: Leak guard

> **STOPPED on 2026-12-23.** S0 measured the built-in readers and hit the stop
> rule on both systems, and the owner decided to end it (Q452). Nothing was
> built into the app. Don't start any slice below; the plan stays as a record.

## Status

- **Asked by** the owner on 2026-12-22 (W70), picked from the ideas page
  "New ideas nobody else has": a real key or password is on the creator's
  screen, and viewers see a fake one in its place.
- **State:** STOPPED 2026-12-23 by the owner after S0, see
  [S0's result](#s0s-result). Before that the owner had taken all four
  recommended answers on 2026-12-22 (see [Owner decisions](#owner-decisions)).
  Reviewed by Neon, see [Review changes](#review-changes).
- **Base:** `origin/main` `0c94bb2b0` (2026-12-22).
- **Scope:** the GPUI app and the backend. Not the Electron app.
- **Depends on:** plan 274 S4 and S5 (the screen readers on macOS and
  Windows, on main) and plan 278 F1 (`screen_frames.rs`, on main). Linux
  would need #3305 (plan 274 S5 Linux, open).
- **Route:** Claude Hub Opus builds (capture and privacy paths are risky);
  Neon reviews, and writes the held-out test screens so that the author of
  the rules never writes their exam.

## What the creator gets

Turn on **Leak guard**. Your own screen stays as it is. When Videorc
recognises a key or a password on the screen it shares, viewers see
`KEY=sk-nice-try` where your real key is. The Preview shows what viewers
see. A small chip says "Leak guard: 2 covered".

**It helps. It does not protect.** It covers what it recognises. The app,
the site and What's new never say "protects", "safe", "secure" or "never
leaks". The line under the switch: "Covers keys and passwords it recognises.
It can miss some."

## The short version of the design

1. **Read first, then show.** While Leak guard is on, a screen picture with
   changed text goes to the outputs only after its text was read. There is no
   moment where a key shows and is then covered.
2. **Only the screen waits**, for as long as one read takes: about a tenth of
   a second where we have numbers. Camera and voice are not touched.
3. **The cover is drawn into the screen picture at the capture source**, the
   same place Hide screen works, so every output gets it and no output can
   miss it.
4. **When unsure, a plain cover.** The joke value is drawn only when it can be
   drawn well.
5. **Off means off:** no thread, no buffer, no model, no per-frame work.

What none of this fixes: a secret the reader or the rules don't recognise is
shown in full. See [What it misses](#what-it-misses).

## What exists today (reused)

| Piece                                                                                                                                           | Where                                                                                                                                  | Reused for                                                                                              |
| ----------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| The macOS reader (`VNRecognizeTextRequest`, fast level, on the capture's own buffer) and the Windows reader (`Windows.Media.Ocr`), with warm-up | `say_point_ocr.rs`                                                                                                                     | Reading. The engines move into a shared `screen_text.rs`; Point keeps its own queue, budget and matcher |
| Line and word boxes in fractions of the frame                                                                                                   | `say_point_match.rs` (`OcrLine`, `OcrWord`, `FracRect`)                                                                                | Where to draw                                                                                           |
| Hide screen: one gate at every capture's publish point                                                                                          | `screen_privacy.rs`, `preview_screen.rs` (`publish_gated_bgra_frame_at`, the ScreenCaptureKit callback, `publish_d3d11_texture_frame`) | The place Leak guard sits, just before the gate                                                         |
| The Windows "stand-in": while hidden, the D3D11 session stops its own capture and draws the gated store                                         | `windows_d3d11_session.rs` (`privacy_hidden`, `capture_route_bgra`)                                                                    | The Windows route while Leak guard is on                                                                |
| Refusing the legacy FFmpeg path, which reads the display itself                                                                                 | `recording.rs` `refuse_legacy_start_while_hidden`                                                                                      | The same refusal                                                                                        |
| Text drawing without a browser                                                                                                                  | `overlay_raster/` (parley, tiny-skia)                                                                                                  | The fake value                                                                                          |
| Pointer position                                                                                                                                | `focus_zoom_pointer.rs`                                                                                                                | Not reading again because the pointer moved                                                             |
| Sound delay up to one second                                                                                                                    | `session_audio.rs` `split_sync_offsets`                                                                                                | Only if the owner picks "everything waits"                                                              |

### Next to what we have

- **Hide screen** stays the sure way, and stays first: hidden wins over
  everything here, and nothing is read while hidden. Leak guard's own copy
  points at it: "About to open something private? Hide the screen."
- **Hidden passwords** (a password app in front hides the screen, macOS)
  stays. Leak guard does not list password apps and does not try to read
  them.
- **Paste guard** (not picked) would hide the screen before a paste lands. It
  is not in this plan. The one shared part would be "does this text look like
  a secret", so that lives alone in `secret_shapes.rs`, pure, with no OCR
  types in it.

## Finding secrets

### What the readers can do

|                               | macOS                                                          | Windows                                                                       | Linux                                            |
| ----------------------------- | -------------------------------------------------------------- | ----------------------------------------------------------------------------- | ------------------------------------------------ |
| Reader                        | Apple Vision, built in                                         | Windows' own, built in                                                        | PP-OCRv5, a 12.7 MB download (#3305, not merged) |
| A few changed lines           | **Not measured**                                               | **Not measured**                                                              | 24 to 32 ms, measured here                       |
| A terminal page, 1080p        | Under 300 ms (CI limit; the real time was not kept)            | 25 to 90 ms (hosted runner, #3288)                                            | 134 ms (#3305)                                   |
| An editor page, 1080p         | **Not measured**                                               | **Not measured**                                                              | 0.66 to 0.71 s, measured here                    |
| A page full of text           | **Not measured**                                               | **Not measured**; one 1440p read took 70 ms                                   | 2.4 s at 1080p, 3.5 s at 4K (#3305)              |
| Random strings and small text | **Not measured**; the fast level is known to be the weaker one | **Not measured**; it drops some tokens (rustc's `error[E0308]:`)              | Good, below                                      |
| 4K                            | Reads the buffer as it is                                      | Shrunk to 2560 wide first, so small text gets smaller; must be read in halves | Reads as it is                                   |
| Cost of the software          | None                                                           | None (needs the language pack)                                                | Download                                         |

The two platforms we would ship first are the two whose numbers on this job
are missing. That is why S0 comes before anything else.

### Measured on Warchief, 2026-12-22

Throwaway, outside the repo, PP-OCRv5 with four threads at low priority, a
Ryzen 9 9950X that was busy with other builds (load 12 to 25, so real times are
a little better). Made-up screens drawn by a headless browser, all secrets
invented.

**Set 1:** 130 pictures, of which 98 hold 556 secrets of 11 kinds: `.env`
files, code and terminals, three themes (dark, light, low contrast), two
fonts, 10 to 20 px text at 1080p, plus 4K.

| Result                                                                                     | Count                                                                                                                      |
| ------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------- |
| Whole secret covered                                                                       | 551 of 556 (99 %)                                                                                                          |
| Partly covered                                                                             | 1 (6 letters left, 10 px text)                                                                                             |
| Missed                                                                                     | 4 (two had their name and value read in the wrong order; one had its `xoxb` read as `X0xb`; one line was not found at all) |
| 10 px text                                                                                 | 99 of 102                                                                                                                  |
| 12 px and up                                                                               | 452 of 454                                                                                                                 |
| False alarms on 32 pictures of look-alikes (commit ids, checksums, UUIDs, `your-key-here`) | 0                                                                                                                          |

**Set 2, harder, with the rules frozen:** 72 pictures of 12 situations.

| Covered every time                                                                                                   | Missed                                                                                                                                                                                          |
| -------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A key field on a web page, a table row, an odd font, very faint text, selected text, a key scrolled half out of view | A password alone on a line, a password in a sentence ("the wifi password is …"), recovery words, a sign-in code, a key still being typed (`sk-pr`), and the last short line of a key that wraps |

In boxes that is 48 of 84. **False alarms on 77 pages of our own code**
(13,939 words read): 4, all long camel-case names.

**Read these numbers with care.** The same author wrote the rules and both
sets of screens, on the one engine we would ship last. They show that the
approach can work and where it fails by nature. They do not show a catch rate
for Mac or Windows.

**Cost of the parts around the reader** (one core, per frame):

|                                          | 1080p         | 1440p         | 4K            |
| ---------------------------------------- | ------------- | ------------- | ------------- |
| Copy a frame                             | 0.3 ms        | 0.6 to 1.0 ms | 1.3 to 1.7 ms |
| Find which tiles changed, a small change | 0.2 to 0.3 ms | 0.7 to 1.1 ms | 1.7 to 2.4 ms |

### What counts as a secret

Three rules, in `secret_shapes.rs`, each with a name so a miss or a false
alarm can be traced to it:

1. **Known shapes.** A fixed table of public prefixes and lengths: OpenAI,
   Anthropic, Stripe, GitHub, AWS, Google, Slack, Discord, npm, JSON web
   tokens, private key blocks, `scheme://user:password@host`.
2. **A telling name with a value.** `KEY`, `SECRET`, `TOKEN`, `PASSWORD`,
   `PASS`, `CREDENTIAL`, `BEARER` and their spellings, then `=`, `:` or a
   table gap, then a value of 6 characters or more. The whole rest of the
   value is covered, not just the part that looks random.
3. **High randomness.** 20 characters or more, upper case, lower case and
   digits mixed, no dots or path. Plain hex is left alone (commit ids and
   checksums), unless rule 2 names it.

Matching must forgive a reader's mistakes: `0`/`O`, `1`/`l`/`I`, a dropped
dash, a space in the middle. Set 1's `X0xb` miss is a test case. A value that
reaches the wrap edge continues on the next line. A name and its value are
joined by row, not by reading order (the other two misses).

**Not covered by a rule on purpose:** words that say "your-key-here",
`process.env.…`, types (`password: string`), UUIDs.

**False alarms cost something too.** A fake where a normal word was makes a
tutorial wrong. So rule 3 always gets the plain cover, never a joke value, and
the control has "Leave this alone" for a covered spot, for the session.

### What it misses

This list is on the owner's page, in the app's help and in the test set, so
nobody finds out later:

- A password on its own, or inside a sentence. Recovery words. Sign-in codes.
- A key while it is being typed, until enough of it is there to recognise.
- Very small or blurred text, handwriting, text at an angle, text inside a
  picture or a playing video, QR codes.
- Private things that aren't secrets: names, emails, addresses, customers.
- Anything not on the shared screen: a key you say out loud, one your camera
  can see, one in a file name, a banner, chat, or a guest's own screen.
- Anything already recorded or in Clips from before it was turned on.

## The delay: three ways, and what each can promise

Reading takes time. Something has to give: viewers see the key for a moment,
everything runs late, or the screen alone waits.

|                             | A. Cover it soon after                                                                  | B. Read first, only the screen waits                            | C. Everything half a second late                                          |
| --------------------------- | --------------------------------------------------------------------------------------- | --------------------------------------------------------------- | ------------------------------------------------------------------------- |
| How                         | Pictures go out at once; the cover follows                                              | A picture with changed text goes out when it has been read      | Screen, camera and sound all sit in a buffer for 500 ms                   |
| A key we recognise          | **Shows** for the length of a read: 1 to 3 pictures at 30 a second, more on a full page | Not shown                                                       | Not shown, if the read finished in time                                   |
| A key we don't recognise    | Shows                                                                                   | Shows                                                           | Shows                                                                     |
| Sound against screen        | Exact                                                                                   | Screen late by one read, sound and camera exact with each other | Exact                                                                     |
| Fast scrolling              | Smooth                                                                                  | Fewer pictures a second (one per read) until S6                 | Same as B: an unread picture can't go out here either                     |
| Extra memory, 1080p         | One frame, 8 MB                                                                         | Three frames, 25 MB                                             | 15 frames at 30 a second, 124 MB; 249 MB at 60; plus camera, 47 to 124 MB |
| Extra memory, 4K            | 33 MB                                                                                   | 100 MB                                                          | 498 MB at 30 a second, 995 MB at 60; plus camera                          |
| GPU                         | None                                                                                    | One copy of each picture that changed                           | A copy of every frame, held on the graphics card                          |
| Talk show with guests       | Works                                                                                   | Works                                                           | Doesn't: the host would answer half a second late                         |
| Start, Stop and Hide screen | Unchanged                                                                               | Unchanged                                                       | Stop must wait for the buffer; sound from while you were muted sits in it |

Memory is arithmetic: width × height × 4 bytes × frames. Sound is nothing
(0.2 MB for half a second).

**What each means per output.** B and C put a finished picture in the one
store every output reads, (and in the talk show's own capture, when it has one), so there is no difference between outputs: recording,
stream, Clips and Preview get the same picture. A differs in how much the
same leak hurts: a stream viewer has to be quick, a **recording or a Clip can be
paused on it forever**. A must never be sold as hiding a key.

**Recommended: B.** It gives the same promise as C for a recognised key, for
a fifth of the memory, without touching camera, sound, Start or Stop. What it
costs is a choppier scroll and a screen that trails your voice by one read.
Sound ahead of picture becomes noticeable at about 45 ms and annoying at about
90 ms when you watch **a face speak**; the face here stays in sync, and what
trails is text. A click or a key press can still be heard a little before it is
seen: at a tenth of a second, some viewers will notice. ScreenRedactor uses C (400 ms by default).

If S0 shows reads that are slow but steady, or if the owner prefers exact sync, C
is built on B's parts: the store waits, `split_sync_offsets` already shifts
sound by up to a second, and the camera needs a buffer of its own.

### The rule in B, exactly

1. A frame arrives. Compare it with the **last frame that was read**, tile by
   tile (64×16 px), only inside the areas the system says changed
   (ScreenCaptureKit's `dirtyRects`; Desktop Duplication's and, where the
   property exists, Windows Graphics Capture's dirty regions). When that hint is missing or the size changed, compare everything. None of
   these hints is read on main today; S2 and S5 add them. Windows Graphics
   Capture has them only on newer Windows 11 builds, and they can flag the whole
   screen, so the full compare (about 2 ms a frame at 4K) must fit the budget by
   itself.
2. **Nothing changed, or only under the pointer:** publish now with the same
   covers. "Under the pointer" is a box no larger than the pointer, only **while the
   pointer moves**, and only when the text there was read before. A change under
   a resting pointer is read first: clicking an eye icon can reveal a short
   password right there. The sampled position can trail the drawn pointer in a
   fast move; that costs an extra read, never a skipped one.
3. **Something changed:** read those rows, plus one row above and below. The
   newest waiting frame replaces an older waiting one. When the read ends,
   publish **the frame that was read**, with its covers. So a cover always
   sits on the exact picture it was found in. There is nothing to follow
   between two reads, because nothing between them is shown.
4. **Areas that change all the time and hold no text** (a playing video): an
   area with fewer sharp edges than text has, changing on 10 frames in a row,
   is passed through. It is still read twice a second. **Never** for an area where text was read or
   a cover sat since the window there last changed: a fast, faint log in a dark
   terminal also changes on every frame and has soft edges. This is a hole,
   listed above, and S0 measures it with exactly that terminal.
5. **A read that takes over 400 ms, or fails:** publish with a plain cover over
   every changed area that has not been read. Never raw, and never a picture
   frozen without an end.
6. **A cover is sticky.** Once a spot is covered it stays covered while its
   pixels stay the same. When they change, two reads in a row must find no
   secret there before the cover goes. One bad read never uncovers a key.
7. **Hide screen wins.** A frame passes Hide screen's gate at its publish, after
   the read, with its own capture time, so a hide during a read holds it.
8. **Turning on** covers from the next picture on; the first one waits for a full read. The reader is warmed **before** that, at
   the level S0 picked: Apple's accurate level can take 15 to 30 s the first time
   (plan 274), and rule 5 would cover the whole screen for that long. Until it is
   ready the control says "Getting ready…", never "on". **Turning off** is only
   ever the creator's click.

### Following a scroll (S6)

B needs no tracking to be right, only to be smooth. In S6, a frame whose text
is an exact vertical move of text already read reuses the covers, moved by the
same amount, and only the strip that came into view is read. The move must
match pixel for pixel over the whole area; if not, rule 3. A dragged window is
the same with both directions. Never a guess.

## Drawing the fake value

**Joke value** (the owner's look, D1), only when all of these hold:

- rule 1 or 2 found it, on one level line, fully in view;
- the pixels around it are one flat colour, and the text is one colour;
- the letters are at least 9 px high and the fake is not longer than the box.

Then: fill the box with that background colour, and draw the fake in that text
colour, at the height and baseline of what was read, in a bundled monospace
font. The box covers the whole secret plus half a letter on each side. The rest
of the box stays background, so neither the length nor a leftover letter shows.

**The fake never contains anything from the screen.** It comes from a fixed
table: `sk-nice-try`, `ghp-nice-try`, `nice-try` for a password. The start is
the public prefix from our own table, never the letters that were read.

**Plain cover** in every other case: selected text, a gradient, two colours, a
wrap over lines, cut off by an edge, rule 3, an unread area. It is a solid
rounded box in the theme's muted colour. **Not a blur:** blurred short
text can be worked back.

The font won't match exactly, and it doesn't have to: a joke value isn't
meant to fool anyone. A realistic fake would hide from the creator that
something was replaced, and in a tutorial it reads as a real key to copy.

## Every output

One picture is changed, before anything reads it. Checked in the code:

| Output                                                                           | How it gets the picture                                                                                                                                 | Covered                                                                                                                                                        |
| -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Recording, every stream, vertical output, Clips, Videorc Camera, an agent's look | The compositor, from the screen store                                                                                                                   | Yes                                                                                                                                                            |
| Preview                                                                          | The same composed picture                                                                                                                               | Yes, so the creator can check                                                                                                                                  |
| Separate Screen file                                                             | `source_iso_snapshot`, the same store                                                                                                                   | Yes. Unlike Focus zoom, this file is **not** clean: a clean one would hold the key                                                                             |
| Library pictures                                                                 | Cut from the finished file (`posters.rs`)                                                                                                               | Yes, for what was recorded with it on                                                                                                                          |
| Guests and the talk show page, sharing the Studio's screen                       | `room_screen.rs`, the same store                                                                                                                        | Yes. A guest's own screen is theirs, not covered                                                                                                               |
| **Guests and the talk show page, sharing another screen or window**              | **A second capture with its own store** (`RoomScreenCapture` in `preview_screen.rs`, opened at `room_screen.rs:382`); it shares only Hide screen's gate | Only if the guard sits at every capture's publish point, not at the Studio's one store. S2 puts it there, with one guard state for each capture and one reader |
| Phone Remote                                                                     | Gets chat and buttons, no picture                                                                                                                       | Nothing to cover                                                                                                                                               |
| Point's reader                                                                   | `read_latest_screen`, the same store                                                                                                                    | Reads the covered picture                                                                                                                                      |
| **Windows recording and streaming on the graphics card**                         | **Its own capture, past the store** (`windows_d3d11_session.rs`)                                                                                        | Only by moving to the store's picture while on, as Hide screen does. S5                                                                                        |
| **The legacy recording path**                                                    | FFmpeg reads the display itself                                                                                                                         | Refused, like Hide screen: "Leak guard can't run with this recording setting."                                                                                 |

**Not an output, but raw:** on macOS the scene and source pickers show small
pictures taken by their own screenshot call (`screen_capture.rs`
`scene_pictures`), past the store. Only the creator sees them, but Videorc's own
window can be on the shared screen. While Leak guard is on they are refused, by
the same check that refuses them while the screen is hidden. S2.

The Windows move costs a copy per frame down and up, which was measured as
expensive on a small Intel chip (#3113). S5 measures it there or says it wasn't.

## The secret stays put

- **On this computer only.** Reading uses the system's reader or our bundled
  one. No text and no picture goes to Sidekick, an agent, our servers or any
  AI service because of this feature.
- **In memory only, and briefly.** What was read lives in one buffer that is
  overwritten after each match. Kept between reads: boxes, which rule matched,
  and fingerprints of tiles with a random salt per run. Never the text, and
  no fingerprint of the secret itself (a short password could be guessed
  from it).
- **Raw pictures too.** Buffers that held an uncovered picture are overwritten
  before they go back to a pool, and dropped when Leak guard turns off
  (`frame_store.rs` keeps spare buffers).
- **No logs.** The types that hold read text have no `Debug`, `Display` or
  `Serialize`. Logs, the support bundle and usage numbers get counts and times:
  "3 covered, rule 2". Never the name next to the key, the app or the window.
- **Crash files. Found while planning:** on Windows the backend's crash dump is
  written with `MiniDumpWithIndirectlyReferencedMemory`
  (`windows_crash_dump.rs:163-165`, and the same in `videorc-wer-helper`). That
  adds memory the stacks point at, so text that was just read **can** land in
  `backend-dumps`. S5 keeps the read buffers in one fixed block, and leaves it
  out of both dumps (a `MiniDumpWriteDump` callback, and
  `WerRegisterExcludedMemoryBlock`). Point's reader has this exposure on main
  today, for the length of a read: worth its own small fix, whatever the owner
  answers here. macOS crash reports hold no heap memory, but registers and
  stacks can carry a few bytes; the buffers stay off the stack.
- **The test** plants a known invented secret, then searches logs, the data
  folder, the support bundle, a forced crash dump and all traffic to the local
  fake servers for it, whole and in 6-letter pieces.

## Performance budget

Measured with `pnpm perf:gpui`, release build, the same machine with it on and
off.

|                                                    | Budget                                                                                                            |
| -------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| **Off**                                            | Nothing: one atomic load per screen frame. CPU, GPU, memory and wakeups inside run-to-run noise. No reader loaded |
| **On, still screen**                               | Under 0.5 % of a core. No reads                                                                                   |
| **On, typing code**                                | Under 10 % of a core on average                                                                                   |
| **On, scrolling or logs streaming without a stop** | Under one core, at low priority, at most 10 reads a second                                                        |
| Reader time, a few changed lines                   | 95 % within 40 ms                                                                                                 |
| Reader time, a full editor page                    | 95 % within 120 ms at 1080p, 150 ms at 1440p                                                                      |
| Extra memory                                       | Under 80 MB at 1080p, 150 MB at 4K, readers included. Back within 10 MB after turning it off                      |
| GPU                                                | Under 0.5 ms a changed frame at 1080p60, 1.5 ms at 4K60, and nothing for an unchanged screen                      |
| Recording                                          | No dropped frames, and `smoke:record-latency:gate` unchanged                                                      |

A game or a video full screen is the worst case and gains nothing from this
feature. The control says so when it sees it: "Your screen changes too fast to
read. Leak guard is covering more than it needs to."

## Platforms

|               | macOS                                          | Windows                                                               | Linux                                                                                                                                                |
| ------------- | ---------------------------------------------- | --------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| First version | Yes (D4)                                       | Next, S5                                                              | Not at first                                                                                                                                         |
| Why           | The simplest route: one store for every output | The reader looks fast enough, but recording goes past the store today | Typing is fast enough (24 to 32 ms), but a new page takes 0.7 s, a full one 2.4 to 3.5 s. Viewers would look at a covered page at each window switch |
| Comes when    | S0 passes                                      | S0 passes there, S5                                                   | An engine reads a full 1080p page within 250 ms on a normal laptop. S7                                                                               |

## The first small step: S0, and its stop rule

One question: **can the built-in readers on a Mac and on Windows read a
changed screen fast enough, and well enough on random strings?** No app
change. The two readers run in a small test program over the test screens, on a
hosted Mac and a hosted Windows machine. It needs the owner's yes first (this
job was told to start no hosted runs), and hosted machines are virtual, shared and slower than a real M-series Mac. So S0
records the processor time next to the clock time, and every time that is not a
pass is **unsettled**, not a stop, until it is repeated on a real machine with
the owner's go. Catch rate and false alarms don't depend on the machine, and stop
the work wherever they are measured.

|                                                                                                             | Pass                  | Stop             |
| ----------------------------------------------------------------------------------------------------------- | --------------------- | ---------------- |
| Few changed lines, 95 % within                                                                              | 40 ms                 | 100 ms           |
| Full editor page, 95 % within                                                                               | 120 ms (1080p)        | 250 ms           |
| Listed kinds of secrets, text of 12 px and up, on screens the rules' author never saw: whole secret covered | 95 %                  | under 90 %       |
| False alarms on ordinary pages                                                                              | At most 1 in 20 pages | More than 1 in 5 |
| Constant scroll                                                                                             | Under one core        | Over two         |

- **All pass:** go on.
- **Any stop:** no app work. Go back to the owner with the numbers and the
  choices: only known shapes with a plain cover, "everything waits" (C) with its
  memory, or drop it for Paste guard, which never needs to read.
- **In between:** one more round on that number, then pass or stop. No third.

On the Mac, S0 tries the fast level first, then the accurate level on
only the changed rows.

## S0's result

Measured on 2026-12-23 on a hosted Mac (macOS 15.8.3, virtual M1) and a hosted
Windows machine (Server 2025), with invented keys on drawn screens, not real
ones. The rules were changed with the author's own screens only, frozen, and then
scored once on 80 screens that Neon had made and the author had never seen.

| On the unseen screens             | Pass    | Stop        | Mac, fast level            | Windows                    |
| --------------------------------- | ------- | ----------- | -------------------------- | -------------------------- |
| Whole secret covered              | 95 %    | under 90 %  | **137 of 176, 78 %: stop** | **67 of 176, 38 %: stop**  |
| Harmless pages with a wrong cover | 1 in 20 | over 1 in 5 | 5 of 20: stop              | 4 of 20: in between        |
| Full editor page, 95 % within     | 120 ms  | 250 ms      | 261 ms, unsettled (hosted) | 212 ms, unsettled (hosted) |

**Why each reader failed**

- **Windows** leaves whole lines out. For 74 of the 176 secrets it returned no
  text at all where the secret stands, so better rules can't fix it.
- **Mac, fast level** sees every secret, but misspells random strings and puts
  false spaces in them. Some misses were also gaps in our rules.
- **Mac, accurate level** hid 79 of 176 (45 %), found no words at all on 10 of the
  80 screens, and took seconds a page.
- **Videorc's own Linux reader** (PP-OCRv5), with the same rules on the same
  pictures, hid 161 of 176 (Mac's pictures) and 158 of 176 (Windows'): about 90 %.
  Too slow: about 0.7 s for a full page, against 0.12 s.
- **Only well-known key shapes** would not pass either: 92 of 113 on the Mac, 37
  of 113 on Windows.

**Not measured:** real screens; a real Mac or PC (speed, and Apple's accurate level,
whose empty pages may come from the virtual graphics); Windows 11.

**If this comes back:** Paste guard, which hides the screen before a paste lands,
never has to read it; it would be a plan of its own.

The tool, the test screens and the full record are on the branch
`feat/282-s0-reader-bench` (#3343, closed, not merged). Neon's screens are used up:
changed rules need new unseen ones.

## Tests that can fail

- **The test screens** (`scripts/fixtures/leak-guard/`): a generator, not
  pictures, so nothing key-shaped is committed. Every secret comes with its
  true box. Three parts:
  - **Tuning set:** what the rules' author looks at.
  - **Held-out set:** written by the other model, never shown to the rules'
    author until a release run. If the rules change because of it, that part
    moves to the tuning set and a new one is written.
  - **Known misses:** the list above. Reported, never counted as passes, so
    nobody can improve the score by leaving them out.
- **The score** counts a secret as caught only when all of it is covered.
  "Partly" is a miss. Reported by kind, text size, theme and platform, with the
  number of screens, never one single percentage.
- **The judge does not use a reader.** It knows where each secret is drawn, and
  compares the output's pixels there with a picture of the real secret and with
  the cover, with a tolerance set on pictures that went through the same video
  encoder (colour is stored at half size there). A judge that used OCR would miss what the feature misses.
- **The real-app smoke, `pnpm smoke:leak-guard`:** a fixture window shows
  invented secrets on a content clock (as `smoke:smart-scenes` does): appear at
  once, type, scroll, switch windows, drag, theme switch, a key that flashes for two frames, a password revealed by
  clicking an eye icon with the pointer resting on it, a faint log scrolling fast
  in a dark terminal, Leak guard turned on in the middle of a recording with a secret on the next
  picture, and a secret that appears while the screen is hidden, then Show. A
  talk show shares a second screen with a secret on it. It records, streams to a local FFmpeg sink, streams vertical,
  saves a Clip and a Screen file, joins the test room as a guest and samples the
  Preview, then the judge checks **every frame** of each.
- **Control runs, on every smoke run:**
  1. Leak guard off: the judge must find every secret in every output. If not,
     the judge is blind and the run fails.
  2. Leak guard on, but showing before reading (a debug switch): the judge must
     find leaked frames.
- **Bugs put back, each must turn a test red:** publish an unread frame; drop a
  cover after one bad read; skip the Windows route; leave the last wrapped line; skip a change under a resting pointer; pass a scrolling log through as a video;
  let a late read publish after Hide screen; draw letters from the screen into
  the fake.
- **The plain-text search** from [The secret stays put](#the-secret-stays-put).

## Owner decisions

Answered on the page on 2026-12-22, each as recommended. The answers are also the go for S0, and for nothing after it.

| #          | Question         | Owner's answer                                              | Why                                                                                             |
| ---------- | ---------------- | ----------------------------------------------------------- | ----------------------------------------------------------------------------------------------- |
| D1 (Q444)  | What viewers see | **A joke value** (`sk-nice-try`), a plain cover when unsure | It is the idea, and it never passes for a real key                                              |
| D2 (Q444a) | What waits       | **Only the screen, about a tenth of a second** (B)          | Same promise as half a second for everything, a fifth of the memory, camera and sound untouched |
| D3 (Q444b) | Free or Premium  | **Free**                                                    | It runs on the creator's computer and costs us nothing to serve; Hide screen is free too        |
| D4 (Q444c) | Where first      | **Mac first, Windows next**                                 | One route to prove, then the harder one. Linux waits for a faster reader                        |

Settled here, not asked: off by default; the Screen file is covered too; no
picture or text leaves the computer; "helps", never "protects".

## Slices

|     | What                                              | Size   | Needs                           |
| --- | ------------------------------------------------- | ------ | ------------------------------- |
| S0  | Can the readers do it? Measure, then pass or stop | Small  | The owner's yes to a hosted run |
| S1  | The rules and the cover keeper, pure              | Medium | S0 passed                       |
| S2  | Mac: read first, then show, with a plain cover    | Large  | S1                              |
| S3  | The joke value                                    | Small  | S2                              |
| S4  | The control in the Studio                         | Small  | S2                              |
|     | **First version: S0 to S4, on the Mac**           |        |                                 |
| S5  | Windows                                           | Large  | S2, S0's Windows numbers        |
| S6  | Smooth scrolling                                  | Medium | S2                              |
| S7  | Linux                                             | Medium | #3305 and a faster reader       |
| S8  | Your own list                                     | Medium | S4                              |

### Slice S0: Can the readers do it?

**Touches:** `scripts/fixtures/leak-guard/` (the generator), a test-only
program beside `say_point_ocr.rs`'s platform tests, a workflow started by hand.
**Done when:** `docs/acceptance/` has the table for both platforms with machine,
sizes and counts, and the pass or stop decision is written in this file.
**Out of scope:** any app change.

### Slice S1: The rules and the cover keeper

**Touches:** `secret_shapes.rs` (new, pure: the three rules, reader mistakes,
wrap, rows), `leak_guard.rs` (new, pure: tile compare, what to read, the publish
decision, sticky covers, the 400 ms limit), `screen_text.rs` (the engines moved
out of `say_point_ocr.rs`, Point unchanged).
**Done when:** table tests for each rule and each listed miss; a random-order
test (reads that finish late, fail, or cross a hide) never publishes an unread
changed tile without a cover; Point's tests pass unchanged; the types that hold
text don't compile with `Debug`.

### Slice S2: Mac, read first, then show

**Touches:** `preview_screen.rs` (the ScreenCaptureKit callback hands the frame
to the guard; the guard publishes through the same gate, for `RoomScreenCapture` too), `leak_guard_stage.rs`
(new: one low-priority worker of its own, latest frame wins), the pictures and covers on the **graphics card**: each changed frame is copied
at once into our own pool of buffers (as `camera_effect_metal.rs` does), and the
covers are drawn there with Metal, never into ScreenCaptureKit's buffer and never
through `create_bgra_iosurface`, which would move 2 GB a second through the CPU at
4K60; `dirtyRects`, not read today; `scene_pictures` in `screen_capture.rs` and
its call in `main.rs`, which ask only Hide screen's gate today, `recording.rs` (the legacy
refusal), the RPCs `leakGuard.set` and `leakGuard.status` (counts only),
`capture_health.rs` (a held picture is not a freeze).
**Watch:** the capture queue is 3 buffers deep
(`PREVIEW_SCREEN_CAPTURE_QUEUE_DEPTH`) and is set when the stream starts, so a
switch in the middle of a recording can't rely on a deeper one. Copying out at
once gives each buffer back before the read. The tile compare locks our copy, not
the capture's: zero-copy frames have no CPU bytes. A scene switch waits for one
full read, so plan 210's 150 ms switch budget is measured again.
**Done when:** `pnpm smoke:leak-guard` passes on macOS with both control runs,
`smoke:smart-scenes`, `smoke:recording-studio` and `smoke:record-latency:gate`
pass with it off and on, and the budget table is filled in.

### Slice S3: The joke value

**Touches:** `overlay_raster/fake_value.rs` (new), `leak_guard.rs` (joke or
plain).
**Done when:** golden pictures for dark, light and coloured backgrounds; each
"unsure" case gives the plain cover; no input text can reach the drawing (the
function takes a box, two colours and a kind, not a string).

### Slice S4: The control

**Touches:** the Scene page's Hide screen section (a row under the password
apps) and the Studio's Screen row, the status chip, ⌘K, a private "covering more
than it needs to" line, `docs/ui-copy.md`, `CONTEXT.md` ("Leak guard"; _avoid_:
protect, secure, censor, redact).
**Done when:** design guards pass; the owner sees the control on a Live page
before it merges; the first time it is turned on, it shows what it can miss.
**Out of scope:** remote, Stream Deck and agent control. An agent must never be
able to turn it off.

### Slice S5: Windows

**Touches:** `windows_d3d11_session.rs` (stay on the store's picture while on. The session has its own capture, so
turning on in the middle of a recording keeps the last picture already on air
until the store has its first read one, 400 ms at most, then the plain cover;
turning off goes back the way Show does. `capture_route_bgra` also empties the
cursor facts in `recording.rs`, so check the pointer is drawn once), the
changed-area hints, which nothing reads today, both publish points (texture and CPU store:
one read, both covered), 4K read in halves, the crash dump fix above.
**Done when:** the smoke passes on a Windows box on both the graphics card and
the CPU route, and a forced crash dump holds no planted secret.

### Slice S6: Smooth scrolling

**Done when:** a page scrolled at normal speed shows at least 24 pictures a
second in the recording, with the judge finding nothing, and a moved area that is
off by one pixel falls back to a read.

### Slice S7: Linux

Starts only when a reader does a full 1080p page within 250 ms on a normal
laptop. Until then the control says: "Not on Linux yet. Reading a full screen
takes too long here."

### Slice S8: Your own list (later)

The creator adds words, or picks their `.env` file. Exact values are far easier
to find than shapes, and this is the only honest way to catch a bare password.
The values stay in memory, are read again at each start, and are never copied to
our settings. Needs its own short plan and the owner's yes.

## Risks

- **False trust, the main one.** A creator who believes it "protects" opens
  things they would have hidden. The copy, the first-use note and the visible
  list of misses are part of the feature, not extras.
- **The Mac's fast reader may be bad at random strings.** S0.
- **A choppy scroll looks broken.** S2 shows it to the owner before S6 is
  promised.
- **Wrong covers in a tutorial.** Rule 3 is strict, and "Leave this alone".
- **The Windows route costs speed** on small graphics chips. S5.
- **Two readers at once** (Point and Leak guard). Leak guard goes first; a Point
  phrase waits at most one read.
- **Sound against screen** when a system-audio video plays in a window: its
  picture passes through (rule 4), subtitles may trail.

## Out of scope

Paste guard. Emails, names, addresses and card numbers. The camera picture.
Speech. Cleaning files that already exist. The Electron app.

## Review changes

Neon (the planner of plan 283) read the plan against `origin/main` `0c94bb2b0`
on 2026-12-22 and sent seven findings, then a full review (NEEDS CHANGES, 12 findings, seven of them the same). Each was checked in the code, and all were folded in.

| Finding                                                                                                 | Change                                                                             |
| ------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| macOS frames have no CPU bytes; drawing covers through a new IOSurface is a full CPU round trip a frame | S2 copies and draws with Metal; the GPU row and budget say so                      |
| The capture queue depth is fixed when the stream starts, so turning on mid-recording would starve it    | S2 copies out at once instead of holding capture buffers                           |
| No changed-area hint is read today, and Windows has it only on newer builds                             | Rule 1, S2 and S5 say so; the full compare must fit the budget                     |
| Windows: the session's own capture could put a raw frame out at the switch                              | S5 keeps the last picture on air until the first read one                          |
| The pointer rule could hide a password revealed under the pointer                                       | Only while the pointer moves; a smoke case and a bug put back                      |
| The playing-video rule could pass a faint scrolling log                                                 | Never where text or a cover was; in S0, the smoke and the bugs                     |
| Apple's accurate level can stall 15 to 30 s at first use                                                | Warmed before it counts as on                                                      |
| Small: the pickers' screenshots need their own check                                                    | In S2 (found here too, before the review came in)                                  |
| **High: a talk show that shares another screen opens its own capture with its own store**               | The guard sits at every capture's publish point; outputs table, S2 and the smoke   |
| Hide, a secret appears, Show; turning on with a secret next                                             | Two more smoke cases                                                               |
| The judge needs a tolerance for encoded colour                                                          | In the tests                                                                       |
| Raw pictures can stay in spare buffers                                                                  | Overwritten and dropped                                                            |
| A click can be heard before it is seen in B                                                             | Said next to the table                                                             |
| Hosted machines are a poor judge of speed                                                               | S0 records processor time too; a time can pass there but never stop the work there |

## Sources

- ScreenRedactor (Windows; reads locally, holds the stream back 400 ms by
  default, black box or blur, says it can't guarantee):
  https://github.com/KecksKruemmel/ScreenRedactor
- MightyMouse (macOS; blurs keys, gives no delay and no list of misses):
  https://getmightymouse.com/stream/for-coding-streamers/
- Fake values in a browser add-on:
  https://privacyblur.co/use-cases/developers-api-keys/
- Changed areas on macOS:
  https://developer.apple.com/documentation/screencapturekit/scstreamframeinfo/dirtyrects
- Apple's two reading levels:
  https://developer.apple.com/documentation/vision/recognizing-text-in-images
- Leaving memory out of Windows error reports:
  https://learn.microsoft.com/en-us/windows/win32/api/werapi/nf-werapi-werregisterexcludedmemoryblock
- Sound and picture timing limits: ITU-R BT.1359-1
