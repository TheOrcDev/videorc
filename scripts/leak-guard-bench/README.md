# Leak guard bench

Plan 282, S0. One question: can the text readers built into macOS and Windows
find keys on a screen, fast enough and well enough? It ships nothing: its own
workspace, no app code changed, and nothing in the app calls it.

It measures the **shipped** readers. `build.rs` takes them out of
`crates/videorc-backend/src/say_point_ocr.rs` at build time, so there is no copy
to go stale, and the build fails if that file changes shape.

## The four sets of screens

| Set        | What                                                                                                                                         | Counts for the stop rule |
| ---------- | -------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------ |
| `tuning`   | Written by the rules' author, who looks at it while changing the rules                                                                       | No                       |
| `held-out` | Written by another model. The rules' author opens it only after the rules are frozen                                                         | **Yes**                  |
| `our-code` | 94 pages of this repository, picked by a seed. A few rules were changed after a look at them: long names with digits, words such as `string` | False covers             |
| `load`     | For time, processor and memory only                                                                                                          | -                        |

Every secret is invented and drawn from a seed. Key shapes are put together from
pieces, so nothing key-shaped stands in a file.

**The order that keeps it honest:** run, change the rules with the `tuning`
reads only, commit (that is the freeze), then score `held-out` once from the
same reads. If the rules change after that, the held-out set is used up and a new
one is needed.

## The judge

It never reads text. Every screen with a secret is drawn twice, with and without
the letters of its secrets, so what differs is their ink. The judge counts the ink
no cover hides. A secret counts as covered when less than a quarter of a letter
shows; "partly" is a miss, and "not a trace left" is counted beside it. Every
report starts with its control: with no covers, the judge must find ink in every
secret and see all of it. If not, no number in the report counts.

A screen that was not read, or in which no words were found, counts against the
reader: its secrets show, and it is no clean page. Wrong covers are counted on pages with and without secrets, and so
is how much a right cover hides besides its secret.

## Time and load

Each kind of load runs in a process of its own, twice, and the worse run counts.
Every picture is full of text. A read that fails or finds no words is counted, its
time is left out, and the row it belongs to is a **NO PASS**: a reader that does
nothing is fast. The same picture is then read once more, only to tell whether it
always fails. A few changed rows are cut out of the picture first, and that is in the time.
A whole picture comes ready from the capture, so making it is not. On Windows,
`shrunk` is what the app does today (at most 2560 px a side) and `parts` reads a
larger picture in overlapping parts, with every pixel.

**How much must be read for a few changed rows?** In the first hosted run Windows
found nothing in a strip of three clear lines (and Apple's accurate level found
nothing on a full page, once). So the same rows are also read with
more of the screen around them: 66, 132, 264 and 528 px. The rule that decides was
set before any of these numbers existed: the smallest piece that is safe in every
run. Safe means that no read came back empty, and that a read gave at least 95 % of
the letters the best size gave in that run. If even 528 px came back empty once, no
size is safe. The time of that piece is the one held against the 40 ms of the stop
rule, and typing is judged in it too. No such piece is a NO PASS.

Apple's accurate level gets fewer reads, and only the pages the stop rule asks
about; it took seconds a page on the hosted Mac.

## Running it

```sh
npm ci && node screens/render.mjs shots     # needs Chrome; CHROME=<path> for another one
cargo run --release -- load shots load.json
cargo run --release -- read shots reads.jsonl
cargo run --release -- score shots reads.jsonl load.json tuning,our-code
```

`load` and `read` need macOS or Windows. `score` runs anywhere, so the rules can
be tried again on reads made elsewhere.

Hosted: the `Leak guard bench` workflow, started by hand, or before it is on main
by the label `leak-guard-bench` on its pull request.

## What a hosted machine can't say

It is virtual, shared and has few cores, and as far as we know Apple's reader gets no Neural Engine
there. A time that passes there should pass on a real Mac or PC. A time that
fails there settles nothing. Processor time here is this process's own: work that
the system does for it elsewhere is not in it. How well a key is found, and how often something harmless is covered, should not depend on the machine, but can depend on the system's version. Apple's accurate level is the exception to doubt: on the hosted Mac it found no words on whole pages, which may be the virtual graphics.

## The result

Stop, on both systems: `docs/acceptance/2026-12-23-leak-guard-s0.md`. The held-out set is used up: changed rules need new unseen screens.
