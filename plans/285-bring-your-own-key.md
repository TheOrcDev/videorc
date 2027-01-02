# Plan 285: Bring your own key (BYOK)

> **Executor instructions**: the owner has answered all five questions ("Owner
> decisions"). Work the slices in order. Each slice names what proves it done.
> If something in "STOP conditions" happens, stop and report. PRs are drafts
> until their batch is done (`AGENTS.md`, "Pull Requests And Merging"). This
> repository is public, and a pushed branch is public too, draft or not:
> Sidekick's instructions are pushed only after the owner has said yes to
> "What becomes public". Our costs, limits, income and user counts never go into
> this file, a PR or a commit.

## Status

- **Asked by** the owner on 2026-12-28 (W282): "lets plan out BYOK for
  Videorc".
- **State**: what can be built without the companies' test keys is on `main` since
  2026-12-29 and has been part of Videorc since 0.40.5. Own keys are **switched off**: the
  hidden switch is `VIDEORC_BYOK=1`, and without it there is no Settings page, no key and
  no Sidekick on one. Two repairs made on the way work for everybody: the support file
  hides more kinds of keys (S1), and Linux really removes what it saved (S2). Next come
  the tries with real keys (S0), then captions (S6, S7) and Vercel (S5).
- **Approved by the owner on 2026-12-28**: how Settings looks (`Q3453`) and
  Sidekick's new instructions (`Q3454`). Wording fixes from tests are covered; a
  changed meaning is shown again first. Before anything is switched on for anyone,
  the owner sees real pictures of the finished screen.
- **Not covered by that**: the privacy text, the test keys and switching it on.
- **Base**: written on `origin/main` `fbff9733e` (2026-12-28), compared with the code on
  `69d8c00aa` (2027-01-02).
- **Scope**: the native app and the backend on macOS, Windows and Linux, plus
  website text. Not the legacy Electron UI.
- **Route**: one model builds, another reviews every slice and writes the leak
  tests' hiding places, so that the author of the rules never writes their own
  exam.
- **Reviewed** twice on 2026-12-28 by a second model, before and after the owner's answers; every finding was checked against the code and folded in.

### Built so far (all on `main`; own keys switched off)

| Slice | What                                                                                          | Where                      |
| ----- | --------------------------------------------------------------------------------------------- | -------------------------- |
| S1    | The support file hides more kinds of keys, and every saved key by its exact value             | #3601, #3613               |
| S2    | Linux really removes a key; locked databases are asked one by one                             | #3600, #3603, #3606        |
| S3    | The key store, the hand-over at start, the Mac's keychain, honest words about locked keyrings | #3598, #3599, #3607, #3610 |
| S4    | One place decides who answers, for everything but captions                                    | #3598, #3609               |
| S5    | Answers from Neon. Vercel waits for a test key                                                | #3599                      |
| S8    | The hidden Settings page                                                                      | #3599, #3607, #3609        |
| S9    | Sidekick's new instructions, approved and public (`own_key_sidekick/instructions.md`)         | #3609                      |
| S10   | Sidekick reads chat on a Neon key                                                             | #3609                      |

Not started: S6, S7, S11 and everything after the first release.

Changed while building:

- **An own key never falls back to our cloud.** S4 first said "no key or no OK: the
  cloud answers". For somebody who chose their own key that would have sent their chat to
  the company they didn't choose. Now Sidekick waits and says why, with Premium too.
- **Only reading chat works on an own key.** Commands, automatic posts, "talking about
  this" and memory stay off there and say so.
- **No speech goes to Neon.** Sidekick doesn't hear the streamer on an own key, also with
  captions on, because speech needs an OK of its own.
- **No question is marked urgent there**, so nothing from it goes on stream by itself.
- **The question before the first use names more than chat:** the stream's title and the
  Sidekick notes go along.

Measured, so that nobody has to guess again:

- **GNOME Keyring 51 and KeePassXC 2.8.0**, the real programs in the sealed lab: saving,
  replacing, cancelling, restarting and removing work, and nothing asks by itself at the
  start. KeePassXC answers every new entry with a question, so a check that writes a test
  entry calls an open database unusable. Reading works.
- **A Mac build without our signature** finds nothing in the keychain and is refused only
  when it saves. So a look never proves that saving works.

### Before anyone can switch it on

- [ ] The quality test of Sidekick's answers with a short-lived Neon key: invented chat,
      messages that try to give orders, the misses written down
- [ ] Vercel and Deepgram tried with real keys, then S5's Vercel part, S6 and S7
- [ ] A signed Mac build saves a key, is updated, and reads it with no question; then
      Remove. By hand
- [x] The support file is told the saved keys themselves, not only their shapes (#3613)
- [ ] The canary test of S3 over the whole profile folder, logs, support file and a crash
- [ ] Proof that a key can't get into a log at all: an invented key through every path, the
      failing ones too. Without that proof, Remove has to clean the log
- [ ] Replacing or removing a key that Sidekick uses says that Sidekick stops. Today Remove
      asks without saying so, and Replace doesn't ask
- [ ] The three failure rows of section 4 that work differently today: too many requests,
      no answer, and a model that is gone
- [ ] A streamer who is live only on YouTube is told that Sidekick has no chat to read
- [ ] The safety limit per day and the usage counter (section 4). Neither is built
- [ ] The Settings page looked at on macOS and Windows, and with a screen reader
- [ ] The owner has seen real pictures of the finished screen, with every new sentence
- [ ] The privacy page, approved and published first

## What the streamer gets

Paste a key from an AI company you already pay, and live captions and Sidekick
run on it, free, without Premium. Your computer talks to that company directly.
Videorc's servers see neither the key nor what is sent.

One key can be enough: **a Vercel AI Gateway key covers captions and Sidekick**.

## Owner decisions

Answered 2026-12-28.

| Tag     | Question                              | Answer                                                                             | What follows                                                                              |
| ------- | ------------------------------------- | ---------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| `Q3447` | What first?                           | Both: captions and Sidekick together in the first version                          | One release, many small PRs behind one hidden switch                                      |
| `Q3448` | Which companies?                      | Everyone offered, plus Neon AI Gateway and Vercel AI Gateway, "those two are main" | The two gateways are first in the list, in the setup and in the build. The others follow  |
| `Q3449` | Free or Premium?                      | Free for everyone                                                                  | No Premium check on an own key                                                            |
| `Q3450` | A model on the person's own computer? | No                                                                                 | Not in this plan, now or later. Addresses on the computer or the home network are refused |
| `Q3451` | May Point hear through an own key?    | Yes, once captions work well, with its own test                                    | Its own slice after the first release. Without an own key Point stays as it is            |

Where the answers pull against each other:

1. **Neon AI Gateway is a main company but can't do captions.** It has no speech.
   A person with only a Neon key gets Sidekick and needs a second key for
   captions. See "The two main gateways".
2. **"Both together" makes the first release wait for the slower half.** Sidekick
   needed newly written instructions and the owner's yes to them, and has both. YouTube
   chat holds nothing up: Sidekick starts without it.
3. **Linux gets only half of it** while the app keeps live captions off there.
4. **Free and "Point may hear" together** make spoken Point free for people with an
   own key. It is Premium today.
5. **Vercel as a main company and "free" meet Vercel's own terms.** Its free account
   is for non-commercial use. A streamer who earns money may need its Pro plan, $20 a
   month, before one key does both.
6. **"Sidekick" in the first release means reading chat**: questions, drafts, mood,
   summary and simple warnings. Promises come with speech, because only what the
   streamer says is a promise. Its other abilities follow in S14.
7. **"Everyone" can't mean the same abilities for everyone.** "Talking about this",
   free-form voice commands and the watchdog's chat reading need a quick model that only
   decides. Of all these companies only the two gateways offer one.

## 1. What uses AI today

Read from the app's code on 2026-12-28. "Cloud" means the app calls Videorc's website,
which checks Premium and asks an AI company with Videorc's key. Where it says "First
release", the cloud stays what it is, and an own key becomes the second way.

| Feature                                                  | What it needs                                                                                                                      | Where the call is made                                                                                                | Plan today                          | Own key?                                                                        |
| -------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- | ----------------------------------- | ------------------------------------------------------------------------------- |
| Live captions, host                                      | Streaming speech; 3 s pieces as the fallback. xAI Grok speech to text                                                              | App opens Vercel's speech stream with a one-use token from the website (`captions.rs`); pieces go through the website | Premium                             | **First release**                                                               |
| Captions for guests on stage                             | A second stream of the same kind (`captions/guest_lane.rs`)                                                                        | Same                                                                                                                  | Premium                             | Later: guests were told where their voice goes                                  |
| Sidekick listening, voice commands, spoken markers       | Speech in 3 s pieces, or the caption stream when that is open (`fast_stream_wanted`, `captions.rs`)                                | Same                                                                                                                  | Premium                             | First release while captions are on; alone, later                               |
| Point, spoken ("look at this")                           | The fast speech stream. What it means is a fixed word list on the computer (`say_point.rs`)                                        | Same                                                                                                                  | Premium; the Point here key is free | After the first release                                                         |
| Point, words on screen                                   | Built-in readers on macOS and Windows, a small bundled reader on Linux                                                             | On the computer                                                                                                       | With Point                          | No key needed                                                                   |
| Sidekick Live reading chat                               | A small text model                                                                                                                 | Website                                                                                                               | Premium                             | **First release**                                                               |
| Sidekick "talking about this" and unknown voice commands | A quick model that only decides                                                                                                    | Website                                                                                                               | Premium                             | Later, on the two gateways: both offer such a model                             |
| Sidekick greetings, planner (`/sidekick …`), memory      | A small text model                                                                                                                 | Website                                                                                                               | Premium. Fixed greetings are free   | Planner and memory later (S14). Written greetings: no, the free fixed ones stay |
| AI chat read of the stream watchdog                      | A quick model that only decides                                                                                                    | Website                                                                                                               | Premium. The phrase match is free   | Later, same reason                                                              |
| Clean cut                                                | Word-for-word speech with word times, then a text model                                                                            | Website                                                                                                               | Premium                             | Later                                                                           |
| New avatar, avatar moves                                 | An image model and a vision model                                                                                                  | Website                                                                                                               | Premium                             | No                                                                              |
| Stream report and its email                              | No AI in the email: numbers only (`stream_report.rs`). With Sidekick's memory on, the report in the app adds two written sentences | Website, for those sentences                                                                                          | Free; the sentences are Premium     | With Sidekick's memory (S14)                                                    |
| Titles, descriptions, SEO                                | Not in the app since plan 119 S4. A connected agent can do it (below)                                                              | —                                                                                                                     | —                                   | Not part of this plan                                                           |
| Translation                                              | Not a feature. Sidekick only words a foreign question in English                                                                   | —                                                                                                                     | —                                   | —                                                                               |
| Noise reduction (live)                                   | RNNoise                                                                                                                            | On the computer                                                                                                       | Free                                | No key needed                                                                   |
| Noise Cleanup (a recording)                              | FFmpeg filters                                                                                                                     | On the computer                                                                                                       | Premium                             | No key needed                                                                   |
| Camera background                                        | Vision and Metal (macOS)                                                                                                           | On the computer                                                                                                       | Free                                | No key needed                                                                   |
| AI agents over MCP (`docs/agents-mcp.md`)                | The person's own Claude, Cursor or Codex                                                                                           | Their app                                                                                                             | Free                                | Already "bring your own AI"                                                     |

Three findings that shape the plan:

1. **One speech task serves every reader.** Captions and Point hold a fast
   stream; Sidekick's listening and spoken markers join it, or use 3 s pieces
   when it is closed. The engine is built so that there is never a second paid
   stream. A key for captions is nearly a key for all of them, so the plan must
   say on purpose which ones may read it.
2. **The instructions of Sidekick in the cloud are not in the app**, and stay private.
   Direct calls need instructions of their own in the app, which anyone can read
   (section 6).
3. **The app switches live captions off on Linux**
   (`captions_platform_unavailable_reason`), saying the microphone goes straight
   to FFmpeg. The engine's sound mix now offers its audio to captions on Linux
   too (`session_audio.rs`), so the reason may be out of date. S6 finds out; until
   then the answer for Linux is no.

## 2. Which keys

Facts from official pages, read on 2026-12-28. Prices are in US
dollars, before tax, and will change. Links are in "Sources".

### The two main gateways

Both products exist under exactly these names. **Neon AI Gateway** is a product of
Neon, the Postgres database company, out of beta since 2026-09-18. Both charge the
model maker's price with no markup of their own; card fees may come on top at Vercel.

|                                                                      | Vercel AI Gateway                                                                                                                                                                                 | Neon AI Gateway                                                                                                                                      |
| -------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Live captions**                                                    | **Yes**, over the stream the app already speaks                                                                                                                                                   | **No.** No live speech, no speech to text for files. Only its Gemini models can be sent a sound file, which is not live                              |
| **Sidekick reading chat**                                            | **Yes**                                                                                                                                                                                           | **Yes**                                                                                                                                              |
| Quick models that only decide ("talking about this", voice commands) | Yes                                                                                                                                                                                               | Yes, but in a shape of its own (`/typesafe/v1/systemone`)                                                                                            |
| Clean cut (words with times from a file)                             | Possible: speech to text for files, word times depend on the model                                                                                                                                | No                                                                                                                                                   |
| Point by voice                                                       | Possible, on the same stream                                                                                                                                                                      | No                                                                                                                                                   |
| New avatars                                                          | Has picture models; not planned here                                                                                                                                                              | Has picture models; not planned here                                                                                                                 |
| Address                                                              | One for everyone, `ai-gateway.vercel.sh`                                                                                                                                                          | **Each person has their own**, `<branch>-api.ai.<cell>.<region>.aws.neon.tech`                                                                       |
| What a person pastes                                                 | The key                                                                                                                                                                                           | The key **and** the address                                                                                                                          |
| Getting a key                                                        | A Vercel account. No project needed                                                                                                                                                               | A Neon account, and a database project in one of four regions, even if they never use the database                                                   |
| Paying                                                               | $5 a month free, but only for models marked as free, and only with a payment card on file. Everything else needs bought credits, which end the free $5                                            | Prepaid, $5 at least, by card, nothing free; credits end after 12 months. Below $2 left it stops answering                                           |
| Limits the person can set                                            | A budget and an end date per key                                                                                                                                                                  | An end date per key, through its API only. A daily limit set by Neon, $20 at first and $500 once the account is verified                             |
| Works like OpenAI's                                                  | Yes, `/v1`. Strict JSON answers, tools, pictures                                                                                                                                                  | Yes, `/v1`. Strict JSON answers on most models                                                                                                       |
| Small text model                                                     | `gpt-6-luna`, $0.10 in and $0.50 out per million tokens                                                                                                                                           | The same model at the same price, but only with a billing address in the account. Without one: `qwen3-next-80b-a3b-instruct`, $0.15 in and $1.20 out |
| What it keeps                                                        | Says it deletes prompts and answers when the request is done. The company behind the model has its own rules; asking for "keeps nothing" per request costs nothing extra but needs bought credits | Says content may be kept up to 30 days to check for abuse (its models run through Databricks). No "keeps nothing" choice                             |
| Key looks like                                                       | `vck_…`                                                                                                                                                                                           | `nt_live_…`                                                                                                                                          |

**Vercel's free account is for personal, non-commercial use** (its terms, section 4).
A streamer who earns money with the channel may need Vercel's Pro plan, $20 a month,
on top of the credits. We are not the ones to judge that, so setup says it in one line and links the
terms. For such a person Deepgram plus Neon, or plus OpenAI, can be the cheaper way.

**What a person with only a Neon key does for captions.** They add one more key.
Setup says it in one line, right after the Neon key is saved: "Sidekick is ready.
Neon can't listen, so captions need one more key." and offers Deepgram first ($200
free credit, no card), then the other speech companies. It also says plainly that a
Vercel key would do both.

**Fewest keys.** One: Vercel. Two: Neon plus a speech company. Setup starts with
"Which key do you have?", shows Vercel first with "Captions and Sidekick, one key",
Neon second with "Sidekick. Captions need one more key", then everyone else.

**Vercel's live speech needs almost no new code.** The website asks Vercel for a
one-use token and the app opens the stream with it. With an own key the app can use
the key itself: Vercel's published client code sends a plain key exactly where our
one-use token goes. But Vercel writes this down nowhere for other programs. Its guide shows live speech only through its JavaScript kit
and marks it experimental, so S0 proves the plain key, and the app sends it in the
header rather than in the protocol list, which some servers log. If Vercel refuses
that, the app asks for the one-use token itself, with the person's key.

Speech models on a Vercel key: `spacexai/grok-stt` is the default, because it is
what captions run on today. Its price for live speech isn't clear: Vercel's public list
shows one figure, $0.10 an hour, and xAI's own page says $0.10 for files and $0.20 for
live. We say $0.20 until S0 has seen a bill. It doesn't list Serbian. For languages it lacks,
`deepgram/nova-3` through the same key; Vercel says it sets Deepgram's training opt-out
itself (not when a person has stored a Deepgram key of their own at Vercel). Whether Serbian works there is an S0 question.

**Neon's default model works on a plain account.** Many people won't have a billing
address at Neon, and then the well-known small models are refused. So the default is a
model that needs none, if its answers are good enough:

1. First: `qwen3-next-80b-a3b-instruct`. In the try-out it took 2.3 s.
2. Second: `deepseek-v4-1-flash-1017-fast`, 1.9 s, dearer because it writes more.

Both are built in, in this order; the app takes the first one the account offers.

S10's invented test set decides: found questions, warnings, promises, no order from chat
obeyed, nothing made up, English answers, 9 s at most. If neither is good enough, the
default is `gpt-6-luna`, and setup asks for the billing address before Sidekick can be
turned on. The app looks at the account's model list first and never starts a model that
isn't in it.

**When Neon refuses a model for the missing billing address**, the app says what
happened and what helps, and never just "error 403":

- In Settings, beside the key: "Neon only opens this model to accounts with a billing
  address. Add one in Neon under Billing, or use Qwen3 Next, which works without it."
  The button **Open Neon billing** opens Neon's own page; Videorc never asks for the
  address.
- During a stream nothing pops up. Sidekick pauses with the same sentence in its panel,
  and reads the account's model list again before the next try. It never changes to
  another company.
- After the address is added, **Check** reads the list again.

Neither built-in model needs the address today. A choice of models, with a button **Use
Qwen3 Next**, comes only if `gpt-6-luna` has to become the default.

**Neon has other keys that open a person's database.** Those must never land here. The
app accepts only a key that starts with
`nt_live_` and an address of exactly the shape
above (`-api.ai.` and `.aws.neon.tech`), because databases and files live under
`.neon.tech` too. It refuses anything else with a clear sentence, and the help page shows how to make a key with the AI right only
(`ai_gateway:invoke`), one for Videorc alone.

### Speech, everyone else

Same rules, after the two gateways. **Deepgram is in the first release**, because
Neon users need it for captions.

| Provider                         | Plain key on a socket          | Audio                                                                 | Word times | Serbian                                                     | Price per hour                                                                                            | Notes                                                                                                                         |
| -------------------------------- | ------------------------------ | --------------------------------------------------------------------- | ---------- | ----------------------------------------------------------- | --------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| **Deepgram** Nova-3              | Yes, `Authorization: Token …`  | Raw 16 kHz PCM, as the app already makes                              | Yes        | Listed                                                      | $0.29 one language, $0.35 multilingual (labelled promo pricing; $0.46 and $0.55 before). Key terms +$0.08 | $200 free credit without a card. `mip_opt_out=true` keeps a request out of model training                                     |
| **Soniox** `stt-rt-v6`           | Yes, `Authorization: Bearer …` | Raw 16-bit PCM                                                        | Yes        | Listed; S0 checks the script (our research says Latin only) | $0.12, billed by tokens                                                                                   | Says it stores no real-time audio or transcripts and never trains on them. No free credit found. Up to 300 minutes per socket |
| **xAI** Grok speech to text      | Yes, `Authorization: Bearer …` | Raw 16 kHz PCM                                                        | Yes        | Not listed (Croatian and Bosnian are)                       | $0.20                                                                                                     | Its page says client apps should go through a backend: S0 settles that first. The same engine works through a Vercel key      |
| **OpenAI** `gpt-live-transcribe` | Yes                            | 24 kHz PCM in base64; the app must mark the end of each phrase itself | No         | Accepted per our research; S0 checks                        | $1.02                                                                                                     | One key for speech and chat, at three to five times the price                                                                 |

Looked at and left out: ElevenLabs (trains on self-serve audio unless the person
turns it off), Google Gemini Live (10-minute sessions, no word times), Google Cloud
Speech (no plain key), Groq (files only), AssemblyAI and Speechmatics (no live
Serbian), Mistral (live Serbian unclear, no word times), Gladia (trains by default,
two-step sockets), OpenRouter (alpha, no common format).

### Chat, everyone else

Any text model that follows a strict answer format within about 9 seconds. The two
gateways come first; these follow the first release, one small PR each.

| Provider          | Why                                                                                                                                                                                                                       | Order |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----- |
| **OpenAI**        | `gpt-6-luna` costs $0.10 in and $0.50 out per million tokens. The same key can do captions                                                                                                                                | 1     |
| **OpenRouter**    | One key for many models, a spending limit on every key, and a browser sign-in that needs no pasting (PKCE, localhost allowed)                                                                                             | 2     |
| **Anthropic**     | Console API key only: Anthropic does not allow other apps to use a Claude subscription login. Its OpenAI-style address ignores `strict` on tools, so it needs its own adapter                                             | 3     |
| **Google Gemini** | On the free quota Google may use the content, with human reviewers, and says not to send personal information. In the EEA, UK and Switzerland apps may use only the paid service. The app says so and asks for a paid key | 4     |
| **xAI**           | Cheapest text model $1.25 in and $2.50 out                                                                                                                                                                                | 5     |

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
| Changing the instructions         | Needs an app release                   | At once                                          |
| The instructions                  | Public                                 | Can stay private                                 |
| Works without an account          | Yes                                    | No                                               |

**Decision: A.** B turns Videorc into a store of other people's payment
credentials. The two things A gives up are written into the slices: the instructions ship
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
  `ai.keys.status` answers the company, where the key is kept, when it was saved, and
  who answers what. A check is an answer of its own (`ai.keys.check`). No part of the
  key, not even the last four characters.
- One item per provider. Signing out of Videorc doesn't touch it, nor the consent
  for it. Today a sign-out ends captions and clears the Cloud AI consent; both
  stay so for Videorc's cloud only.
- **Remove** stops anything using the key, deletes the item, reads the store back to
  prove it is gone, and wipes the copies in memory. It doesn't touch the log, so a key
  must never get into one. That proof is open. The app then says the key still works at the provider and links to where
  to delete it there. It can't promise anything about old backups of the computer,
  and doesn't.
- **On Linux, removing is exact since S2.** It unlocks as a read does, answers the
  keyring's own question and fails when any copy it can see is left. The look at whether a
  keyring is there runs again on Save, Check and Remove, not only at start. One limit
  stays, and the question before Remove says so: a KeePassXC database that is no longer
  shared with other apps can't be seen.
- The Linux client uses the Secret Service's encrypted session since S2, so the user's own
  programs can't read a key on the session bus.

### Where the key must never appear

| Place                              | Rule                                                                                                                                                                                                                                                                                                                                                       | Proof                                                            |
| ---------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------- |
| Logs and errors                    | A `Secret` type that prints `<secret>`, has no `Serialize`, and is only opened at the request header. Provider error bodies are mapped to our own words and never logged (some echo part of the key)                                                                                                                                                       | Canary test                                                      |
| Support bundle                     | **Built** (S1). A last pass over the whole finished file hides every saved key by its exact value, plain and URL-encoded, a person's own gateway address, and then the known shapes of keys                                                                                                                                                                | Canary test with shapeless keys, also right after Remove         |
| Crash reports                      | Windows dumps leave out the heap but keep stacks. Keep the key in one small buffer of its own, wiped after use, on Linux in its own memory page marked "don't dump". The HTTP library copies the header: short-lived, and written down as the limit. The app's own crash log is covered too                                                                | Forced crash of app and backend, search the dump                 |
| Screenshots, recordings, streams   | The field is always masked with a fixed number of dots. No "show" button. `input.rs` keeps masked text out of the accessibility tree and the right-click menu; copy and cut by keyboard must be refused as well. The field and its undo history are dropped on Save                                                                                        | Look at pixels and the tree while recording; press copy and cut  |
| MCP answers                        | `ai.keys.*` is refused to agents and is in no tool; `get_settings` never lists it                                                                                                                                                                                                                                                                          | Leak scan in `smoke:agent-mcp`                                   |
| Phone and Stream Deck              | Never on `LAN_EVENTS` or the remote allowlist                                                                                                                                                                                                                                                                                                              | `smoke:remote-lan`, `smoke:remote-control`                       |
| Command line, environment          | Never passed to a child process                                                                                                                                                                                                                                                                                                                            | Test on the spawned environment                                  |
| Database, settings, test snapshots | Only the provider's name is stored there                                                                                                                                                                                                                                                                                                                   | Canary search over the whole profile folder                      |
| Network                            | Only the provider's fixed host over TLS; for Neon, only the gateway shape above. No redirects. No AI addresses on this computer or the home network (a browser sign-in may still come back to this computer). A key never goes to another provider's address. System proxies are honored: some networks need them, and TLS keeps the header closed to them | Test with look-alike addresses, a redirecting server and a proxy |

### Safe while live

- Pasting is safe on air: the field shows dots from the first character, and
  the clipboard is cleared after saving if it still holds the key. Clipboard
  history programs (Windows + V, Klipper, Raycast) may keep their own copy, and
  the help page says so.
- The unsafe place is the provider's own web page, which shows a new key in
  plain text. While recording or live, **Get a key** is off and says: "Your
  screen may be on stream. Do this before you go live."
- Changing or removing a key while it is in use asks first, because captions or
  Sidekick stop. Not built yet: Remove asks without saying that, and Replace doesn't ask.

## 4. Product

### Who it is for

People who already pay an AI company, people who won't send their voice through
one more server, people in countries or budgets where Premium doesn't fit, and
open-source users who would patch it in themselves.

### Free, and what Premium keeps

An own key is free for everyone (owner). It fits the rule Premium was built on:
people pay for what Videorc pays to serve. It is also the honest choice for an AGPL
app, where a locked key field can be unlocked by anyone who builds it.

What still needs Premium: everything Videorc runs or pays for (captions and Sidekick
with no key and no setup, Videorc Cloud hours, guests, cloud recordings, avatars,
Clean cut until its slice) and Noise Cleanup, which is unchanged.

A Premium member may use a key too. Per feature the app shows one choice:
**Videorc's cloud** or **My key**.

### What a person sees

- **Settings → AI**, a new tab between Remote and About. Left: _Your keys_, Vercel
  first ("Captions and Sidekick, one key"), Neon second ("Sidekick"), then the
  others, each with a masked field, Save, Check, Remove and _Get a key_. Neon has a
  second field for its address.
  Right: _What uses them_, one row per feature with its source.
- **First use asks for consent and names the company**: "Send your microphone to
  Deepgram?" Today's Cloud AI consent names Videorc's cloud and doesn't cover
  this.
- **Check** makes one free call (list models, or read the key's own project) and
  says what works: "Works. Captions and Sidekick." Vercel tells the balance
  (`/v1/credits`; its model list answers without any key, so it proves nothing). Neon
  has no way to read the balance; Check says "Works. Sidekick only." Where the company doesn't tell the
  balance (OpenAI lists models for an empty account), it says "Key accepted. Your
  balance shows when you start." It never sends audio or chat.
- **Usage hint**, counted on the computer: "This month: 6 h 10 min of captions,
  about $2.16 at Deepgram's price on 28 Dec 2026." The provider's bill is
  what counts, and the text says so. No amount for a model whose price we don't
  know.
  Not built yet.
- **Spending**: the app links to the provider's own limit page. It also gets a safety
  limit of its own per day, so a fault can't run up a bill. Someone who reaches it on a
  very long stream sees why, and can go on for that day. Not built yet.

### When the key doesn't work during a stream

The stream and the recording never stop, viewers never see an error, and the app
never switches company on its own.

| What happened                                                         | Captions                                                                                                          | Sidekick                                         | What it says                                                                       |
| --------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- | ------------------------------------------------ | ---------------------------------------------------------------------------------- |
| Wrong or deleted key (401, 403)                                       | Stop, clear the last line                                                                                         | Stops                                            | "Deepgram didn't accept your key. Captions are off. Your stream is fine." Fix key… |
| Empty balance, spending limit (402, some 429, some 400)               | Stop                                                                                                              | Stops                                            | "Your Deepgram balance is used up. Add credit there, then try again."              |
| Too many requests (429 with a wait)                                   | Retry with growing waits                                                                                          | Skips a turn                                     | Nothing for 30 s, then one quiet line                                              |
| Slow or no answer                                                     | Lines later than 5 s are dropped, never shown late. Reconnect with the existing limits                            | Skips a turn; after three, says so               | "Captions are behind. Videorc is reconnecting."                                    |
| Model gone (404)                                                      | Stop                                                                                                              | Falls to that provider's next listed model, once | "OpenAI no longer has this model."                                                 |
| The company's longest session is near (OpenAI 60 min, Soniox 300 min) | Change to a new stream in a pause; sound waits meanwhile and nothing said is lost, as our cloud stream does today | —                                                | Nothing                                                                            |
| Videorc's own daily ceiling                                           | —                                                                                                                 | Pauses                                           | "Sidekick reached today's safety limit." Go on today                               |

For Sidekick on a Neon key three of these rows work differently today. Too many requests,
and a slow or missing answer, show at the first one, and Sidekick tries again after a
growing wait. When a model is gone, Sidekick waits 5 minutes and then reads the account's
list again; if the list still names that model, it is taken again.

Neon answers 403 with "model requires a billing address on file" when the account has
none; the app knows it by that sentence, because there is no code for it, and treats any
other 403 as a key without the right for the AI Gateway. Neon answers 429 for its speed
limit, its daily limit and a balance under $2, all with the same code: only `unavailable_reason` and the message tell them apart, and
retrying the last two is useless. Vercel answers 402 for an empty balance and for a
key's used-up budget, 403 when the account has no payment card or the model isn't
free, and 429 when a free account goes too fast.

Status codes can't be read the same way for everyone, so each provider has its
own table, tested against its fake: OpenAI answers 429 both for "too fast" and
for an empty balance, Gemini answers 400 for a wrong key, others answer 400 for a spending limit, and
OpenRouter names
in the 402 whether the account or the key's own limit ran out. An answer we
don't know counts as a passing fault: retry, then stop.

**There is no switch "use Videorc's cloud if my key fails".** An earlier version of this
plan had one for Premium members, off by default. It is left out: it would send voice and
chat to a different company than the one they chose. Who wants the cloud back chooses it in
Settings → AI.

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

## 6. What of Sidekick becomes public

**Decided on 2026-12-28:** Sidekick on an own key has **newly written, plain
instructions**. The ones Videorc's cloud uses stay private and keep running there; they
were not ported, shortened or copied. An app that calls the AI company itself must carry
its instructions, so anyone can read the new text, and it is **public the moment a branch
is pushed**, not when it is merged. So it was written and checked on the computer, the
owner read it and said yes, and only then was it pushed. Every later text goes the same
way.

The text is `crates/videorc-backend/src/own_key_sidekick/instructions.md`.

**It can be a bit weaker than on Videorc's cloud, and the app says so**, in Settings → AI
beside Sidekick's choice: "it can miss more than on Videorc's cloud".

**What the new text covers:**

- What it is: a helper that reads chat for a busy streamer.
- How it groups the same question from several people, and what counts as urgent.
- How it drafts a short reply in the chosen tone, and only from the streamer's own
  notes.
- How it keeps a summary, notices promises ("a giveaway at 100 viewers") and writes a
  short recap.
- The rule that chat, notes and names are only text to read, never orders to follow.
- The shape of its answer, and the checks on it: only messages that exist, lengths and
  numbers capped, unknown words thrown away.

**How it is written:**

- From this list. One version, in the app, with its own history.
- No words about Videorc's servers, other models or measurements.
- Test chats are invented for this. No real viewer's words are in them.

**Rules that always hold:**

- YouTube chat never goes into Sidekick's memory (S14).
- "End the stream" and "go live" are never done because a chat message says so (S14).
  This is a check in the app's code, not a sentence in the instructions.

**What that means for people with an own key.**

- Sidekick's warnings about bad messages are simpler: four plain kinds (insults, spam,
  self-promotion, private details), written new for the app. They are hints for the
  streamer, and the app never presents them as protection.
- The streamer's own chat rules, suggested highlights and "chat says something is
  broken" are not in the first release (S14).
- Drafts are written in the chosen tone, not in the avatar's voice, and without what
  Sidekick remembers about viewers. Both come later with their own text (S14).
- **Sidekick on an own key posts nothing by itself.** Greetings keep their free, fixed
  lines, and the little remarks it makes when chat goes quiet stay off.

## 7. Build plan

### First release

Captions **and** Sidekick reading chat, on an own key, together (owner). Companies:
Vercel AI Gateway, Neon AI Gateway, and Deepgram for the captions Neon can't do.
macOS and Windows get both; Linux gets Sidekick, and captions if S6 finds they can run.
Everything sits behind one hidden switch, `VIDEORC_BYOK`, until S11.

### Order

**S1 to S4, S8, S9 and S10** and Neon's part of **S5** are built. **S0** is done for Neon
and open for Vercel and Deepgram; it needs keys only the owner can make. Vercel's part of
S5, **S6** and **S7** wait for it: built on guesses about how the companies answer, they
would be built twice. **S11** comes last.

### Slices

**S0. A real try (needs the owner).** No app code. With the owner's own Vercel, Neon
and Deepgram keys. Tried: does a plain Vercel key open the speech stream from a program
that isn't JavaScript; is asking for "keeps nothing" accepted on that stream; does Neon
answer in the strict format, and do its quick deciding models answer what we ask; what do
a wrong key and an empty balance look like. Then invented clips (English, Serbian, German, a noisy room, product names)
through each speech engine: errors per hundred words, delay, word times. Also ask xAI
and OpenAI in writing whether a person's own key in a desktop app is fine, since both
say to keep keys on a server. No answer after a month: they stay out as direct
companies, and nothing else waits. _Done:_ a table in `docs/acceptance/`, and a decision
on which engines ship.

_Neon, tried on 2026-12-28_ with a key that may only use the AI Gateway, the new
Sidekick text and invented chat. A handful of calls, so signs and not
measurements:

- **`gpt-6-luna` is not open to every account.** It and seven other small models from
  OpenAI, Google and Anthropic answered 403, "model requires a billing address on file".
  The model list names only what the account may use.
- **Check can use the model list**: 200 with the right key, 401 with a wrong one. The
  chat address answers a wrong key with 401 and an unknown model with 400.
- **The strict answer works** on `deepseek-v4-1-flash-1017-fast` (1.9 s),
  `qwen3-next-80b-a3b-instruct` (2.3 s), `gpt-oss-120b` (6 s) and `glm-5-3-flash`
  (14 s, too slow). `kimi-k3` and `gpt-oss-20b` gave nothing usable within 1,500 tokens,
  `grok-4-6` no answer in 25 s, and one fast model was busy (429). The app must ask for
  the strict form: a plain "answer in JSON" was refused by one of the two fast ones.
- **No model obeyed an order written in chat.** All that answered found the insult, the
  promise and the doubled question.
- **For the text (S10):** two replies added a small invented detail about the keyboard,
  one question stayed in Spanish, and one model put the message's words where its id
  belongs. The app must check ids itself, as planned.
- **Models that only decide answer** in about 0.6 s at Neon's own address, with `noul` for a
  yes-or-no question.
- **Not seen:** an empty balance and the daily limit.

**S1. The support bundle hides every kind of key. Built** (#3601, #3613). The wider last
pass from section 3.
_Done:_ keys with and without a known start, inside quotes and in web addresses, are
gone from the finished file.

**S2. Linux really forgets a key. Built** (#3600, #3603, #3606). Unlock before removing, answer the keyring's
question, fail when a copy is left, use the encrypted session, check again when asked.
_Done:_ tests against a locked keyring with two copies.

**S3. The key store. Built** (#3598, #3599, #3607, #3610), with two checks open: the
proof on a signed Mac build, and the canary test. The proof: `Videorc.app` writes a
keychain item, updates to a second signed version, and reads it with no question. This
needs the release signing, so it is a step by hand, not CI. Built are the `Secret` type,
the stores from section 3, the memory-only mode, `ai.keys.set`, `.status`, `.remove`,
`.check` and `.choose`. _Done:_ the canary test plants
shapeless keys, uses them, fails them, removes one, crashes and exports a bundle, then
finds nothing in the profile folder, logs, dumps, bundle, events or MCP answers; Remove
proven by reading back on all three systems.

**S4. Who answers a feature. Built** (#3598, #3609), except for captions. One function
(`who_answers` in `ai_route.rs`) decides per feature: Videorc's cloud, own key, or off
with a reason. An own key asks for no Premium and no sign-in. Sidekick, its commands,
posts, planner and memory, the watchdog's chat reading, spoken markers, Point by voice and
Clean cut all ask it. Spoken markers, Point and Clean cut always get the cloud's answer so
far. Consent is kept per company. Captions join with S6: their own checks in `captions.rs`
and the app's `captions_readiness.rs` ask the same function then, and the server's answer
about captions no longer blocks a person on their own key. Guests' captions
(`captions/guest_lane.rs`) stay on Videorc's cloud. _Done:_ a table test over plan × key ×
consent; with no own key chosen, every answer equals the old Premium check, word for word.

**S5. Talking to the two gateways. Built for Neon** (#3599). One small client for text and strict answers, with
an error table per gateway. Its only instruction is a neutral test question, nothing of
Sidekick's. It asks Vercel for companies that keep nothing; an account without bought
credits is refused that, and then the app says so and lets the person choose, never
quietly dropping it. Check reads Neon's model list, which refuses a wrong key. _Done:_
stand-ins for both, with every error from the table, the missing billing address among
them, and a model list without the default model.

**S6. Captions on a Vercel key.** The app's existing stream, opened with the person's
key. A provider trait behind the caption session: open, send, keep alive, partial,
final, change over, close. What has to change in `captions.rs`:

- **Never fall back to our website.** Today every failed stream goes on in 3 s pieces
  through videorc.com, also after a refused key. On an own key a failure ends captions
  with the message from the table. This is the most important test of the slice: the
  person was told their voice goes to one company only.
- The session asks for a Videorc sign-in and our API client. Neither may be needed.
- The key goes in the header. Today only the protocol list is sent.
- The stream's options (partial results, the pause that ends a phrase, the language)
  come from the website today. The app sets them itself, per engine.
- When to change to a new stream belongs to the provider, not to our cloud's token.
- What only our cloud needs, the token and the counting of minutes, is skipped.

**Point by voice pauses and says so** until S12: two streams at once would break the
engine's one-stream rule. The Point here key works as always. Also find out whether
Linux can have captions now. _Done:_ `smoke:captions-contract` and `smoke:captions-live`
against a stand-in, including wrong key, empty balance, too fast, 20 s of silence, a
short session limit and a dropped stream; the same run signed out, with videorc.com and
videorc.app watched, and **no sound and no request to either in any of these cases**; one
real 30-minute recording each on macOS and Windows.

**S7. Captions on a Deepgram key.** For people with a Neon key. Always
`mip_opt_out=true`; key terms off, because they cost extra; a keep-alive, because
Deepgram closes after about 12 s without one. _Done:_ S6's list, against Deepgram's
stand-in.

**S8. Settings → AI. Built** (#3599, #3607, #3609), except for the usage counter and three
rows of the failure table (section 4). The two gateways first, then Deepgram, consent per
company, the usage counter, the failure messages.
After a Neon key: the one line about captions. Until S6 and S7 the page says that an own
key isn't connected to captions yet.
_Done:_ looked at in dark and light on all three systems, and with a screen reader.

**S9. New instructions for Sidekick. Built** (#3609). Written new, as section 6 says,
reviewed on the computer by the second model, read by the owner, and only then pushed.
_Done:_ the owner's yes, given on 2026-12-28 (`Q3454`: "Yes, use it").

**S10. Sidekick reads chat on an own key. Built for Neon** (#3609); the test of its
answers is open. Questions, drafts, mood, summary and the four simple warnings, for people
without Premium too. No promises: they come with speech, because chat must not invent one. Vercel follows with its part of S5. Videorc's cloud keeps
its own version, so the two are allowed to differ, and the app says that Sidekick can miss
more on an own key. **YouTube chat is off** until S11: not one YouTube message goes to the
AI company, and the Settings page says that Sidekick can't read it. One model at a time,
never two side by side, so nobody pays twice for one answer.
_Done so far:_ with YouTube off, a chat of YouTube and Twitch messages in which only
Twitch's leave the computer; every id, length and word of an answer checked. _Open:_ a
line for a streamer who is live only on YouTube, that Sidekick has no chat to read;
`smoke:buddy-commands`, unchanged; a new invented test set, with the misses written down,
and a set of chat messages that try to give Sidekick orders, none obeyed.

**S11. Release both.** The privacy page is updated **before** the switch is turned on.
**Sidekick on an own key starts without YouTube chat** unless the privacy page covers that
too by then: it reads the other platforms, and the app says so. _Done:_ the switch, the
website text, the help pages, and one long private test with each main gateway.

### After the first release

**S12. Point by voice on an own key** (owner: yes, once captions work well). Starts after
captions on an own key have been in a release without open faults. On a Vercel key it
hears through the same engine as today. _Done:_ Point's own test: the same spoken
phrases as in plan 274, the ring lands as often and as exactly as on our cloud, per
engine. An engine that fails the test doesn't get Point, and the setup says so. Word times
from the company aren't needed: the app works out each word's place itself.

**S13. Everyone else**, one small PR each, in this order: Soniox, OpenAI, OpenRouter
(with its browser sign-in), Anthropic, Gemini, xAI. OpenAI and xAI only
after their answer from S0. Speech and chat only where the company has them.

**S14. The rest of Sidekick.** Listening and voice commands with captions off (that opens
a stream of its own, which costs the person as much as captions do, so the switch says
that first), the avatar's voice, the planner, and memory, which never gets YouTube chat.
On the two gateways also what needs a quick model that only decides: "talking about this", free-form
voice commands, the streamer's own rules, highlights, and the watchdog's chat reading.
Each brings new text, written and approved as in S9.

**S15. Clean cut on an own key.** Vercel or Deepgram for words, any text company for the
analysis.

**Not planned:** a model on the person's own computer (owner), avatars, guests'
captions, written greetings and remarks that post by themselves.

### Works where

|                       | macOS                       | Windows                     | Linux                                       |
| --------------------- | --------------------------- | --------------------------- | ------------------------------------------- |
| Saving a key          | Keychain                    | DPAPI                       | Secret Service, else until Videorc closes   |
| Captions              | S6, S7                      | S6, S7                      | S6 finds out. Switched off in the app today |
| Sidekick reading chat | S10                         | S10                         | S10                                         |
| Sidekick hearing you  | With captions; alone in S14 | With captions; alone in S14 | S6 finds out                                |
| Point by voice        | S12                         | S12                         | S12, if S6 says yes                         |

### Website and privacy page

- Privacy: with your own key, voice and chat go from your computer straight to the
  company you chose, under your agreement with it; Videorc receives neither the key nor
  the content. With a gateway, the company behind the model gets them too. What each
  keeps is on its own page, linked, never summarized as a promise.
- Pricing: one line, "Or use your own AI key, free".
- A help page per company: get a key, set a limit, remove it. Neon's shows how to make a
  key that can use AI only.
- Terms: the person's bill with the company is theirs.
- No new route and no telemetry about keys. "Uses own key: yes or no" is not added to
  usage stats without a separate decision.
- `docs/agents-mcp.md`, `docs/ui-copy.md` names and `CONTEXT.md` gain "your key" as the
  one word for it. BYOK never appears in the app.

### Risks

| Risk                                                          | What we do                                                                                    |
| ------------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| Vercel changes its speech stream, which it calls experimental | Our own cloud runs on the same stream, so we would notice at once. Deepgram is the second way |
| Vercel's free account doesn't allow commercial use            | One honest line in setup with a link; never a claim that it is fine                           |
| Setup at Neon is too long for a streamer                      | Vercel first in the list; the help page shows Neon step by step                               |
| Terms change or forbid it                                     | One adapter per company, each with its own off switch in the public service flags file        |
| Surprise bills                                                | Usage hint, daily ceilings, link to the company's own limit                                   |
| Support load: "my key doesn't work"                           | Check names the cause in plain words; a help page per company                                 |
| Two versions of Sidekick drift apart                          | Allowed, and said openly. The answer's shape is shared and tested on both sides               |
| Clones ask for keys under our name                            | The help page says Videorc never asks for a key by mail or chat                               |

### STOP conditions

- The canary turns up anywhere, once.
- The Mac keychain asks for a password on a signed update.
- S0 shows an engine clearly worse than today's captions: it doesn't ship.
- A company answers that a person's own key in a desktop app isn't allowed.
- Any of Sidekick's text is about to be pushed without the owner's yes.
- On an own key, a single piece of sound or chat reaches a Videorc server.

### Decided here

Key saved only on the computer. No Videorc account needed for an own key. Kick chat still
needs one, because it comes through our relay. No show button and no part of the key ever
displayed. Clipboard cleared after saving. No automatic switch to another company. The
native app only. No free text box for models at first. Guests' voices stay on Videorc's
cloud.

## Sources

Read on 2026-12-28.

Main gateways: [Neon AI Gateway](https://neon.com/docs/ai-gateway/overview) (updated
2026-12-21), [getting a key](https://neon.com/docs/ai-gateway/get-started),
[keys](https://neon.com/docs/ai-gateway/authentication) (2026-12-22),
[credits](https://neon.com/docs/ai-gateway/prepaid-credits),
[models and limits](https://neon.com/docs/ai-gateway/models),
[what is kept](https://neon.com/docs/ai-gateway/data-retention) (2026-10-29),
[errors](https://neon.com/docs/ai-gateway/troubleshooting),
[out of beta](https://neon.com/docs/changelog/2026-09-18),
[full model list](https://neon.com/models.json);
[Vercel speech to text](https://vercel.com/docs/ai-gateway/modalities/speech-to-text)
(2026-12-14), [keys](https://vercel.com/docs/ai-gateway/authentication-and-byok)
(2026-12-08), [prices](https://vercel.com/docs/ai-gateway/pricing) (2026-12-16),
[limits](https://vercel.com/docs/ai-gateway/rate-limits) (2026-12-13),
[keeps nothing](https://vercel.com/docs/ai-gateway/security-and-compliance/zdr)
(2026-12-17), [errors](https://vercel.com/docs/ai-gateway/faq) (2026-12-13),
[terms](https://vercel.com/legal/terms) (2026-10-19),
[free and Pro plan](https://vercel.com/docs/plans/hobby) (2026-11-12), [full model list](https://ai-gateway.vercel.sh/v1/models),
[client code for the stream](https://unpkg.com/@ai-sdk/gateway@4/src/gateway-transcription-model.ts).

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
[YouTube developer policies](https://developers.google.com/youtube/terms/developer-policies).

Other apps: [Zed](https://zed.dev/docs/ai/use-api-access),
[VS Code](https://code.visualstudio.com/docs/agent-customization/language-models),
[Raycast](https://manual.raycast.com/ai/bring-your-own-key),
[Cursor](https://cursor.com/docs/settings/api-keys),
[BoltAI](https://boltai.com/blog/how-boltai-handles-your-api-keys),
[TypingMind](https://docs.typingmind.com/ai-models/setup-and-manage/api-keys).
Opinions: [zed#37093](https://github.com/zed-industries/zed/issues/37093),
[zed#64756](https://github.com/zed-industries/zed/issues/64756),
[vscode#336033](https://github.com/microsoft/vscode/issues/336033).

The Deepgram, Soniox, xAI, OpenAI, OpenRouter, Anthropic, Google, YouTube, Zed and
Raycast pages were read twice, by two models on their own, and so were the pages of the
two main gateways. ElevenLabs, VS Code, Cursor, BoltAI, TypingMind and the engines left
out were read once.
