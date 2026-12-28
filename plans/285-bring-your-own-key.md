# Plan 285: Bring your own key (BYOK)

> **Executor instructions**: nothing here starts before the owner has answered
> the questions in "Owner questions". Work the slices in order. Each slice
> names what proves it done. If something in "STOP conditions" happens, stop
> and report. PRs are drafts until their batch is done (`AGENTS.md`, "Pull
> Requests And Merging"). This repository is public: our costs, limits, income
> and user counts never go into this file, a PR or a commit.

## Status

- **Asked by** the owner on 2026-12-28 (W282): "lets plan out BYOK for
  Videorc".
- **State**: PLAN ONLY. No code, no sign-ups, no keys used. The questions are
  on the Live page "BYOK: bring your own key".
- **Base**: `origin/main` `fbff9733e` (2026-12-28).
- **Scope**: the native app and the backend on macOS, Windows and Linux, plus
  website text. Not the legacy Electron UI.
- **Route**: one model builds, another reviews every slice and writes the leak
  tests' hiding places, so that the author of the rules never writes their own
  exam.
- **Reviewed** by Neon on 2026-12-28: 11 findings, checked against the code and
  folded in.

## What the streamer gets

Paste a key from an AI company you already pay, and Videorc's AI runs on it.
Your computer talks to that company directly. Videorc's servers see neither the
key nor what is sent.

## 1. What uses AI today

Read from the code on 2026-12-28. "Cloud" means the app calls Videorc's website,
which checks Premium and calls the provider with Videorc's key, mostly through
Vercel's AI Gateway.

| Feature                                                  | What it needs                                                                                                                      | Where the call is made                                                                                              | Plan today                           | Own key?                                       |
| -------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- | ------------------------------------ | ---------------------------------------------- |
| Live captions, host                                      | Streaming speech; 3 s pieces as the fallback. xAI Grok speech to text                                                              | App opens the gateway's socket with a one-use token from the website (`captions.rs`); pieces go through the website | Premium                              | **First**                                      |
| Captions for guests on stage                             | A second stream of the same kind (`captions/guest_lane.rs`)                                                                        | Same                                                                                                                | Premium                              | Later: guests were told where their voice goes |
| Sidekick listening, voice commands, spoken markers       | Speech in 3 s pieces, or the caption stream when that is open (`fast_stream_wanted`, `captions.rs`)                                | Same                                                                                                                | Premium                              | With Sidekick                                  |
| Point, spoken ("look at this")                           | The fast speech stream. What it means is a fixed word list on the computer (`say_point.rs`)                                        | Same                                                                                                                | Premium; the Point here key is free  | Question 5                                     |
| Point, words on screen                                   | Built-in readers on macOS and Windows, a small bundled reader on Linux                                                             | On the computer                                                                                                     | With Point                           | No key needed                                  |
| Sidekick Live reading chat                               | A small text model and a decision model, one call every 8 to 20 s                                                                  | Website                                                                                                             | Premium                              | **Second**                                     |
| Sidekick "talking about this" and unknown voice commands | The decision model, within 2 s                                                                                                     | Website                                                                                                             | Premium                              | Later: no public twin of that model            |
| Sidekick greetings, planner (`/sidekick …`), memory      | A small text model                                                                                                                 | Website                                                                                                             | Premium. Template greetings are free | With Sidekick, after the tick                  |
| AI chat read of the stream watchdog                      | The decision model                                                                                                                 | Website                                                                                                             | Premium. The phrase match is free    | Later                                          |
| Clean cut                                                | Word-for-word speech with word times (Deepgram by default), then a text model                                                      | Website                                                                                                             | Premium                              | Later                                          |
| New avatar, avatar moves                                 | An image model and a vision model                                                                                                  | Website                                                                                                             | Premium                              | No: the result is tuned to one model           |
| Stream report and its email                              | No AI in the email: numbers only (`stream_report.rs`). With Sidekick's memory on, the report in the app adds two written sentences | Website, for those sentences                                                                                        | Free; the sentences are Premium      | With Sidekick                                  |
| Titles, descriptions, SEO                                | Not in the app since plan 119 S4. A connected agent can do it (below)                                                              | —                                                                                                                   | —                                    | Not part of this plan                          |
| Translation                                              | Not a feature. Sidekick only words a foreign question in English                                                                   | —                                                                                                                   | —                                    | —                                              |
| Noise reduction (live)                                   | RNNoise                                                                                                                            | On the computer                                                                                                     | Free                                 | No key needed                                  |
| Noise Cleanup (a recording)                              | FFmpeg filters                                                                                                                     | On the computer                                                                                                     | Premium                              | No key needed                                  |
| Camera background                                        | Vision and Metal (macOS)                                                                                                           | On the computer                                                                                                     | Free                                 | No key needed                                  |
| AI agents over MCP (`docs/agents-mcp.md`)                | The person's own Claude, Cursor or Codex                                                                                           | Their app                                                                                                           | Free                                 | Already "bring your own AI"                    |

Three findings that shape the plan:

1. **One speech task serves every reader.** Captions and Point hold a fast
   stream; Sidekick's listening and spoken markers join it, or use 3 s pieces
   when it is closed. The engine is built so that there is never a second paid
   stream. A key for captions is nearly a key for all of them, so the plan must
   say on purpose which ones may read it.
2. **Sidekick's instructions are not in the app.** Prompts, answer schemas and
   the cleaning of answers live on the website, in a private repository. Direct
   calls mean porting them to Rust, where they become public under AGPL.
3. **The app switches live captions off on Linux**
   (`captions_platform_unavailable_reason`), saying the microphone goes straight
   to FFmpeg. The engine's sound mix now offers its audio to captions on Linux
   too (`session_audio.rs`), so the reason may be out of date. S3 finds out; until
   then the answer for Linux is no.

## 2. Which keys

Facts from official pages, read on 2026-12-28. Prices are in US
dollars, before tax, and will change. Links are in "Sources".

### Speech, live

| Provider                         | Plain key on a socket          | Audio                                                                 | Word times | Serbian                                                     | Price per hour                                                                                            | Notes                                                                                                                         |
| -------------------------------- | ------------------------------ | --------------------------------------------------------------------- | ---------- | ----------------------------------------------------------- | --------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| **Deepgram** Nova-3              | Yes, `Authorization: Token …`  | Raw 16 kHz PCM, as the app already makes                              | Yes        | Listed                                                      | $0.29 one language, $0.35 multilingual (labelled promo pricing; $0.46 and $0.55 before). Key terms +$0.08 | $200 free credit without a card. `mip_opt_out=true` keeps a request out of model training                                     |
| **Soniox** `stt-rt-v6`           | Yes, `Authorization: Bearer …` | Raw 16-bit PCM                                                        | Yes        | Listed; S0 checks the script (our research says Latin only) | $0.12, billed by tokens                                                                                   | Says it stores no real-time audio or transcripts and never trains on them. No free credit found. Up to 300 minutes per socket |
| **xAI** Grok speech to text      | Yes, `Authorization: Bearer …` | Raw 16 kHz PCM                                                        | Yes        | Not listed (Croatian and Bosnian are)                       | $0.20                                                                                                     | The engine Videorc uses today. Its page says client apps should go through a backend: S0 settles that first                   |
| **OpenAI** `gpt-live-transcribe` | Yes                            | 24 kHz PCM in base64; the app must mark the end of each phrase itself | No         | Accepted per our research; S0 checks                        | $1.02                                                                                                     | One key for speech and chat, at three to five times the price                                                                 |
| ElevenLabs Scribe                | Yes                            | PCM                                                                   | Yes        | Listed                                                      | $0.22 to $0.39                                                                                            | Trains on self-serve audio unless the person turns it off in their account; the no-logging request is Enterprise only         |

Looked at and left out: Google Gemini Live (10-minute sessions, no word times),
Google Cloud Speech (no plain key), Groq (files only), AssemblyAI and Speechmatics
(no live Serbian), Mistral (live Serbian unclear, no word times), Gladia (trains
by default, two-step sockets), OpenRouter (alpha, no common format).

### Chat (Sidekick)

Any text model that follows a strict answer format within about 9 seconds.

| Provider                                        | Why                                                                                                                                                                              | First version                             |
| ----------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------- |
| **OpenAI**                                      | `gpt-6-luna` costs $0.10 in and $0.50 out per million tokens. The same key can do captions                                                                                       | Yes                                       |
| **OpenRouter**                                  | One key for many models, a spending limit on every key, and a browser sign-in that needs no pasting (PKCE, localhost allowed)                                                    | Yes                                       |
| **Anthropic**                                   | Console API key only: Anthropic does not allow other apps to use a Claude subscription login. Its OpenAI-style address ignores `strict` on tools, so it needs its own adapter    | Next                                      |
| **Google Gemini**                               | On the free quota Google may use the content, with human reviewers, and says not to send personal information. In the EEA, UK and Switzerland apps may use only the paid service | Next, paid keys only, and the app says so |
| **xAI**                                         | Cheapest text model $1.25 in and $2.50 out                                                                                                                                       | Next                                      |
| **Local server** (Ollama, LM Studio, llama.cpp) | Free to run, nothing leaves the computer                                                                                                                                         | Question 4                                |

A streamer pays roughly this much an hour: captions $0.12 to $0.35 (OpenAI
$1.02); Sidekick reading chat $0.10 to $0.30 on `gpt-6-luna` (an estimate, not a
measurement).

**No quality claim.** Nobody has compared these engines on a streamer's voice.
S0 does, before any copy calls one "best".

## 3. Where the key lives, and who calls

|                                   | A. On the computer, app calls directly | B. Through Videorc's server                      |
| --------------------------------- | -------------------------------------- | ------------------------------------------------ |
| Who can read the key              | The person's own user account          | Also Videorc, its host, and anyone who breaks in |
| Who sees chat and voice           | The chosen provider                    | Videorc and the provider                         |
| If videorc.com is down or blocked | Keeps working                          | Stops                                            |
| Delay on speech                   | One hop                                | Two                                              |
| Cost to Videorc                   | None                                   | Traffic, storage, on-call                        |
| Changing prompts                  | Needs an app release                   | At once                                          |
| Prompts                           | Public                                 | Stay private                                     |
| Works without an account          | Yes                                    | No                                               |

**Decision: A.** B turns Videorc into a store of other people's payment
credentials. The two things A gives up are written into the slices: prompts ship
with the app, and a provider's breaking change waits for an app update.

### Storage

Today's secrets (stream keys, sign-ins) sit in one file that only the user can
read on macOS and Linux, and in a DPAPI-protected file on Windows
(`secrets.rs`; owner decision 2026-06-11, because the macOS keychain asked for a
password on every unsigned development build). An AI key can spend money, so it
goes one step further. That older decision stays for everything else.

| System            | Where                                                                                                                                                                                                           | If that isn't there                                                                         |
| ----------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| macOS, signed app | The keychain that asks no password (Data Protection), owned by `Videorc.app`. The backend can't: it is signed without a profile, and a keychain group would kill it at start (`entitlements.mac.inherit.plist`) | Refuse and say why. Development builds keep the file store                                  |
| Windows           | The backend's existing DPAPI store                                                                                                                                                                              | Refuse and say why                                                                          |
| Linux             | Secret Service (GNOME Keyring, KWallet, KeePassXC), through the app's existing client in `platform/linux/secrets.rs`                                                                                            | Keep the key in memory until Videorc closes, and say so. Never a plain file, never silently |

- The backend makes the calls and holds the key in memory only. On macOS and
  Linux the app reads the store and hands the key over the authenticated local
  socket at start and after Save; the backend never sends it back.
  `ai.keys.status` answers provider, saved or not, when, and the last check. No
  part of the key, not even the last four characters.
- One item per provider. Signing out of Videorc doesn't touch it, nor the consent
  for it. Today a sign-out ends captions and clears the Cloud AI consent; both
  stay so for Videorc's cloud only.
- **Remove** stops anything using the key, scrubs the log buffer of it, deletes
  the item, reads the store back to prove it is gone, and wipes the copies in
  memory. The app then says the key still works at the provider and links to where
  to delete it there. It can't promise anything about old backups of the computer,
  and doesn't.
- **Linux's `remove()` isn't good enough for that today.** With a locked
  KeePassXC it finds nothing and reports success; it leaves a locked duplicate
  behind; and it dismisses the keyring's own question. It must unlock as `read()`
  does, answer the question, and fail when any match is left. The availability
  probe also has to run again on Save, Check and Remove, not only at start.
- The Linux client sends the key to the keyring unencrypted over the session bus
  ("plain" session), where the user's own programs could listen. S1 moves it to the
  encrypted session the Secret Service offers.

### Where the key must never appear

| Place                              | Rule                                                                                                                                                                                                                                                                                                                                                       | Proof                                                           |
| ---------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------- |
| Logs and errors                    | A `Secret` type that prints `<secret>`, has no `Serialize`, and is only opened at the request header. Provider error bodies are mapped to our own words and never logged (some echo part of the key)                                                                                                                                                       | Canary test                                                     |
| Support bundle                     | **Gap today:** `looks_like_inline_secret` knows `sk-`, `ghp_` and `xoxb-`, not `xai-`, `AIza` or `gsk_`, some keys have no prefix, and it only splits on spaces, so `{"key":"…"}` passes. Session titles and device sections skip it. Last pass over the whole finished file: every saved key by exact value, plain and URL-encoded, then the known shapes | Canary test with shapeless keys, also right after Remove        |
| Crash reports                      | Windows dumps leave out the heap but keep stacks. Keep the key in one small buffer of its own, wiped after use, on Linux in its own memory page marked "don't dump". The HTTP library copies the header: short-lived, and written down as the limit. The app's own crash log is covered too                                                                | Forced crash of app and backend, search the dump                |
| Screenshots, recordings, streams   | The field is always masked with a fixed number of dots. No "show" button. `input.rs` keeps masked text out of the accessibility tree and the right-click menu; copy and cut by keyboard must be refused as well. The field and its undo history are dropped on Save                                                                                        | Look at pixels and the tree while recording; press copy and cut |
| MCP answers                        | `ai.keys.*` is refused to agents and is in no tool; `get_settings` never lists it                                                                                                                                                                                                                                                                          | Leak scan in `smoke:agent-mcp`                                  |
| Phone and Stream Deck              | Never on `LAN_EVENTS` or the remote allowlist                                                                                                                                                                                                                                                                                                              | `smoke:remote-lan`, `smoke:remote-control`                      |
| Command line, environment          | Never passed to a child process                                                                                                                                                                                                                                                                                                                            | Test on the spawned environment                                 |
| Database, settings, test snapshots | Only the provider's name is stored there                                                                                                                                                                                                                                                                                                                   | Canary search over the whole profile folder                     |
| Network                            | Only the provider's fixed host over TLS. No redirects. A custom address never receives a key saved for another provider. System proxies are honored: some networks need them, and TLS keeps the header closed to them                                                                                                                                      | Test with a redirecting server and a proxy                      |

### Safe while live

- Pasting is safe on air: the field shows dots from the first character, and
  the clipboard is cleared after saving if it still holds the key. Clipboard
  history programs (Windows + V, Klipper, Raycast) may keep their own copy, and
  the help page says so.
- The unsafe place is the provider's own web page, which shows a new key in
  plain text. While recording or live, **Get a key** is off and says: "Your
  screen may be on stream. Do this before you go live."
- Changing or removing a key while it is in use asks first, because captions or
  Sidekick stop.

## 4. Product

### Who it is for

People who already pay an AI company, people who won't send their voice through
one more server, people in countries or budgets where Premium doesn't fit, and
open-source users who would patch it in themselves.

### Free, Premium or separate

| Choice                    | Good                                                                                                                                                                                             | Bad                                                                                                                                         |
| ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------- |
| **A. Free (recommended)** | Fits the rule Premium was built on: people pay for what Videorc pays to serve. Honest for an AGPL app, where a locked key field can be unlocked by anyone who builds it. A reason to try Videorc | Some Premium subscribers who only want captions will switch. More setup questions in support                                                |
| B. Part of Premium        | Protects income from captions                                                                                                                                                                    | People pay twice for one thing, and the loudest complaint about BYOK elsewhere is exactly that. Trivial to remove from an open-source build |
| C. A separate small plan  | Some income from people who won't take Premium                                                                                                                                                   | A third price to explain, billing work, and the same complaint                                                                              |

What still needs Premium under A: everything Videorc runs or pays for (captions
and Sidekick with no key and no setup, Videorc Cloud hours, guests, cloud
recordings, avatars, Clean cut until its slice) and Noise Cleanup, which is
unchanged.

A Premium member may use a key too. Per feature the app shows one choice:
**Videorc's cloud** or **My key**.

### What a person sees

- **Settings → AI**, a new tab between Remote and About. Left: _Your keys_, one
  row per provider with a masked field, Save, Check, Remove and _Get a key_.
  Right: _What uses them_, one row per feature with its source.
- **First use asks for consent and names the company**: "Send your microphone to
  Deepgram?" Today's Cloud AI consent names Videorc's cloud and doesn't cover
  this.
- **Check** makes one free call (list models, or read the key's own project) and
  says what works: "Works. Captions only." Where the company doesn't tell the
  balance (OpenAI lists models for an empty account), it says "Key accepted. Your
  balance shows when you start." It never sends audio or chat.
- **Usage hint**, counted on the computer: "This month: 6 h 10 min of captions,
  about $2.16 at Deepgram's price on 28 Dec 2026." The provider's bill is
  what counts, and the text says so. No amount for a model whose price we don't
  know.
- **Spending**: the app links to the provider's own limit page. It also keeps the
  same daily call ceilings as the cloud, so a fault can't run up a bill. Someone
  who reaches one on a very long stream sees why, and can go on for that day.

### When the key doesn't work during a stream

The stream and the recording never stop, viewers never see an error, and the app
never switches company on its own.

| What happened                                                         | Captions                                                                               | Sidekick                                         | What it says                                                                       |
| --------------------------------------------------------------------- | -------------------------------------------------------------------------------------- | ------------------------------------------------ | ---------------------------------------------------------------------------------- |
| Wrong or deleted key (401, 403)                                       | Stop, clear the last line                                                              | Stops                                            | "Deepgram didn't accept your key. Captions are off. Your stream is fine." Fix key… |
| Empty balance, spending limit (402, some 429, some 400)               | Stop                                                                                   | Stops                                            | "Your Deepgram balance is used up. Add credit there, then try again."              |
| Too many requests (429 with a wait)                                   | Retry with growing waits                                                               | Skips a turn                                     | Nothing for 30 s, then one quiet line                                              |
| Slow or no answer                                                     | Lines later than 5 s are dropped, never shown late. Reconnect with the existing limits | Skips a turn; after three, says so               | "Captions are behind. Videorc is reconnecting."                                    |
| Model gone (404)                                                      | Stop                                                                                   | Falls to that provider's next listed model, once | "OpenAI no longer has this model."                                                 |
| The company's longest session is near (OpenAI 60 min, Soniox 300 min) | Open the next socket first, then hand over, as the cloud stream does today             | —                                                | Nothing                                                                            |
| Videorc's own daily ceiling                                           | —                                                                                      | Pauses                                           | "Sidekick reached today's safety limit." Go on today                               |

Status codes can't be read the same way for everyone, so each provider has its
own table, tested against its fake: OpenAI answers 429 both for "too fast" and
for an empty balance, Gemini answers 400 for a wrong key, others answer 400 for a spending limit, and
OpenRouter names
in the 402 whether the account or the key's own limit ran out. An answer we
don't know counts as a passing fault: retry, then stop.

Premium members get one more switch, off by default: **Use Videorc's cloud if my
key fails**. It is off because it sends voice and chat to a different company
than the one they chose.

## 5. How other apps do it

Only what we read on official pages on 2026-12-28; opinions are marked.

| App               | Own key costs                           | Who sees the request                                                                | What a key doesn't cover                  | Key kept in     |
| ----------------- | --------------------------------------- | ----------------------------------------------------------------------------------- | ----------------------------------------- | --------------- |
| Zed               | Free                                    | Straight to the provider                                                            | Zed's own edit predictions                | System keychain |
| VS Code (Copilot) | Free                                    | Straight to the provider, except keys an organization manages                       | Inline completions, search index          | System keychain |
| Raycast           | Needs Pro                               | Through Raycast's servers for Anthropic, Google and OpenAI; straight for OpenRouter | Some server tools                         | On the device   |
| Cursor            | Needs a paid plan for its main features | Through Cursor's servers                                                            | Tab completion, its own models            | Not confirmed   |
| BoltAI            | One-time licence                        | Straight to the provider                                                            | Sync                                      | Keychain        |
| TypingMind        | Free, extras with a licence             | Straight to the provider                                                            | History, search and more on the free tier | The browser     |

What people write (opinions, from public posts and issues):

- **Like:** no markup, calls that go straight to the provider, a Verify button
  before saving (Raycast), one key for many models.
- **Dislike:** paying the app for the right to use one's own key, keys that pass
  through the app's servers, and not hearing up front what a key doesn't cover.
- **Two bugs to learn from, both in Zed's tracker:** a saved OpenAI key was
  reported as sent to other OpenAI-style addresses (#37093), and keys were
  silently lost on Linux without a key store (#64756). Both have a rule and a
  test in section 3.
- VS Code users report their own keys failing while GitHub's sign-in was down
  (#336033). Ours must work signed out and with videorc.com unreachable.

What we take from it:

- Say plainly whose servers see the request. Calling directly is the thing
  people praise.
- Don't sell a key field.
- Say before setup which features a key does **not** cover.
- One masked field, one Check button, one sentence of cost. Not a model lab.

## 6. Build plan

### First version

S1 to S3: keys, and live captions on a person's own key, on macOS and Windows.
Small, and no prompts involved. Sidekick follows in S4 and S5 and is the first thing Linux gets.

### Slices

Every slice is one draft PR, off behind `VIDEORC_BYOK` until S3 is done.

**S0. Listening test (needs the owner).** No app code. A script outside the app
plays invented clips (English, Serbian, German, a noisy room, product names) to
Deepgram, Soniox, xAI and OpenAI, and records errors per hundred words, delay to the
first and final word, word times and reconnects. Needs keys only the owner can
make, and a few cents. Also ask xAI and OpenAI in writing whether a person's own
key in a desktop app is fine, since both say to keep keys on a server. No answer
after a month: xAI and OpenAI captions stay out, and nothing else waits for it.
_Done:_ a table in `docs/acceptance/`, and a decision on which engines ship.

**S1. The key store.** First a small proof on a signed Mac build: `Videorc.app`
writes a keychain item, updates to a second signed version, and reads it with no
question. This needs the release signing, so it is a step by hand, not CI. Then
`ai_keys.rs`: the `Secret` type, the stores above, the memory-only mode, the fixed
Linux removal, `ai.keys.set`, `.status`, `.remove`, and the shape of `.check` (its
real calls come with each provider). The support bundle's last pass. _Done:_ the
canary test plants shapeless keys, uses them, fails them, removes one, crashes and
exports a bundle, then finds nothing in the profile folder, logs, dumps, bundle,
events or MCP answers; Remove proven by reading back on all three systems, on
Linux also against a locked keyring.

**S2. Who answers a feature.** One function decides per feature: Videorc's cloud,
own key, or off with a reason. Today the gates are spread: `require_feature` in
`cohost.rs`, `clean_cut/mod.rs`, `agent_library.rs` (an agent starting Clean cut)
and `live_chat_moderation.rs` (Sidekick removing a message), and checks of their
own in `captions.rs`, `point_voice_block` and the app's `captions_readiness.rs`.
Each asks the new function instead. Consent is kept per company. The server's
answer about captions no longer blocks a person on their own key. _Done:_ a table
test over plan × sign-in × key × consent; with no key saved, every answer equals
today's; signing out leaves an own-key session running.

**S3. Captions on your own key.** A provider trait behind the existing caption
session: open, send PCM, keep alive, partial, final, hand over, close. Deepgram
first (always with `mip_opt_out=true`, key terms off because they cost extra),
Soniox second, then the others S0 passed. Settings → AI, consent, usage counter
and the failure table above. Lease and metering code is skipped; the wire to
Videorc's website is not opened. **While captions run on an own key, Point by voice
pauses and says so** (question 5): two streams at once would break the engine's
one-stream rule. The Point here key works as always. Also find out whether Linux
can have captions now. _Done:_ `smoke:captions-contract` and `smoke:captions-live`
against a local fake of each provider, including wrong key, empty balance, rate
limit, 20 s of silence (Deepgram closes after about 12 s without a keep-alive), a
short fake session limit and a dropped socket mid-stream; the same run signed out
with videorc.com and videorc.app blocked, and no request to either; one real
30-minute recording each on macOS and Windows.

**S4. Sidekick reads chat on your own key.** Port the tick's prompt, answer
format and cleaning to Rust, with the website's test cases as shared fixtures so
the two can't drift. The text model also makes the decisions, a path the website
already has. OpenAI and OpenRouter. _Done:_ the evaluation set scores within
agreed limits of the cloud version, or the page says what is worse; a
prompt-injection set in chat; `smoke:buddy-commands` unchanged. Speed
is measured per model first: the cloud starts a second, faster model when the first
is slow, and doing that on someone's own key doubles their bill, so an own key uses
one model with a longer wait, or a faster model by default. YouTube's
developer policies allow a user's data to go to agents that user expressly
approved, with the privacy policy saying so: our compliance answer is updated
**before** this ships.

**S5. The rest of Sidekick.** Listening and voice commands on the same key's
speech stream, greetings, the planner, memory. With captions off, listening uses
cheap 3 s pieces today; on an own key it opens a stream of its own, which costs
the person as much as captions do, so the switch says that before it turns on. _Done:_ `smoke:buddy-act` on the
fake.

**S6. More keys.** Anthropic, Gemini and xAI for text (Gemini
keys don't show whether they are paid, so the app asks and warns); OpenRouter
sign-in in the browser; the local server if the owner says yes.

**S7. Clean cut on your own key.** Deepgram for words, any text provider for the
analysis. After S5 has been in a release.

**Not planned:** avatars, guests' captions, the "talking about this" lane.

### Local server (S6, if yes)

Sidekick only, never speech: on-device speech stays stopped (owner, 2026-12-23).
This computer first (`localhost`), then another computer at home with a line that
chat travels unencrypted there. Never offer to open a server to the
network: vLLM and LocalAI listen on every network with no password by default. A
list of models that passed the evaluation, and
a warning that a model on the streaming computer competes with the encoder for
the graphics chip. Off by itself when Videorc drops frames.

### Works where

|                       | macOS    | Windows | Linux                                       |
| --------------------- | -------- | ------- | ------------------------------------------- |
| Saving a key          | Keychain | DPAPI   | Secret Service, else until Videorc closes   |
| Captions              | S3       | S3      | S3 finds out. Switched off in the app today |
| Sidekick reading chat | S4       | S4      | S4                                          |
| Sidekick listening    | S5       | S5      | To check in S5, on the named box            |

### Website and privacy page

- Privacy: with your own key, voice and chat go from your computer straight to
  the company you chose, under your agreement with it; Videorc receives neither
  the key nor the content. What each company keeps is on its own page, linked,
  never summarized as a promise.
- Pricing: one line, "Or use your own AI key, free", if the owner picks A.
- A help page per provider: get a key, set a limit, remove it.
- Terms: the person's bill with the provider is theirs.
- No new route and no telemetry about keys. "Uses own key: yes or no" is not
  added to usage stats without a separate decision.
- `docs/agents-mcp.md`, `docs/ui-copy.md` names and `CONTEXT.md` gain "your key"
  as the one word for it. BYOK never appears in the app.

### Risks

| Risk                                | What we do                                                                              |
| ----------------------------------- | --------------------------------------------------------------------------------------- |
| Premium income falls                | The owner decides with open eyes (question 3); S3 can ship to a beta group first        |
| Provider terms change or forbid it  | One adapter per provider, each with its own off switch in the public service flags file |
| Surprise bills                      | Usage hint, daily ceilings, link to the provider's limit                                |
| Support load: "my key doesn't work" | Check names the cause in plain words; a help page per provider                          |
| Sidekick is worse on some models    | A short tested list, not a free text box                                                |
| Prompts become public               | Accepted: they hold no secrets. Safety never rests on them                              |
| Two copies of the prompts drift     | Shared fixtures, both test suites                                                       |
| Clones ask for keys under our name  | The help page says Videorc never asks for a key by mail or chat                         |

### STOP conditions

- The canary turns up anywhere, once.
- The Mac keychain asks for a password on a signed update.
- S0 shows an engine clearly worse than today's captions: it doesn't ship.
- A provider answers that a person's own key in a desktop app isn't allowed.

## Owner questions

On the Live page, each with choices and a recommendation:

1. (`Q3447`) What first: captions, Sidekick, or both together? Recommended: captions.
2. (`Q3448`) Which companies first? Recommended: Deepgram and Soniox for captions, OpenAI
   and OpenRouter for Sidekick, the rest after that.
3. (`Q3449`) Free, part of Premium, or a separate plan? Recommended: free.
4. (`Q3450`) A model on your own computer? Recommended: yes, later, Sidekick only.
5. (`Q3451`) May Point hear through your own key? Today's decision (Grok through our
   cloud) stands until the owner changes it. Recommended: keep it for now; Point by
   voice then pauses while captions run on an own key.

### Decided here

Key saved only on the computer. No account needed for it. No show button and no part of
the key ever displayed. Clipboard cleared after saving. No automatic switch to
another company. The native app only. No free text box for models at first.
Guests' voices stay on Videorc's cloud.

## Sources

Read on 2026-12-28.

Speech: [Deepgram pricing](https://deepgram.com/pricing),
[languages](https://developers.deepgram.com/docs/models-languages-overview),
[live API](https://developers.deepgram.com/reference/speech-to-text/listen-streaming),
[training opt-out](https://developers.deepgram.com/docs/the-deepgram-model-improvement-partnership-program);
[Soniox pricing](https://soniox.com/pricing),
[languages](https://docs.soniox.com/stt/concepts/supported-languages),
[privacy](https://docs.soniox.com/security-and-privacy),
[live API](https://docs.soniox.com/api-reference/stt/websocket-api);
[xAI speech to text](https://docs.grok.com/developers/model-capabilities/audio/speech-to-text),
[pricing](https://docs.grok.com/developers/pricing);
[OpenAI live transcription](https://developers.openai.com/api/docs/guides/realtime-transcription),
[pricing](https://developers.openai.com/api/docs/pricing);
[ElevenLabs docs](https://elevenlabs.io/docs/).

Text and terms: [OpenAI key safety](https://help.openai.com/en/articles/5112595-best-practices-for-api-key-safety),
[OpenAI data](https://developers.openai.com/api/docs/guides/your-data);
[OpenRouter sign-in](https://openrouter.ai/docs/guides/overview/auth/oauth.md),
[keys](https://openrouter.ai/docs/api/reference/authentication);
[Anthropic on keys and logins](https://code.claude.com/docs/en/legal-and-compliance);
[Gemini API terms](https://aistudio.google.com/docs/terms), effective 2026-03-23;
[YouTube developer policies](https://developers.google.com/youtube/terms/developer-policies);
[Ollama](https://docs.ollama.com/api/openai-compatibility).

Other apps: [Zed](https://zed.dev/docs/ai/use-api-access),
[VS Code](https://code.visualstudio.com/docs/agent-customization/language-models),
[Raycast](https://manual.raycast.com/ai/bring-your-own-key),
[Cursor](https://cursor.com/docs/settings/api-keys),
[BoltAI](https://boltai.com/blog/how-boltai-handles-your-api-keys),
[TypingMind](https://docs.typingmind.com/ai-models/setup-and-manage/api-keys).
Opinions: [zed#37093](https://github.com/zed-industries/zed/issues/37093),
[zed#64756](https://github.com/zed-industries/zed/issues/64756),
[vscode#336033](https://github.com/microsoft/vscode/issues/336033).

The Deepgram, Soniox, xAI, OpenAI, OpenRouter, Anthropic, Google, YouTube, Zed,
Raycast and Ollama pages were read twice, by Neon and by Opus. ElevenLabs, VS
Code, Cursor, BoltAI, TypingMind and the engines left out were read by Neon only.
