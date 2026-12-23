# Leak guard S0: can the built-in readers do it? (2026-12-23)

Plan 282, S0. **Result: STOP on both systems.** On screens the rules' author
had never seen, the built-in readers hid the whole secret in 78 % of the cases
on the Mac and 38 % on Windows. The rule asked for 95 % and stops under 90 %.
No app work follows without a new decision by the owner.

## What was measured

The readers Videorc ships for Point, on drawn screens with invented keys, by
`scripts/leak-guard-bench` (#3343). Hosted run
[51292901907](https://github.com/TheOrcDev/videorc/actions/runs/51292901907)
at `dae75776e`.

| System  | Machine                                                   | Readers                                                      |
| ------- | --------------------------------------------------------- | ------------------------------------------------------------ |
| macOS   | 15.8.3, Apple M1 (Virtual), 3 cores, 7 GB                 | Vision `fast` (what Point ships) and `accurate`              |
| Windows | Server 2025 (10.0.26100), AMD EPYC 9V74, 4 threads, 16 GB | `Windows.Media.Ocr`, `shrunk` (what Point ships) and `parts` |

**How it stayed honest.** The rules were changed with the author's own 82 screens
and 94 pages of our code only, then frozen in `68e906b83`. Neon's 80 screens
(`held-out.mjs`, sha256 `92125033…`) were scored once, after that, from the
reads of the same run (sha256 of `reads.jsonl`: macOS `3099547daab2e470`, Windows
`dc60eb5767ca1364`). They are now used up: changed rules need new unseen screens. In
every report the control held: with no covers, the judge saw 199 of 199 secrets.

## Against the stop rule, on the unseen screens

| Listed secrets, letters of 12 screen px and up | Pass    | Stop        | Mac `fast`                   | Mac `accurate`    | Windows `shrunk`            | Windows `parts`   |
| ---------------------------------------------- | ------- | ----------- | ---------------------------- | ----------------- | --------------------------- | ----------------- |
| Whole secret covered                           | 95 %    | under 90 %  | **137 of 176, 77.8 %: STOP** | 79 of 176, 44.9 % | **67 of 176, 38.1 %: STOP** | 70 of 176, 39.8 % |
| 95 % range                                     |         |             | 71 to 83 %                   | 38 to 52 %        | 31 to 45 %                  | 33 to 47 %        |
| Harmless pages with a wrong cover              | 1 in 20 | over 1 in 5 | **5 of 20: STOP**            | 3 of 19           | 4 of 20: in between         | 4 of 20           |

Twenty harmless pages are few: the range of 5 of 20 is 11 to 47 %. On the 94
pages of our own code, wrong covers were on 2 (Mac `fast`) and 3 (Windows
`shrunk`). The catch rate alone is a stop.

On the author's own screens the frozen rules gave 287 of 303 (94.7 %) on Mac
`fast` and 65 of 303 (21.5 %) on Windows `shrunk`. Before the rules were
changed it was 156 and 54.

## Reader or rules?

- **Windows: the reader.** It leaves whole lines out. In 74 of 176 unseen
  secrets it returned no text at all where the secret stands, so even perfect
  rules could not reach 60 %.
- **Mac `fast`: both.** It saw something at every secret, but misspells random
  strings and puts false spaces in them. The misses are mostly passwords (8 of 16
  covered), passwords in a URL (6 of 13), private keys (1 of 4), long web tokens
  (5 of 9) and bot tokens (1 of 4), some of them for want of a rule.
- **The same rules on another reader.** Videorc's own Linux reader (PP-OCRv5) read
  the same unseen pictures on Warchief: 161 of 176 (91.5 %) on the Mac's pictures
  and 158 of 176 (89.8 %) on the Windows ones, wrong covers on 2 and 3 of 20
  pages. Much better, still not a pass, and slow: 0.66 to 0.71 s for a full editor
  page there on 2026-12-22, against a limit of 0.12 s.
- **Only known key shapes,** the plan's smaller choice: 92 of 113 (81 %) on the
  Mac and 37 of 113 (33 %) on Windows. Also under the line.

## Time and load

The worse of two runs. A hosted machine is virtual and shared, so a time that
fails there settles nothing.

| 95 % within, or cores busy              | Pass   | Stop   | Mac `fast`                     | Mac `accurate`              | Windows `shrunk`               |
| --------------------------------------- | ------ | ------ | ------------------------------ | --------------------------- | ------------------------------ |
| A few changed rows, smallest safe piece | 40 ms  | 100 ms | 66 ms (66 px read)             | 5.4 s (528 px read)         | no size passed, see below      |
| Full editor page, 1080p                 | 120 ms | 250 ms | 261 ms                         | 6.9 s                       | 212 ms                         |
| Full editor page, 1440p                 | 150 ms | -      | 379 ms                         | no words in 48 of 48 reads  | 369 ms                         |
| Scrolling without a stop                | 1 core | 2      | 0.94, at 4 to 6 reads a second | 2.01, at 0.2 reads a second | 0.98, at 4 to 5 reads a second |

- Typing on Mac `fast` kept 0.07 of a core busy. Memory at most: 105 MB on the
  Mac, 75 MB on Windows, while scrolling.
- Windows found nothing in 2 of 12 strips when 66 or 132 px were read, never
  with 264 px or more (53 to 62 ms).

- "No size passed" on Windows is partly a flaw in the rule we set beforehand. It
  compares letters a read, and the reads that came back empty at 66 px were the
  strips with little text, which lifts that size's average. By all letters
  together, 264 px gave 99 % of the best size. Taken that way the Windows time is
  62 ms: over the 40 ms, and unsettled. It changes nothing about the result.

## What a hosted machine leaves open

- **Speed.** A real Mac or PC may be faster. That can't rescue the result: what is
  not read, or misread, is missed at any speed.
- **Apple's `accurate` level.** It found no words at all on 10 of 80 unseen screens
  and on every 1440p page, and took seconds. That is odd enough to suspect the
  virtual graphics. On a real Mac it may read much better. It would also have to be
  some 50 times faster than here to pass. Not measured.
- **Windows 11.** The hosted machine runs Windows Server 2025. The reader is the
  system's own, so another version can differ.
