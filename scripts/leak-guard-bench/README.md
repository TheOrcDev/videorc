# Leak guard bench

Plan 282, S0. One question: can the text readers built into macOS and Windows
find keys on a screen, fast enough and well enough? It ships nothing: its own
workspace, no app code changed, and nothing in the app calls it.

It measures the **shipped** readers. `build.rs` takes them out of
`crates/videorc-backend/src/say_point_ocr.rs` at build time, so there is no copy
to go stale, and the build fails if that file changes shape.

## The four sets of screens

| Set        | What                                                                                   | Counts for the stop rule |
| ---------- | -------------------------------------------------------------------------------------- | ------------------------ |
| `tuning`   | Written by the rules' author, who looks at it while changing the rules                 | No                       |
| `held-out` | Written by another model. The rules' author opens it only after the rules are frozen   | **Yes**                  |
| `our-code` | 94 pages of this repository, picked by a seed. One rule was changed after a look at it | False covers             |
| `load`     | For time, processor and memory only                                                    | -                        |

Every secret is invented and drawn from a seed. Key shapes are put together from
pieces, so nothing key-shaped stands in a file.

**The order that keeps it honest:** run, change the rules with the `tuning`
reads only, commit (that is the freeze), then score `held-out` once from the
same reads. If the rules change after that, the held-out set is used up and a new
one is needed.

## The judge

It never reads text. It knows where each secret was drawn, finds the ink there,
and counts what no cover hides. A secret counts as covered when less than half a
letter shows; "partly" is a miss. Every report starts with its control: with no
covers, the judge must see every secret in full.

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
the system does for it elsewhere is not in it. How well a key is found, and how
often something harmless is covered, should not depend on the machine, but can
depend on the system's version.
