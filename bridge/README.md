| `JESSE_SPEECH_ENGINE` | `local` | `hosted:<id>` sends every recording to that hosted engine; `local,hosted:<id>` reads locally and sends it there only when the local reading fails. A value naming an engine that is not armed refuses uploads (503) and is warned about at startup |
| `JESSE_SPEECH_SECOND_ENGINE` | `local` | `hosted:<id>` makes that engine the second reading |
| `JESSE_MODEL_<X>_TRANSCRIPTION` | on where declared | `off` withdraws a built-in entry's capability; `_TRANSCRIPTION_MODEL` and `_TRANSCRIPTION_BASE_URL` move its speech slug and host |
 Optional `engine=local|hosted:<id>|local,hosted:<id>` and `second_engine=local|hosted:<id>` override the configured engines for this run; an id that is not an armed transcription engine is a `400` naming the choices.| `GET /jesse/speech` | Whether this bridge transcribes, the tier, each model's role and install state, `engines` (the Studio, then every armed hosted engine: `id`, `label`, `host`, `model`, `wire`) and `default_engine`. Never a token. |# Jesse Bridge (Rust)

Turns "Ask Jesse" / "Tell Jesse" requests from the phone into headless Claude
Code runs against the vault. **Cowork is not scriptable; Claude Code is**, and it
loads the same `CLAUDE.md`, so you get the same Jesse.

Axum + Tokio. Compiles to a single static binary — drop it on the laptop and run.

## Run

```bash
cd bridge

export JESSE_TOKEN="$(openssl rand -hex 24)"   # save this for the phone
export JESSE_VAULT="$HOME/vault"

# Bind to the tailnet IP so the phone can reach it. Find it with:
#   tailscale ip -4
export JESSE_BIND="$(tailscale ip -4 | head -1)"   # or 127.0.0.1 for local test

cargo run --release
```

On startup the bridge prints a **pairing QR** plus a manual-entry fallback. The
plaintext token line is **hidden by default** so the raw token stays out of
scrollback and launchd logs:

```
█▀▀▀▀▀█  …  █▀▀▀▀▀█
…  (terminal QR)  …
Pair by scanning the QR above, or enter manually:
  host=100.64.0.1  port=8765
  (token hidden — it's encoded in the QR above; pass --show-token or set JESSE_SHOW_TOKEN=1 to also print it)
```

Open the app's **Settings → Scan to pair**, scan that QR, and host/port/token
fill in automatically — no more typing the token by hand on every restart. The
QR encodes `jesse://pair?host=…&port=…&token=…`, so scanning pairs without the
plaintext line. To also print `token=<token>` for manual entry, start the bridge
with `--show-token` or `JESSE_SHOW_TOKEN=1` (that output then contains the token).

Because the QR encodes the **full bearer token**, it is printed **only when
stdout is a terminal**. When stdout is a pipe — a container, a service manager,
`| tee` — stdout is the log stream, and the QR would republish the token into
whatever log aggregation is attached on every restart. Headless runs therefore
get only the manual-entry lines on stdout (token still hidden), plus a one-line
note on **stderr** saying the QR was suppressed and how to get it back:

```
Pair from the app's Settings by entering these manually:
  host=100.64.0.1  port=8765
  (token hidden — it is the value of JESSE_TOKEN)
```

To force the QR onto a non-TTY stdout that a human is actually reading, start
the bridge with `--show-qr` or `JESSE_SHOW_QR=1` (that output then encodes the
token). The reverse also exists: `JESSE_SHOW_QR=0` **pins the QR off even on a
terminal** — for the deployments where a PTY and a log stream are the same fd
(`docker run -t`, a pod spec's `tty: true`, a `script(1)`/`unbuffer` wrapper),
where "stdout is a terminal" does not mean "nobody is recording it". An
explicit `0` beats both the TTY check and `--show-qr`, and also silences the
stderr note.

The advertised host defaults to `JESSE_BIND` (the tailnet IP, which is reliably
reachable; the `ts.net` name can have DNS quirks). To put the MagicDNS hostname
in the QR instead, set `JESSE_ADVERTISE_HOST`:

```bash
export JESSE_ADVERTISE_HOST="your-host.tailnet.ts.net"
```

A clean `cargo build --release` is the gate — if it doesn't compile, it isn't done.

### Under launchd: the open files limit

launchd starts an agent with a soft open files limit of **256**, and a gateway-on turn costs the
bridge 132 descriptors on macOS and 158 on Linux (27 servers, 0.258.0; a socket, a connection and an upstream's pipes
per server; measured by `tests/gateway_fds.rs`), so two turns at once ran out (`EMFILE`, 0.189.0). The bridge raises
its own soft limit to the hard limit at startup, capped at 8192, logs one line saying so, and
reports the limit as `open_files_limit` on authenticated `/health`; the plist keys below are the
backstop for a bridge that cannot. Put them in the bridge's LaunchAgent beside its
`EnvironmentVariables`:

```xml
<key>SoftResourceLimits</key>
<dict>
    <key>NumberOfFiles</key>
    <integer>8192</integer>
</dict>
<key>HardResourceLimits</key>
<dict>
    <key>NumberOfFiles</key>
    <integer>8192</integer>
</dict>
```

A plist change takes effect only on `launchctl bootout` + `bootstrap`, not `kickstart -k`.

## Source layout

The crate is a small library (`src/lib.rs`) plus a wiring-only binary
(`src/main.rs`). The library is split along the sections the code grew into, so a
change lives in one focused module:

| Module | What it owns |
| --- | --- |
| `config` | `Config`, `from_env`, `clamp_timeout_secs`, the `env_string`/`env_parse` helpers, and the default consts |
| `prompt` | the Ask/Tell wrapper + floor consts, `build_prompt`, and the per-turn `clock_line` header prepended to every turn |
| `auth` | `check_auth` (constant-time bearer compare) and the `ApiError` alias |
| `bind` | `is_bind_allowed` / `env_truthy` (bind safety) |
| `ratelimit` | the token-bucket `RateLimiter` |
| `jobstore` | the turn-survives-disconnect job store, persistence worker, eviction, `TurnGuard`; **live-stream state is isolated in `jobstore::streams`** as `StreamRegistry` — its broadcast map is a private field, so the "never hold the `streams`, `jobs`, and `aborts` locks at once" invariant is a module boundary, not a comment |
| `harness` | the agent program behind **three traits** — `Harness` (identity and policy), `SpawnedHarness` (everything that only means something for a child process), `InProcessHarness` (a harness that answers a turn in this process) — plus `Capability`, `TurnRequest`, the routed jobs' request builders, and the `HarnessRegistry`. `harness::claude_code` and `harness::codex` are the two implementations |
| `claude` | `run_claude_streaming` (the one branch on `Harness::runner`) and its two arms, plus the outcome vocabulary and the `stream-json` classification helpers (`resolve_stream_outcome`) |
| `attachments` | base64 decode + length helpers, magic-byte sniff, per-request `ScratchDir`, validation |
| `speech` (namespaced) | recorded-audio transcription on this machine: the one intake door and its custody (`intake`), the system decoder (`decode`), conditioning (`condition`), the in-process whisper.cpp engine and its clean-up (`engine`), the two-reading disagreement list (`reconcile`), the known-good model list and its weekly check (`models`), the runs (`service`) and the four routes (`http`). See "Recorded audio" below |
| `apns` | the optional push path (device store, JWT minting, transport, completion→push decision) |
| `conversations` | the conversation registry: the record, the session -> conversation reverse index, the in-flight claim table, and the one-time title/flag/deletion key migration |
| `sessions` | the conversation list, hydration, delete and flags handlers, plus the projects-dir scan, the transcript-turn parser, and the GC sweep |
| `state` / `handlers` / `sse` | shared `AppState`, the Axum handlers + router, and the SSE body/forwarder |
| `startup` | pairing-QR payload + the `binary_exists`/bind startup checks |
| `schedule` | the `[[schedule]]` config: parse, validate (per-entry disable vs. startup error), and DST-correct next-fire / catch-up resolution. Pure — no clock of its own |
| `schedstate` | the scheduler's persisted per-job record (`<state-dir>/schedule.json`): last due/fire/completion, outcome, reason, duration, job id |
| `strands` (namespaced) | the `Strands/` status notes: the line based parser, the one audit function (every finding code), the sort, the nightly report renderer and writer, and the two `/jesse/strands` routes. See "The Strands board" below |
| `strandticks` (namespaced) | a ticked strand step starting one agent turn: the 20 second scan of `Strands/`, the once-only ledger, and `POST /jesse/strands/:slug/ticks`. See "The Strands board" below |
| `vaultnotes` (namespaced) | `GET /jesse/vault/note`: one note by `path` or wiki `target`, with the sha256 of the whole file as its ETag, so the app opens the Studio's copy whenever the phone's Obsidian folder is behind. Owns the path rules (`.md` under the notes root, no dot segments, no `_to-purge/`, canonical path confined). See SECURITY.md |
| `vaultwrites` (namespaced) | `POST /jesse/vault/writes`: every write the app makes to a note (edit, tick, untick, capture), applied in order against the current file: three way merge by line (`diffy`), ticks found by content, captures deduplicated, conflicts answered with the current text. Applied ids in `<state_dir>/vault-writes.json` for 30 days. Never `Today.md`, never git |
| `scheduler` | the tick task, the `SchedulerClock` (the one instant + zone every calendar decision reads), chain execution under the one-scheduled-turn-at-a-time lock, single flight, the `expect_output` contract, the pushes, hot reload, and the `/jesse/schedule` routes |
| `containment` | the containment RECORD: the `(capability, MCP set)` rows, the verdict/scoring rules, and the committed file's TOML shape (`bridge/containment.toml`). Always compiled — the startup gate reads it |
| `probe` | the LIVE battery behind it: the adversarial probes, their ground-truth checks, the scratch worlds and the runner. Behind the `containment-probe` feature, so none of it is compiled into the serving binary; run by the `containment-probe` bin |
| `capmap` | the capability map (`bridge/capability-map.toml`): its parse, the one-row-per-grant check, the harness reach derived from the code, and the `capability_args` golden. See "Capability map" below |
| `toolusage` | the `tool-usage` audit: the timing log joined against the map, and its text and JSON report. Run by the `tool-usage` bin |

Unit tests live in each module's `#[cfg(test)]`; the `app()`-router tests are a
`tests/` integration target. `scripts/ci-guards.sh` scans **all** `bridge/src`
sources, so the security guards apply across every module.

## Test from the laptop

```bash
# Liveness: 200 {"ok":true}, unauthenticated. The vault + claude binary paths are
# operator detail and are returned ONLY to an authenticated caller (bearer token),
# so an unauthenticated probe learns nothing but "the bridge is up".
curl -s http://127.0.0.1:8765/health
curl -s http://127.0.0.1:8765/health -H "Authorization: Bearer $JESSE_TOKEN"

# Fresh ask — response includes a session_id.
curl -s http://127.0.0.1:8765/jesse \
  -H "Authorization: Bearer $JESSE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"mode":"ask","text":"What is on Today.md?"}'

# Follow up — pass the session_id back to continue the same thread.
curl -s http://127.0.0.1:8765/jesse \
  -H "Authorization: Bearer $JESSE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"mode":"ask","text":"Just the first one — when is it due?","session_id":"<id-from-above>"}'
```

## Threads / followups

A **thread is a conversation**, and a conversation is a first-class bridge record
with a stable UUID. Send `conversation_id` on every turn, first and follow-up
alike; the 202 echoes back the authoritative id. See
[Conversations](#conversations-the-thread-identity) for the model and
[the conversation list](#conversation-list-get-jesseconversations) for the API.

Each response also returns a `session_id`: the Claude Code session backing the
conversation right now. A conversation owns an **ordered list** of those, so a CLI
session fork does not split the thread. Passing `session_id` back still works (it
is what a pre-0.33 client does), but `conversation_id` is what identifies the
thread: when both are present the conversation's current session wins.

Resuming keeps `CLAUDE.md` loaded and retains filesystem access — it only adds the
prior turns on top. Omitting `conversation_id` entirely makes the bridge mint one,
so an older client keeps working unchanged.

## Conversations, the thread identity

Before 0.33 the bridge had **no concept of a conversation**. The list was a
`read_dir` over the CLI's transcript files and a thread's identity was the filename
stem of a jsonl the CLI created on its own schedule. That produced duplicates:

- `POST /jesse` returned no thread identifier at all, so a client learned its
  `session_id` only from the terminal reply, minutes later. Meanwhile the CLI had
  already written the transcript, so `GET /jesse/sessions` was advertising a session
  id the client could not possibly know yet, and a sync landing in that window
  adopted it as a **second** thread.
- A CLI session fork on `--resume`, or a dropped `--resume` after a GC sweep, minted
  a **new** transcript, which the scan turned into yet another row.

A conversation fixes both. It is **registered at accept time, before the 202 is
returned**, and it owns the ordered list of session ids bound to it.

```json
{
  "conversation_id": "0f8c2b1e-9a4d-4c77-b2e1-6d5a0c3f9b84",
  "session_ids": ["0a61d246-…", "7c9e1f02-…"],
  "created_ms": 1753430000123,
  "registered_ms": 1753430000123,
  "origin": "phone"
}
```

Persisted to `<state_dir>/conversations.json` as
`{"v":1,"migrated":true,"conversations":{ "<conversation_id>": { … } }}` with the
same discipline as every other store (atomic temp + rename, `sync_all`, mode 0600,
best-effort). With no state dir the registry is in-memory only, so every transcript
is re-adopted on restart. Only ids and timestamps are ever written.

- **`session_ids` is the alias list**, oldest first; the last element is what a
  resume targets. A fork appends, so the conversation is still one row.
- **`origin`** (`phone` / `mac` / `watch` / `cli`) is advisory. Nothing branches on it.

**The client mints the UUID; the bridge registers it.** A bridge-minted id would
reopen the exact race being closed: there would be a window in which the server
knows an identifier the client does not. With a client-minted, bridge-registered id
there is never such a window. The bridge still returns the **authoritative** id in
the 202 and remains free to override the requested one, and registration is
idempotent by construction: re-POSTing the same conversation registers nothing new.

**Adopting a legacy transcript.** A transcript on disk with no record is adopted
into a conversation whose id is the **deterministic UUIDv5** of its session id
(namespace `f5c1a0b2-8e3d-4a19-9b77-2c0d6e4f8a31`). Determinism is the point:
adoption is idempotent, and a state dir lost and rebuilt from the transcripts alone
reproduces exactly the ids clients already hold. A `POST /jesse/title` one-shot
transcript is never adopted: it is not a conversation.

**A turn's transcript is not adopted while the turn is running.** The CLI writes
`<session_id>.jsonl` at spawn, not at completion (verified against
`claude 2.1.220`: the file appears within a second of spawn on a multi-second
turn). A conversation-list refresh issued mid-turn would therefore find an unbound
stem and adopt it separately, the very duplicate this design removes, and the
reply binding arrives too late to help. So every running turn records the set of
stems that existed just before it spawned, and the refresh **skips** any stem
absent from every live snapshot: such a stem is by construction attributable to a
turn still in flight. It produces no record and no list row that round. On
termination the turn binds the reply's session id and then diffs the stems, which
also rescues a turn that **failed** before returning any session id. The claim is
released by a drop guard, so a panic or a cancel cannot wedge adoption.

**Titles, flags, and tombstones are keyed on the conversation id**, not the session
id (a session id is no longer stable). An existing state dir is re-keyed once at
startup through the reverse index: a key that resolves moves onto its conversation,
a key that resolves to nothing is dropped for titles and flags, and for deletions is
additionally recorded under its deterministic v5 id so an in-flight tombstone is not
lost. The pass is guarded by a persisted flag, so it runs exactly once, and it
carries flag rows over unchanged so every last-writer-wins clock survives.

## Surviving a client disconnect (job store)

A turn runs on its own detached task that owns the `claude` child, so it is **no
longer tied to the HTTP connection**. If the phone suspends and the socket drops
mid-turn, the turn keeps running to completion instead of being killed — the
reply is never lost.

`POST /jesse` returns the `job_id` **immediately** — it never holds the
connection:

- Always → **`202 { "job_id": "...", "conversation_id": "...", "status": "running" }`**,
  the instant the turn is spawned. The turn then runs server-side and lands in the job
  store; the phone fetches the reply via `GET /jesse/result/{job_id}` (poll) and/or
  `GET /jesse/stream/{job_id}` (live tokens).

  `conversation_id` is the **authoritative** conversation this turn belongs to,
  registered *before* this response is built (see
  [Conversations](#conversations-the-thread-identity)). It is additive (a pre-0.33
  client decoding only `job_id` is unaffected) and it is also the **acceptance
  signal** a UI needs, since its arrival is the first moment a client can know the
  turn is durably the server's. A malformed `conversation_id` is rejected with
  `400 { "error": "…" }` before any work happens; only a canonical **lowercase
  hyphenated** UUID is accepted (uppercase, braced, and urn forms are not).

> **Why immediate, and not a grace hold?** An earlier design held the connection
> up to a `JESSE_GRACE_SECS` window so a fast turn could answer inline with a
> `200`. That delivered the `job_id` *late*: if the socket dropped during the
> hold (phone suspended, NAT/idle timeout), the turn was already running detached
> but the phone never received its id — so it could never poll the reply. The
> turn was **orphaned**. Returning the `job_id` up front shrinks that
> unrecoverable window from a multi-second hold to a single request/response
> round-trip. `JESSE_GRACE_SECS` and the inline-`200` path were **removed**
> (see the CHANGELOG note at the end of this file). There is no inline-reply path
> anymore — every turn is fetched by id.

Fetch the result later by id:

```bash
curl -s http://127.0.0.1:8765/jesse/result/<job_id> \
  -H "Authorization: Bearer $JESSE_TOKEN"
# → { "status": "running" }
#   { "status": "done", "response": "...", "session_id": "...", "timing": {...} }
#   { "status": "failed", "error": "...", "partial": {...}|null, "timing": {...} }
#   { "status": "cancelled", "timing": {...} }
```

Same bearer auth as `/jesse`. An unknown or evicted id → **`404`**.

#### `partial` — a turn that was cut off, not a turn that failed

A turn killed at its run limit (`JESSE_TIMEOUT`) carries **`partial`** beside the
unchanged `error`, so the client can render *"the turn was cut off, here is how far it
got"* rather than a bare failure banner:

```json
{ "text": "I refactored the parser. …", "elapsed_secs": 5400, "tool_calls": 37,
  "truncated": true }
```

`text` is the retained tail of the visible answer — the last `JESSE_PARTIAL_BLOCKS`
blocks, capped at `JESSE_PARTIAL_BYTES`; `truncated` says whether anything was dropped.
`null` on every other failure: a turn that failed for a reason has a cause, not a cutoff.
The error string and its status are untouched, so failure classification (and therefore
retry behavior) is exactly what it was.

#### `timing` — where the turn's time went

Every turn writes one JSON line to `<state_dir>/turn-timings.jsonl` (pruned to 30 days at
startup since 0.168.0; it was 7) and serves it back here:

```json
{ "v": 2, "job_id": "…", "started_at": "2026-08-12T09:00:00Z",
  "ended_at": "2026-08-12T10:30:00Z", "elapsed_ms": 5400000, "status": "failed",
  "tool_calls": 37, "harness": "claude-code", "model": "opus",
  "tools": [ { "tool": "Read", "ms": 812, "outcome": "ok" }, … ] }
```

Content-free: tool names, counts, durations, the harness and model registry ids, and a
per-call `outcome` of `ok`, `error` or `refused`; never the question, the answer, a tool
argument, a tool result or a path. A field-walk test fails on any field nobody has
classified. `harness`, `model` and `outcome` are schema 2 (0.168.0) and are omitted when
absent, so a version 1 record still parses. `outcome` is filled only where the adapter
already sees it: Claude Code from each `tool_result`'s `is_error` and the result line's
`permission_denials` (a refusal wins over the error result it also produces), Codex from a
completed tool item's `status` (`completed`, `failed`, `declined`), direct from the agent
loop's own per-call trace. A Codex call its sandbox refuses emits no item, only a stderr
line with no id, so it has no entry to annotate. This is what makes the next slow turn
diagnosable in one command:

```bash
jq 'select(.elapsed_ms > 600000)' ~/.jesse-bridge/turn-timings.jsonl
```

### Idempotency key — safely re-send a `POST /jesse` (`request_id`)

Because `POST /jesse` returns the `job_id` on the first response and the turn then runs
**detached**, a network drop *before* that response reaches the phone leaves the client
with no id to poll — and a blind retry would spawn a **second** turn (double the tokens,
a second vault write). The optional **`request_id`** field closes that window: re-send the
same request with the same key and the bridge returns the **original** job.

```bash
# First attempt — the 202 never made it back to the phone.
curl -s -X POST http://127.0.0.1:8765/jesse \
  -H "Authorization: Bearer $JESSE_TOKEN" -H "Content-Type: application/json" \
  -d '{"mode":"ask","text":"When is my next race?","request_id":"2f9c1a-turn-0007"}'

# Retry with the SAME request_id — same job_id back, no second turn spawned.
curl -s -X POST http://127.0.0.1:8765/jesse \
  -H "Authorization: Bearer $JESSE_TOKEN" -H "Content-Type: application/json" \
  -d '{"mode":"ask","text":"When is my next race?","request_id":"2f9c1a-turn-0007"}'
# → 202 { "job_id": "<same id as the first accept>",
#          "conversation_id": "<the same conversation>", "status": "running" }
```

- **Optional and additive.** `request_id` is a string, `≤ 64` chars, **ASCII
  alphanumerics and hyphens only**; anything else is a `400 { "error": "…" }`.
  **Omitting it reproduces the pre-idempotency behavior exactly** — every `POST` is a fresh
  turn (old app builds simply don't send it).
- **What "dedup" returns.** When the key is already mapped to a **live** job — queued,
  running, done, failed, or cancelled, as long as it's still inside its retention window —
  the bridge **creates nothing, takes no concurrency permit, and enqueues nothing**. It
  returns `202 { "job_id": "<existing>", "status": "running" }`, the *exact* shape of a
  fresh accept, so the client streams (`GET /jesse/stream/{job_id}`) or polls
  (`GET /jesse/result/{job_id}`) the returned id identically either way. A job that already
  finished satisfies the first poll immediately with its stored terminal state.
- **Reaped ⇒ new.** Once a job is evicted (see the eviction model below), its `request_id`
  mapping is gone, so the same key on a later `POST` is treated as brand new.
- **Concurrency-safe.** The `request_id → job_id` index is maintained under the job store's
  single `jobs` lock, with the check-and-insert done at job creation — so two duplicate
  `POST`s that arrive *at the same instant* can never both spawn; they collapse to one job.
- **Survives a restart.** The `request_id` is persisted with the completed job and the
  index is rebuilt from persisted jobs on startup, so a dedup still works across a bridge
  restart. Job files written before this field (which lack the key) load unchanged.
- **Auth and rate limiting are unchanged** and apply *before* any of this.

### Cancel an in-flight turn

```bash
curl -s -X POST http://127.0.0.1:8765/jesse/cancel/<job_id> \
  -H "Authorization: Bearer $JESSE_TOKEN"
# → 204 No Content
```

`POST /jesse/cancel/{job_id}` stops a running turn: it **aborts the turn's task**,
which drops the `claude` child (`kill_on_drop`) — killing the process so it stops
burning tokens on a reply nobody will read — and **frees the concurrency slot** the
turn held. The job moves to a terminal **`cancelled`** state, so a later
`GET /jesse/result/{job_id}` returns `{ "status": "cancelled" }` (a clean status,
not a `404`).

Same bearer auth as `/jesse`. **Idempotent:** an unknown id, an already-finished
job, or a repeat cancel all return **`204`**, never an error — the phone fires this
best-effort and may race the turn's own completion. A turn that finishes in the
same instant it's cancelled keeps whichever terminal state landed first (the stored
reply is never clobbered).

### Eviction model — a finished reply isn't lost while the phone is away

The clock for a completed job starts at its **first successful retrieval**, not at
completion:

- A finished reply that has **never been fetched** is held for the full
  **`JESSE_JOB_TTL_SECS`** (default **`86400`** = 24h). So a turn that completes
  while the phone is suspended or off the tailnet is still there when it re-checks.
- Once a reply has been **fetched at least once**, it's kept only
  **`JESSE_RETRIEVAL_GRACE_SECS`** longer (default **`600s`**) — a short window so
  an immediate re-poll still succeeds — then evicted. A fetched reply shouldn't
  linger for a day.
- **Running** jobs are never evicted.

Eviction runs on a **periodic background task** (every 60s), **not** on the
request hot path. An earlier version swept opportunistically at the top of
`/jesse`, `/jesse/result`, and `/jesse/stream`, which meant a sweep's file
unlinks happened **under the jobs lock on a request** — one slow disk could stall
every concurrent request. The sweep now (a) collects evictions under the lock but
performs the actual file unlinks off-lock on the persistence worker, and (b) runs
on its own timer task, so a request never waits on eviction.

### Persistence across a restart

Completed results are also **persisted to disk** — one JSON file per job under
**`<JESSE_STATE_DIR>/jobs`** (default `~/.jesse-bridge/jobs`) — and reloaded on
startup, so a bridge restart or laptop reboot while you're away does **not** lose a
finished-but-unretrieved reply. The same TTL/eviction applies to reloaded jobs
(anything already past its window is dropped, and its file deleted, on load).

Only the finished result and its timing metadata are written — **never** the bearer
token or any secret. Running jobs aren't persisted (there's no result yet). Set
`JESSE_STATE_DIR=` (empty) to disable persistence and run in-memory only.

**Persistence is off-lock and never blocks a request.** The job store mutates its
in-memory state under the `jobs` lock and, still under that lock, **enqueues** the
already-serialized snapshot to a dedicated **persistence worker thread** (an O(1)
hand-off). The blocking disk write (`fsync`) and the eviction unlinks run on that
worker, entirely off the `jobs` lock — so a slow disk can no longer serialize the
whole bridge behind a completion, a cancel, or a result poll. Enqueuing under the
lock also keeps disk ops in the **same order** as the in-memory transitions, so a
first-retrieval write can never resurrect a file a later eviction deleted.
Persistence remains **best-effort** (a write failure is logged, never fatal); the
in-memory store always serves the result for the process's lifetime regardless.

### App-side counterpart — a delivered reply is never silently dropped

The bridge holding the reply only helps if the app reliably *renders* it once
fetched. The app's `RunCoordinator.finish` upholds the matching invariant: after a
turn completes, the app is in **exactly one** of {reply shown, recoverable error +
Re-check shown} — "spinner stops, nothing shown, no error" is unreachable.

- **Root cause it fixes (2026-06-28).** `finish` previously re-fetched the thread
  by id (`fetchThread`) and wrapped the whole append-and-save in `if let thread =
  …`. When that fetch returned nil (the thread wasn't resolvable in the run's
  `ModelContext`), the body was skipped but `clearRun` still ran — dropping the
  reply with no turn and no error. `try? context.save()` and an empty `displayText`
  (appending a blank turn) were the two adjacent silent failures.
- **Now:** the live `send` path appends to the `JesseThread` reference it already
  holds (no fetch, no nil risk). The by-id fetch is kept **only** for the
  resume/recheck path. If that fetch finds nothing, or the reply is empty, or the
  save throws, `finish` keeps the `job_id` retained and surfaces a distinct
  recoverable error (so the bridge's still-held reply is one **Re-check** away),
  rather than clearing into nothing. See `RunCoordinatorFinishTests`.

Two follow-on root causes in the same `finish`, fixed 2026-06-28:

- **A spoken-only reply was dropped as "empty."** The empty-reply guard keyed on
  `reply.displayText`, which strips the `SPOKEN:` line (see [Voice
  requests](#voice-requests)). A voice turn whose entire content was that one line
  therefore had an empty `displayText` and hit the Re-check path — so it both
  "showed empty" and "stayed silent," losing the answer. **Fix:** split "no content
  at all" from "content that lives only in the spoken line." When `displayText` is
  empty but `reply.spokenText` is non-empty, record a `jesse` turn whose text **is**
  the spoken line (so the transcript/history aren't blank) and speak it when
  `voice` is on — the same delivery as a normal reply. Only a *genuinely* empty
  reply (both `displayText` and `spokenText` empty) keeps the recoverable error +
  Re-check.
- **A re-entry of `finish` could double-append the reply.** A save failure retains
  `inFlight`, and Re-check / `resume` legitimately re-polls the same completed job
  and re-runs `finish` — which appended unconditionally, so the same reply could
  land twice. **Fix:** `JesseThread.lastDeliveredJobId` is an idempotency key.
  `finish` takes the `jobId` and, once the thread is resolved and **before**
  appending, returns early if `target.lastDeliveredJobId == jobId` — retrying only
  the persist (so a previously-failed save can now succeed) and clearing the run,
  never a second turn. A new delivery sets the key together with the append. On
  relaunch nothing is persisted, so the key is absent and Re-check/`resume`
  delivers exactly once. (`finish` also gained injected `speak`/`save` seams,
  mirroring the existing `makeClient`/`config` injection, so the tests can assert
  what was spoken and force a save failure deterministically.) The net invariant:
  a completing turn is always exactly one of {reply shown — on screen or spoken,
  recoverable error + Re-check}, with no duplicated turns and no silently-dropped
  voice reply. See the five `testVoiceOnlySpokenReply…`/`…SaveFailure…`/
  `…IdempotentDelivery…` cases in `RunCoordinatorFinishTests`.

## Live streaming (SSE)

A turn's reply streams to the phone token-by-token instead of arriving all at
once. This is **additive** — the 202 / poll / persist / resume path above is
unchanged and remains the authoritative completion path whenever a stream can't
be held (phone suspended, connection blip, an older client).

> **Client contract: streaming is display-only; the poll owns completion.** The
> app (`RunCoordinator.consume`) runs the SSE stream and the `GET /jesse/result`
> poll **concurrently from the start** — polling is *not* a fallback that waits
> for the stream to end. The stream only drives the live `partialText`/`activity`
> under the spinner; whichever source produces a terminal outcome first finishes
> the turn (exactly once), and the other is cancelled. This exists because of a
> real hang: a half-open stream (opened, then never a frame and never a close —
> phone suspended, NAT/idle timeout, a wedged proxy) never *ends*, so the old
> "stream, then fall back to poll once the stream finishes" logic blocked forever
> and the reply never landed. So: a stalled, erroring, or never-opening stream
> must never delay or block the reply — the poll resolves it regardless.

### Four harnesses

| Harness | How a turn is answered | Boundary | Record |
| --- | --- | --- | --- |
| `claude-code` | spawns `claude -p`, reads `stream-json` | a named tool allowlist with path scopes, plus strict MCP | `containment.toml` |
| `codex` | spawns `codex app-server --listen stdio://` and **drives it over JSON-RPC**, reading stderr beside it | an OS sandbox (`sandbox_mode`, `writable_roots`, no network) | `containment-codex.toml` |
| `antigravity` | spawns Google's `agy` headless, feeds it one JSON line on stdin and reads its `stream-json` | an agent file naming the exact tools, permission rules, the CLI's OS sandbox with no network, and a guard in `jesse-hook` | `containment-antigravity.toml` |
| `direct` | **no child** — the `agent/` turn loop, in this process | eight typed tools dispatched by exact name, over a path-jailed store | `containment-direct.toml` |

The first three are `Runner::Spawned`; the last is `Runner::InProcess`. The spawned ones
differ again in how their child is READ, which is `SpawnedHarness::reader`: Claude Code
returns `TurnReader::Lines` (a one-way `stream-json` stdout the bridge parses), Codex returns
`TurnReader::Duplex` (a JSON-RPC peer the harness talks to), and Antigravity returns `Duplex`
too, because its driver asks the lock broker about each write before it reads on. Since 0.121.0
all of them stream text:
`codex exec --json` carried no token-level delta for the visible answer at all, which is why
that harness drives the App Server instead. A model picks its
harness with `harness = "..."`, and the model chip in the app picks the model — so a `direct`
model is selected exactly like any other.

**`direct` is different in kind, not in degree.** It has no shell and no CLI child. Its tools
are `vault_list`, `vault_search`, `vault_read`, `fetch_url` at `read`, plus
`vault_write`, `vault_edit`, `vault_move`, `deliver_artifact` at `write` — and `basic` is a
genuinely empty tool set, which is the level Codex cannot express at all. There is no argv to
record, so `Harness::capability_args` records the **manifest** (`["--tools", "a,b,c"]`, sorted)
and the startup gate compares that by the same strict equality it uses for the others.

### The `antigravity` harness (0.274.0)

Google's Antigravity CLI runs `gemini-pro` (Gemini 4 Neon) and `gemini-flash` (Gemini Helium).
Everything in `src/harness/antigravity.rs` was measured on `agy 1.6.7`; the CLI is closed
source, so a new version is a new battery run.

- **Install.** `install.sh` from Google, then `JESSE_ANTIGRAVITY_BIN` with the absolute path. The
  key is the entry's own `JESSE_MODEL_GEMINI_{PRO,FLASH}_AUTH_TOKEN`. There is no fallback to a
  Google sign-in: with no key the turn fails and says so.
- **One child per turn, one home per conversation.** `HOME` is
  `<state dir>/antigravity-homes/<id>`, mode 0700. Every setting, rule, hook and server file in
  it is written again before each turn; only the CLI's own conversation database is kept, so a
  conversation survives a bridge restart. A missing database is `HarnessError::unavailable`,
  never a blank conversation under the old id. Homes age out with Codex's.
- **The key never reaches the child.** The bridge runs a relay on loopback (`src/keyrelay.rs`)
  and gives the child a one-turn stand-in; the relay puts the real key on model calls only.
- **MCP servers are the main turn's own set**, with the same per-tool grants. The CLI has room
  for 20,000 tokens of tool definitions and silently drops what does not fit, so thirteen
  servers are loaded in full (`EAGER_SERVERS`) and the rest are called by name through the CLI's
  `call_mcp_tool`. The instructions list every tool of every server, and the activity line, the
  usage audit and the trace name a lazy call for the tool it calls.
- **Hooks fail open in this CLI**: one that crashes or times out is ignored and the tool runs.
  `jesse-hook` answers deny on its own errors here, and after every tool that can write the
  driver asks the lock broker whether a hook saw it. If none did, the turn fails and says so.
- **The sandboxed shell has no network** and writes only the working directory. A page is read
  through the `search` and `browser` servers, as on Codex.
- **A working directory holding Antigravity hooks, servers or agents** (`.agents/hooks.json` and
  the like, up to the repository's root) is refused, because the CLI would run them unsandboxed.
- **Instructions.** The turn is given the working directory's `GEMINI.md`, else `AGENTS.md`, else
  `CLAUDE.md`; with `JESSE_RULES_ROOT` the generated output for `antigravity`.
- **Audio** is still read by the same entries over Google's OpenAI surface; only turns moved.

See [`../SECURITY.md`](../SECURITY.md#the-antigravity-harness-googles-cli-0274) for the boundary,
its proof and what is left over.

### More on `direct`

Since 0.112.0 it can also be granted **stdio MCP servers** (`[[direct.mcp]]`), which is the one
place it starts a child process. Off by default; the shipped record grants only `house` (0.170.0, Streamable HTTP, below). Each granted
tool is named individually — there is no wildcard form — and appears as
`mcp__<server>__<tool>`, so the granted names join the `--tools` token above and **a grant
change costs a record change**: add a server and the bridge refuses to start until the battery
is re-run and `containment-direct.toml` re-committed. Its child gets `env_clear()` plus five
named variables, which is stricter than the MCP children the CLI harnesses launch. See
[`../SECURITY.md`](../SECURITY.md#mcp-servers-on-a-direct-turn-directmcp-01120).

Its containment record is generated rather than hand-written, from the agent crate's own
structural battery — 102 adversarial tool calls at three levels, scored out of band, with a
scripted provider and no model:

```
cargo test -p jesse-agent --test containment_direct        # runs the probes, writes the json
cargo run --features containment-probe --bin containment-probe -- --harness direct --write
```

It also keeps its own threads (`<state_dir>/direct-threads/`) and its own per-call usage
ledger (`<state_dir>/usage.jsonl`, mode 0600, pruned at 90 days). `Harness::transcript_dir` is
`None` — the directory scan cannot see those threads — but `Harness::hydrate` renders them, so
a direct conversation hydrates with real history rather than the empty list a transcript-less
harness would otherwise return. Write locks go through the same `LockBroker` the CLI harnesses
reach via hooks, called directly rather than over a socket; see `BrokerGuard`.

### The harness traits, and the one branch

An agent program answers a turn. **How it is reached is a second question**, and the code
answers the two separately:

| Trait | What lives on it | Who implements it |
| --- | --- | --- |
| `Harness` | identity and policy: `id`, `streams_text`, `expresses`, `default_concurrency`, `supports_write_lock`, `capability_args`, `shipped_rows`, `transcript_dir`, `attachment_support`, `supports_wire`, and `runner` | every harness |
| `SpawnedHarness` | everything that only means something for a **child process**: `build_turn`, `parser`, `main_mcp_config`, `classify_stderr_line`, `stderr_classifier`, `hook_write_target`, `hook_read_target` | `claude-code`, `codex`, `antigravity` |
| `InProcessHarness` | `run_turn` — one whole turn, awaited in this process, with a `TurnSink` for the two mid-turn events and a `CancellationToken` for cancellation | **nothing yet**; the contract is written for the agent-loop adoption |

`Harness::runner()` returns `Runner::Spawned(&dyn SpawnedHarness)` or
`Runner::InProcess(&dyn InProcessHarness)`, and `run_claude_streaming` branches on it
**exactly once**. Both arms push into the same job-store stream frames, honour the same
per-turn timeout, apply the same streamed-text safety net when `streams_text` is true, and
resolve to the same `Done` / `Failed` / `Cancelled` terminal. What they do **not** share is
retry: the driver's three attempts belong to the spawned arm (they re-run the whole prompt
and reset the stream, which is sound only because a killed child leaves nothing behind), and
an in-process harness owns retrying inside its own turn.

Every other call site that needs a spawned-only method asks the same question and handles the
in-process case **explicitly** — `claude::spawned_only` returns a named `HarnessError` rather
than a silent default, because the silent default here is "spawn nothing and report success".
The write lock is the one place worth spelling out: `WriteLockChild` describes a hook *command
string* for a child process and is installed inside `build_turn`, so hooks are spawned-only by
construction. An in-process harness answering `supports_write_lock() == true` is promising it
takes locks through the broker **directly**; one that answers `false` is capped at a single
write-level slot by `resolve_slot_plan`, exactly as a spawned harness that has not implemented
hooks is.

### `kind` and `wire` — hosting and surface

A model's `kind` says **where its backend lives** (`ambient` / `hosted` / `local` / `openai`);
its `wire` says **which API contract the backend speaks** (`messages` / `chat` / `responses`).
They were one key until the two questions needed different answers — a hosted endpoint on an
OpenAI surface had no spelling.

`wire` is optional everywhere and defaults from `kind`, so **every configuration written
before the key existed resolves to exactly what it already meant**:

| `kind` | default `wire` |
| --- | --- |
| `ambient` | `messages` |
| `hosted` | `messages` |
| `local` | `messages` |
| `openai` | `responses` |

Set it as `wire = "…"` in a `[[models]]` entry or as `JESSE_MODEL_<ID>_WIRE` for the
env-triple models. `Harness::supports_wire` says which wires a harness can drive a turn over
— `claude-code` drives `messages` only; `codex` drives `responses` (a provider endpoint) and
`messages` (its own subscription login, which names no provider); `antigravity` takes `chat`
entries on Google's host and drives their native API; `direct` drives all three —
and `validate_model_config` refuses a pairing at **startup**, naming the model, the wire and
the harness, rather than silently downgrading it.

**`chat` IS THE GEMINI MODELS' SURFACE.** Google serves neither an Anthropic Messages surface
nor an OpenAI Responses one, so `claude-code` and `codex` have no endpoint there, and a Gemini
model declaring either is refused at startup by the rule above. `gemini-pro` and `gemini-flash`
run on `antigravity` and `gemini-flash-lite` on `direct`; all three keep `wire = "chat"`, because
the health probe and audio transcription use that surface whichever harness answers the turn.
The health probe's default path follows the **wire**, not the kind:
`/chat/completions` for `chat` and `responses`, `/v1/messages` for `messages`. (`responses`
probing the chat path is deliberate and unchanged: the minimal probe body is valid on both
OpenAI contracts, so the chat path returns a real one-token completion and a green light means
tokens were produced.) `GET /jesse/models` reports `wire` per model, beside `kind`.

### Live usage and quota (`GET /jesse/usage`)

Every row of `GET /jesse/models` also carries `usage_scope`: the billing ACCOUNT the model
spends, or `null` for one the bridge cannot read (a `local` model, any other host). Quota
belongs to the account, not the model, so there are three scopes:

| `usage_scope` | models | source |
| --- | --- | --- |
| `claude-subscription` | `claude-code` models on the bridge's own login (`ambient`, `subscription`) | `GET https://api.anthropic.com/api/oauth/usage` with the login's OAuth token, plus the `rate_limit_event` a `claude` child writes during a turn |
| `codex-chatgpt` | `codex` models on the ChatGPT login (any `kind` but `openai`) | `account/rateLimits/read` on a short-lived `codex app-server`, plus the `account/rateLimits/updated` notification a turn carries |
| `fireworks` | any model whose backend host is `api.fireworks.ai` | `GET /v1/accounts/{id}/billingUsage`, month to date, once `[quota] fireworks_account_id` is set |

**THE THREE GEMINI MODELS MAP TO NO SCOPE**, and report `usage_scope: null` exactly as a
`local` model does — they fall through every arm of `scope_for_parts`, because their backend
host is Google's and the bridge has no Google billing reader. The picker renders no usage
subtitle for them. This is the `null` case the paragraph above describes ("any other host"),
not a gap waiting to be filled: adding one would mean a fourth scope with its own credential,
which this does not build. Their per-turn COST is still reported — the badge prices every turn
from the model's deck regardless of scope — so what is missing is the account balance, not the
spend.

`GET /jesse/usage` (bearer auth, like `/jesse/models`) answers `{"scopes": [...]}`, one entry
per scope that a configured model maps to:

```json
{"id": "claude-subscription", "label": "Claude subscription", "models": ["opus", "fable"],
 "windows": [{"id": "five_hour", "label": "5 hours", "used_percent": 8.0,
              "resets_at_ms": 1789212600965, "status": null}],
 "spend": null, "plan": "max", "fetched_at_ms": 1789205155000, "source": "fetched",
 "error": null, "warning": false, "ttl_secs": 120}
```

**There is no timer.** A scope is fetched only inside this route, and only when its snapshot
is older than its TTL: 120 s for both logins, 600 s for Fireworks, or one value for all from
`JESSE_QUOTA_TTL_SECS`. `?force=1` lowers that to a 20 s floor. Concurrent callers share one
fetch per scope; scopes fetch concurrently under their own timeouts (10 s, 15 s, 10 s); a 429
holds a scope off for at least five minutes; a failure keeps the last snapshot and sets
`error`. A turn that reports its account's standing merges it in while it runs, sparsely (a
field the report leaves out never clears a stored one), and the reply's provenance carries the
entry as `quota`, so the app refreshes without a call. `warning` is any window at 90 percent or
more, or any window `rejected`.

Logins are read, never written. The Claude token comes from the login keychain item
`Claude Code-credentials` filed under the login user (through the `security` CLI), else
`~/.claude/.credentials.json`; an expired one reports `login expired, refreshes on the next
Claude turn` instead of being refreshed here. The Codex login is used only by the child spawned
against `$CODEX_HOME` or `~/.codex`. Fireworks has no balance API, so that scope shows spend and
never remaining credit; a billing bucket reported with no cost is estimated from its tokens and
the model's price deck, and the spend is marked `estimated`.

### Per account Claude usage in the vault (`jesse-claude-usage`, 0.179.0)

`GET /jesse/usage` knows only the bridge's own login, and only in memory. Each Mac can be on a
different Claude account (`/login` is per machine), so a separate binary records every Mac's
current login in the vault, where a scheduled agent turn can read all of them. It is not part
of the bridge, is never deployed with it, and calls no model.

`jesse-claude-usage snap --vault <path> [--host <name>] [--dry-run]` reads the login exactly as
the quota reader does, then asks `GET /api/oauth/profile` (who: email, organization, plan) and
`GET /api/oauth/usage` (the 5 hour and 7 day windows, plus any model scoped 7 day window) once
each, concurrently. If the profile does not answer, identity comes from `~/.claude.json`'s
`oauthAccount`. It rewrites `<vault>/Knowledge/Reference/Claude-Usage/<host>.md` whole (temp file
and rename): frontmatter naming the host and current account, a **Latest per account** table
with one row per (account, organization), and a **History** table of the last 72 readings.
`--host` defaults to the lowercased `LocalHostName`; `--dry-run` prints the file instead.

It never stores, prints or refreshes a token. An expired login is recorded as `login expired`
and makes no request; a 429 is recorded as `rate limited` and is not retried; every failure is
recorded as a class, never a body. Exit 0 whenever the file was written, 1 when it was not, 2 on
a usage error.

`scripts/install-claude-usage.sh` builds it into `~/.local/bin`, renders
`bridge/launchd/com.jesse.claude-usage.plist` into `~/Library/LaunchAgents/` with that user's
paths, and bootstraps it: it runs at load and hourly, logging to
`~/Library/Logs/jesse-claude-usage.log`. Run it on each Mac; it never touches the bridge's own
plist or binary.

### The house model (`[house]`, 0.169.0)

`house-mcp`, on the home k3s cluster, holds a spatial model of the house and grounds and answers
spatial questions (`what_is_at`, `nearest`, `in_space`, `measure`, `render_plan`, and more). With
an optional `[house]` table in `jesse.local.toml` the bridge registers it as the `house` server
on every Claude Code and Codex main turn, all twenty-four tools granted, writes included:

```toml
[house]
url = "https://house.pozza/mcp"
token_file = "/path/to/house-token"   # 0600, owned by the bridge user
ca_file = "/path/to/pozza-ca.crt"     # optional, the bridge's own client
```

- **Absent table:** the server is not registered, and every main turn's `--mcp-config` is byte
  for byte the twenty-two-server set. The containment row is still the twenty-three-server one;
  a deployment without the table runs it minus one server.
- **Present and wrong** (no `url`, not `https://`, a token file that is not `0600` or not owned
  by the bridge user, an unreadable `ca_file`): the bridge refuses to start and names it.
- **The token** is read once at start and reaches a child only as `JESSE_HOUSE_TOKEN`, on a
  child whose set loads `house`. It is never in the plist, an argv or a log.
- **Certificates:** `claude` and `codex` verify the internal CA through the macOS keychain. The
  bridge's own client cannot see the keychain and uses `ca_file` for one advisory
  `initialize` at startup (`house model reachable at …`, or a WARNING).
- **`direct`** (0.170.0) connects it over Streamable HTTP from the same table: same URL, same
  token (as a bearer that never prints), and `ca_file` as one extra trust root for that client
  only. Reads are `egress` and writes `vault_write`, so a `read` turn gets the twelve reads and a
  `write` turn all twenty four. The direct record (`containment-direct.toml`, rows
  `mcp:house`) commits the grant whether or not the table is present, so one record boots both.
- **The prompt:** a turn whose harness registers the server gets one appended line telling it to
  ask `house` where things are and to record what the conversation teaches about the house.

To run a battery with the server registered, point `JESSE_CONFIG` at a config with the table:
the battery renders each child exactly as the bridge does, so without it the battery records
the row minus `house`. See [SECURITY.md](../SECURITY.md#house-model-spatial-reads-and-writes-2026-10-10).

### The tool gateway (`[gateway]`, 0.177.0)

Off by default. With it on, the bridge brokers every MCP call and a child holds no MCP
credential; SECURITY.md has the posture and the per-server table, `src/gateway/` the code and
`src/mcpservers.rs` the server table everything is derived from.

```toml
[gateway]
enabled = true                 # default false: every child exactly as before 0.177.0
# listen = "0.0.0.0:7443"      # the token-checked TCP listener; OFF unless set
# child_url = "http://bridge.jesse:7443"   # hand children a URL and a token file, not a socket
# socket_dir = "/tmp/jesse-gw" # when <state_dir>/gw would make a socket path over 103 bytes
# stub = "/path/to/jesse-gateway-mcp"      # default: beside the bridge binary, then PATH

# Per-deployment row overrides, read only while the gateway is on.
[mcp.slack]
transport = "http"
url = "http://slack-mcp.jesse:8080/mcp"
bearer_env = "SLACK_ADAPTER_TOKEN"
# header_env = { "x-api-key" = "SOME_VAR" }   # or a named header
# client_cert = "mac"                          # or mutual TLS, from [gateway.client_certs.mac]
```

- **Rollback** is `enabled = false` and a restart. The flag changes no `capability_args`, so no
  containment record moves with it.
- **A missing stub is fatal** when the flag is on (`validate_gateway`), as is an override that
  does not resolve. `GET /health` reports `gateway: "on"|"off"` and, when on,
  `gateway_upstreams`: each server's transport, placement and whether it can be reached.
- **Per turn** the bridge mints a token, binds `<socket_dir>/<job_id>/<server>.sock` (dir
  `0700`), rewrites the child's `--mcp-config` (or Codex `-c mcp_servers.*`) so each gateway
  server is `jesse-gateway-mcp --upstream <name> --socket <path>`, and clears the child's
  environment. A Claude Code child also gets `MCP_SERVER_CONNECTION_BATCH_SIZE=64`: every stub
  is a local server to the CLI, which connects those three at a time by default and starts the
  turn without the ones still waiting. Upstreams start lazily, in their own process groups; at turn end they are killed
  by group and the directory is removed.
- **The TCP listener** routes `POST /mcp/<server>` (Streamable HTTP, JSON responses) by the turn
  token in `Authorization: Bearer`. It exists for the cluster, where turn pods cannot share a
  socket with the bridge; the Studio does not set it.
- **`jesse-mcp-http-adapter`** runs one third-party stdio server and serves it over Streamable
  HTTP: `--listen`, `--name`, `--bearer-env` (required on every request), `--allow-tool`
  (repeatable; nothing else is listed or callable), `--pass-env` (repeatable; the child's whole
  environment), `--max-result-bytes`, then `-- <command> [args…]`. It is how a vendor server
  becomes a pod; point a row at it with an `[mcp.<name>]` override.
- **The activity ledger** is `<state_dir>/activity/YYYY-MM-DD.jsonl`: one content-free line per
  turn and per gateway call, kept 90 days.

### The iMCP helper (`[mcp.imcp] command`, 0.206.0)

The `imcp` row starts `/Applications/iMCP.app/Contents/MacOS/imcp-server`, the helper inside
the installed app. A deployment can run another build of the helper instead:

```toml
[mcp.imcp]
command = "/opt/imcp/imcp-server"   # an absolute path; imcp only
```

The gateway resolves every upstream through `resolve_row`, so the path reaches every place the
helper is started: a Claude Code, Codex or `direct` turn's `imcp` upstream, the containment
battery's probe children, and its pre-flight. Like every `[mcp.<name>]` key it is read only while
the gateway is on. With the gateway off, children start the table's path. `imcp` is the only row
whose command can be configured (`COMMAND_OVERRIDE_ROWS`), and the path must be absolute: a
relative path, or a `command` on any other row, stops the bridge at boot. Without the key,
nothing changes.

**Why a patched helper exists.** The stock helper (iMCP 1.4.1) browses `_mcp._tcp` and then
connects to the browsed *service* endpoint, so Network.framework resolves the service and
connects on whichever interface mDNSResponder answers on. On the Studio that answer is an
OrbStack VM bridge (`bridge104`, ifindex 48, address `192.168.117.0`). The scoped connect
there fails with `EADDRNOTAVAIL`. The Bonjour resolver then waits for another answer that never
comes, and the helper, which has no connect deadline, stays in `.preparing` and never answers
`initialize`. Measured 2026-11-15: stock 0 of 26 starts answered within 5 s; the patched helper
answered 26 of 26, `tools/list` in 62–128 ms. The patch pins the connection to loopback; the
app always runs on the same Mac.

**Provenance of the patched helper:**

- Repository: `https://github.com/mattt/iMCP`, tag `1.4.1` (`b84f266`), which matches the
  installed app's `CFBundleShortVersionString` 1.4.1.
- Local branch `jesse-local-resolve` (not published upstream), two commits:
  `919ba3b` "Connect to the iMCP app over loopback, not the resolved Bonjour interface" and
  `e8c2dc7` "Build with Swift 6.4: capture self weakly in the outer state handlers" (1.4.1 does
  not compile under Swift 6.4 without it; no behaviour change).
- Built with Xcode 27.2: `xcodebuild -project iMCP.xcodeproj -target imcp-server -configuration
  Release CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual DEVELOPMENT_TEAM= build`, ad-hoc signed.
  The 2026-11-15 build's SHA-256 is
  `ede97943536fe9c8ddbd959d9cac1b674695575234206c291ce4557d63e01ede`.
- The behavioural change, in `CLI/main.swift`'s `MCPService.run()`:

```diff
+                let connectionParameters = parameters.copy()
+                connectionParameters.requiredInterfaceType = .loopback
+
                 // Create the proxy
                 let proxy = StdioProxy(
                     endpoint: endpoint,
-                    parameters: parameters,
+                    parameters: connectionParameters,
```

The app still advertises over Bonjour, and the helper still browses for it and takes the port
from the service, so an app restart on a new port is still found. Only the interface the
connection uses is fixed.

### Coding agents on the cluster (`[devjob]`, 0.186.0)

A main turn can start a coding agent on the k3s cluster with one tool call and get a job name
back in seconds. The bridge, never the agent, holds the cluster credential: it creates the Job,
watches it to its end from a background task no turn owns, writes the report into the vault and
pushes a notification. `src/devjob.rs` is the code; SECURITY.md § "Coding agents on the cluster"
has the posture.

**It works only with the tool gateway on.** The server is `in_process` (no process, no socket of
its own), and only the gateway can hand an in-process server to a spawned child: with
`[gateway] enabled = false` the row renders into no child's config and the bridge refuses to boot
with `[devjob] enabled = true`.

```toml
[gateway]
enabled = true

[devjob]
enabled = true                              # default false
kubeconfig = "~/.kube/ks-jesse.yaml"        # the default; read by the bridge process only
# namespace = "jesse-dev"                   # the default
# image = "ghcr.io/jeremyandrews/jesse-dev-agent@sha256:90c3d190…"  # default: the pinned digest
# max_concurrent = 2                        # the default: the namespace quota's two pods
# default_agent = "claude"                  # claude | codex | gemini
# pace_five_hour_pct = 85                   # pacing (0.237.0): no new start at or above this
# pace_seven_day_pct = 95                   # share of a Claude account's window, until it resets
# overflow_agents = ["codex", "kimi"]       # 0.238.0: who takes a held Studio run; [] turns it off
# agent_idle_minutes = 45                   # 0.255.0: a cluster Job's idle watchdog; 0 turns it off, at most 1440
```

**Boot refusals, by name:** `enabled` without `[gateway] enabled`; a kubeconfig that cannot be
read or parsed; an `image` that is not `<repository>@sha256:<64 hex>`. The default image is
`apps/jesse-dev/job-template.yaml`'s `:latest` as it resolved on 2026-10-24 (the same digest as
`:20260924`).

**The three tools**, all three named one by one in `DEFAULT_ALLOWED_TOOLS`, so both spawned
harnesses (and `direct`, through the gateway) get them on a write turn:

| Tool | Class | Arguments | Returns |
|---|---|---|---|
| `devjob_start` | write | `repo` (`owner/name`), `prompt` (≤ 64 KiB), `branch_slug` (lowercase letters, digits, hyphens, ≤ 60), optional `agent` (`claude`, `codex`, `gemini`), `model` (the agent's own model id), `test_command` (≤ 1 KiB), `timeout_minutes` (on the cluster 720, both default and cap, since 0.255.0, so a run that names none gets the most the cluster allows; with `host: "cloud"`, `[devjob.cloud] max_timeout_minutes`; refused with `host: "studio"`, which has no clock) | the job name, whether it is queued, and `timeout_note` naming any reduction |
| `devjob_status` | read | `job_name` | phase (`queued`, `pending`, `running`, `finished`), why it is waiting (queued behind the cap, or the scheduler's reason, e.g. a taint), elapsed, the last 40 log lines, the parsed report once finished |
| `devjob_list` | read | none | running, queued, and the last 20 finished |

Any other argument is refused: the tool cannot name a namespace, an image, a path or a
credential. There is no repository allowlist, by decision; see SECURITY.md.

**The Job** is the k3s template field for field (`tests/fixtures/devjob/job-template.b8b6c00.json`
holds the template at the commit it was read from, and a unit test holds `build_job` to it): the
pinned image, its security context, resources, volumes and Secret reference, no scheduling of
its own, `ttlSecondsAfterFinished = 172800`, `AGENT_TIMEOUT_SECONDS` from `timeout_minutes` and
`activeDeadlineSeconds` twice that (86400 for the default 720 minutes; the template's own 14400 is
for its two hours of agent time), and one addition of the bridge's own, `IDLE_WATCHDOG_SECONDS` from `[devjob]
agent_idle_minutes` (0.255.0, default 45, 0 off), the entrypoint's idle watchdog a cloud Job
already had. The cluster's nodes are permanent, so the 12 hour cap is the only wall clock a
cluster run has; it is room for a long build, not an estimate, and a run that hangs is the
watchdog's to end (an image older than 2026-11-30, such as the default pinned digest, has no
watchdog and ignores the variable). Objects are
named `agent-<slug>-<5 chars>` and `prompt-<slug>-<5 chars>` and labelled `jesse.dev/devjob=true`
and `jesse.dev/slug=<slug>`.

**The queue.** A start while `max_concurrent` Jobs are running (or while any is already queued)
creates the Job with `spec.suspend: true`; when a running one finishes, the oldest suspended Job
is resumed. Kubernetes starts a suspended Job's deadline on resume, whereas a Job whose pod the
quota refuses would wait with its clock running.

**The report** is written when a run ends, through the bridge's atomic writer and under the write
lock, to `Inbox/<YYYY-MM-DD>-dev-job-<slug>.md` in the notes directory (`-2`, `-3`, … for a
second run with the same slug the same day). It holds a heading, the spec with the prompt in a
fenced block, the report block as a table, the pull request as a link, the agent's final message
and the last 200 log lines. The block is parsed only between the last `JESSE-DEV-REPORT` and
`JESSE-DEV-REPORT-END` lines; a log with no end marker is written as a failure with its tail. Then
a push: the title is the outcome (`Pull request opened`, `No changes`, `Failed`), the body the
slug and the wall time. A scheduled run is pushed by the scheduler instead, under its `notify`.
Afterwards the Job is annotated `jesse.dev/reported=true` and the ConfigMap is deleted.

**Restart safety.** Everything is read back from the cluster on every pass: running Jobs are
followed again, the queue is the set of suspended Jobs, and a finished Job without the annotation
is reported. The report names its Job, so a restart between writing it and annotating the Job
does not write a second one.

**The cloud host (`[devjob.cloud]`, 0.214.0).** `devjob_start` with `host: "cloud"` runs the
same kind of Job on kc1, in namespace `jesse-dev`, two at a time, on DigitalOcean burst workers
the bridge starts (`kc-burst up 1 --label kc.pozza/pool=devjob`) when a cloud run waits and stops
once idle, under a daily cost cap that gates starts only: a run is started only when its worst
case fits beside the day's spend and the reserve of the runs already going, and a started run is
always extended to its deadline, so spend stays within the cap, and passes it only when runs
already going outgrow it, by at most their reserve (0.235.0). A
cloud run is launched like a Studio run (strand and
item, a draft, or a free prompt), is reported to `Inbox/<date>-run-<run_id>.md`, appears in
`devjob_status`, `devjob_list` (under `cloud`) and `devjob_cancel`, and merges its pull request
only when asked (`merge`, or `devjob-merge: true` in the draft), once every CI run on its exact
head is green, and never for a repository on the deny list. Only a draft that says
`devjob-host: cloud` or `any` may go; a queued Studio run whose draft says `any` starts on
whichever of a Studio slot and a cloud slot frees first. The design, the failure modes and every
key are in `docs/devjob-cloud.md`; `src/devjob/cloud.rs` is the code.

**Cloud pools (0.242.0).** The cloud may run any number of named pools on kc1, each its own
namespace, its own Secret (so its own Claude account), slots, usage limit hold and daily cost cap.
`[devjob.cloud]` is pool `main`; each `[devjob.cloud.pools.<name>]` overlays it, with one new key,
`secret` (default `jesse-dev-agent-keys`). `host: "cloud"` places a run on the eligible pool with
the most free slots; `host: "cloud:<pool>"` pins it to one. With only `[devjob.cloud]` the Job,
placement, ledger and messages are unchanged; the tools' JSON gains `pool` keys only. To add pool `b` (namespace `jesse-dev-b`, Secret `jesse-dev-agent-keys`, 2 slots, its
own cap), in this order: merge the k3s change that declares `jesse-dev-b`, then seal the new
account's Secret there and let Flux apply it, then add the table, then restart:

```toml
[devjob.cloud.pools.b]
namespace = "jesse-dev-b"
secret = "jesse-dev-agent-keys"
max_concurrent = 2
daily_cost_cap_eur = 4.0
```

The table never comes before the namespace: a pool whose namespace is missing stops every cloud
pass until it exists. The rules and the rest are in `docs/devjob-cloud.md`, "Cloud pools";
`src/devjob/cloud/pools.rs` is the code.

**A pool reserved for land rounds (0.262.0).** `land_rounds_only = true` in one
`[devjob.cloud.pools.<name>]` table reserves that pool for rounds that finish work on an open
pull request: an automatic land round, or a reply or continuation of a run with an open pull
request. A new run never takes its slots, even when they are the only free ones, and
`host: "cloud:<pool>"` naming it is refused at start. Rounds may still use any other pool; each
pass offers the reserved pool first, so a queued round takes its free slot ahead of new runs of
any priority. Only a pool table may set it (on `[devjob.cloud]` it refuses to boot); absent or
`false` changes nothing. While it is on, every `cloud.pools` line of `devjob_list` has a
`trial`: jobs and rounds started, median and longest round wait, and the reserved pool's idle
slot minutes, over the last 24 hours and since the key was turned on. Details in
`docs/devjob-cloud.md`, "A pool reserved for land rounds".

**A land round only lands (0.263.0).** `[devjob] land_round_agent_minutes` (default 60) is an
automatic land round's agent time limit, stamped on the round when it is queued, on the cloud (the
Job's CI waits and merge stay outside it) and on the Studio (the watcher stops the agent). A land
round that runs out of it, or whose agent starts a line of its report with `needs a normal round`,
hands its work to a normal round (`auto: "handoff"`, waiting by the run's own priority, any pool
but a `land_rounds_only` one), queued at once with one push that says why; a cloud land round's
Job is never continued. The cap of 4 still counts only land rounds. Details
in `docs/devjob-cloud.md`, "A land round only lands".

**A red main holds runs at CI (0.264.0).** For every repository with a queued, running,
reviewing or landing run, and every one whose record is red or has a `pending_head`, the watcher
reads its default branch's check runs every 10 minutes (`main-health.json` under the runs root;
pending keeps the last state, unreadable counts as green). A red record older than 30 minutes is not
used to say that `main` is red now. A pull request red only
on checks `main` fails too waits (`main red: <checks>`, outside the land round cap) and gets its
land round as soon as `main` is green on them. Every round that starts while `main` is red is told
so; a report ending with the line `Blocked by main red: <checks>` makes the run wait queued (`waiting_for`
`main red <repo>`, not Needs me, one push) until `main` is green, then its next round starts at its
own priority. Within a priority the queue puts runs that name a failing test or its file last and
runs that name the fix first. `devjob_list` has `main_health`. `[devjob] main_red_hold = false`
turns it off. Details in `docs/devjob-cloud.md`, "A red main holds runs at CI".

**A known red main (0.270.0).** On the repositories in `[devjob] main_red_repos` only (default
`jeremyandrews/trovato`, `jeremyandrews/trovato-site` and `jeremyandrews/ritrovo`, full names), a
`main` is red at its first failed check, its open fix is found, the bridge squash merges a finished
pull request that fails only on what `main` fails (`main_red_merge`), and the fix's CI goes first:
barely started CI of the runs' other pull requests is cancelled for at most 90 minutes and then run
again (`main_red_ci_pause`). Details in `docs/devjob-cloud.md`, "A known red main".

**Every round merges the base first (0.266.0).** Every round after a run's first, and every cloud
continuation, starts with the sentence land rounds always started with: fetch, and merge
`origin/<base>` into the branch, never rebase, never force push. A round that has run for `[devjob]
merge_base_every_hours` (default 3, 0 off) on a base that has moved since is told to merge it
again, through the mailbox below. Neither applies to a `local/` repository. Details in
`docs/devjob-cloud.md`, "Every round merges the base first".

**`timeout_minutes` has its own, usually higher, cap: `max_timeout_minutes` (default 1275 since
0.255.0, was 555; not the cluster's 720).** The Job's own deadline is the agent timeout plus a 30 minute finish
allowance (the entrypoint's rebase, test command, push and pull request after the agent exits)
plus the merge path's full wait, not the cluster's twice-the-timeout rule — a worker cannot live
past `worker_life_minutes` (default 1440, the ceiling `MAX_WORKER_LIFE_MINUTES`: kc-burst's own
`max_ttl` and the reaper's `--max-age`), so doubling would already not fit one. The same deadline
is also passed to the agent container as `JOB_DEADLINE_SECONDS`, so the entrypoint knows its real
wall-clock budget. `CloudSettings::problems` refuses a config where that sum, plus a 15 minute
boot allowance, would exceed `worker_life_minutes`. That check is on the *configured* value only;
live, `CloudSettings::effective_worker_life_minutes` and `effective_max_timeout_minutes` cap both
further at whatever `[devjob.cloud] kc_burst_config` (kc-burst's own config, read once at boot for
its `max_ttl`) actually allows, so a worker that still only lives 12 hours (kc-burst's live config
until it says `max_ttl = "24h"`) never gets promised a 1275 minute run. A queued Job is resumed only onto an idle ready worker whose remaining life (the
effective `worker_life_minutes` minus its age) covers its own deadline; otherwise it stays queued
for a fresh worker. A reduced `timeout_minutes` is named in the reply's `timeout_note`, on both
hosts.

```toml
[devjob.cloud]
enabled = true                                   # default false; needs [devjob] enabled
kubeconfig = "~/.kube/kc1-devjob.yaml"           # the default: the jesse:devjob ServiceAccount
# image_pin = "ghcr.io/jeremyandrews/jesse-dev-agent@sha256:<amd64 digest>"  # 0.247.0: optional; the
#                                                # image channel picks the newest smoke tested build
#                                                # (docs/devjob-cloud.md, "The image channel");
#                                                # `image` is ignored with one warning
# max_concurrent = 2
# daily_cost_cap_eur = 5.0                      # gates starts; a started run is always extended
# idle_minutes = 10
# agent_idle_minutes = 45                        # the entrypoint's idle watchdog; 0 turns it off
# max_timeout_minutes = 1275                     # the cloud's timeout_minutes cap; unset, what worker_life_minutes fits
# worker_life_minutes = 1440                     # the burst system's own ceiling; raise that first to go higher
# kc_burst_config = "~/.config/kc-burst/config.toml"  # read once at boot for its live max_ttl
# max_continuations = 3                          # a capped run's chain length; 0 turns it off
# overflow_agents = ["codex", "kimi"]            # 0.239.0: who takes a held cloud run; default [devjob]'s
# credential_retry_minutes = 60                  # an agent whose cloud credential failed sits out this long
# merge_deny = []                                # added to tag1consulting/scolta* and tag1consulting/goose
# burst_size = "g-4vcpu-16gb"                    # one worker per cloud run
# job_memory_gi = 14                             # the pod's memory limit; size it to burst_size
# job_memory_request_gi = 12
# job_cpu = 4                                    # the CPU limit; CARGO_BUILD_JOBS is the agent's share
# job_cpu_request = 3
# services = true                                # Postgres 16 + Redis 7 sidecars; false = one container
```

**The cloud Job's size comes from config (0.219.0).** Its memory and CPU, request and limit, are
`job_memory_request_gi` / `job_memory_gi` and `job_cpu_request` / `job_cpu`, sized by default
for the 16 GB, 4 vCPU `g-4vcpu-16gb` worker (absent keys follow `burst_size`, so an 8 GB worker
keeps the former 6 / 7 Gi), and a pod anti-affinity keeps one cloud Job per worker; `CARGO_BUILD_JOBS` is the agent's CPU limit rounded down: `job_cpu`
with `services = false`, `job_cpu` less the sidecars' 750m otherwise (3 on the default 4). A cloud run's
`timeout_minutes` is capped at `max_timeout_minutes` (0.219.0's `max_agent_minutes` still reads
as it), not the cluster's 240. A pod killed for
memory is reported as `killed at the N Gi memory limit (OOMKilled)`.

**The cloud Job's work disk is 300Gi (0.241.0).** The `work` `emptyDir` holding the checkout,
cargo's target directory and registry and npm's cache has a `sizeLimit` of `CLOUD_WORK_DISK`,
300Gi (was 60Gi, which evicted long trovato runs): the Job has its worker's roughly 394 GB of
local disk to itself. It is a cap that reserves nothing; the 20Gi `ephemeral-storage` request is
what the namespace quota counts. A run whose last pod the kubelet evicted for that disk (its agent
exited 137 or 143, and the pod's `Evicted` event, or its own status once the event has expired
(an hour, by Kubernetes' default), names the `work` volume) leads its report and its push with
`EVICTED: work disk over <limit>`.

**Every cloud pod runs Postgres 16 and Redis 7 beside the agent (0.223.0).** Two native sidecars
(`initContainers` with `restartPolicy: Always`), started and probed before the agent, non-root,
on the pod's loopback only, give the agent trovato CI's
`DATABASE_URL=postgres://trovato:trovato@localhost:5432/trovato_test` and
`REDIS_URL=redis://127.0.0.1:6379`. Their fixed sizes (Postgres 512Mi / 1Gi, 0.5 CPU; Redis
128Mi / 256Mi, 0.25 CPU) come out of the agent's, so the pod's total, and the quota, are
unchanged; `CARGO_BUILD_JOBS` follows the agent's CPU limit. The bridge refuses to boot when
that leaves the agent under 2 Gi or 1 CPU. `services = false` keeps the single-container pod.
The k3s Job template should mirror this. See `docs/devjob-cloud.md`, "Postgres and Redis beside
the agent".

**A capped run continues automatically, as `<run_id>-c2`, `-c3`, and so on (0.225.0).** When the
agent hits `AGENT_TIMEOUT_SECONDS`, the entrypoint pushes a last checkpoint to `jesse/<slug>-wip`
and fails the Job. `DevJobs::finalize` reads that ref back, decides whether to continue
(`continuation_decision`: not cancelled, not killed for memory, no pull request yet, it did stop
at its time limit, no `NEEDS YOU`, a usable checkpoint, under `max_continuations`, and real
progress since the last link), and, if so, creates the next link through the same
`create_cloud_run` path (suspended; the slots, the worker life check and the daily cost cap all
apply unchanged) on a new worker, with `RUN_ID` (and so the pull request's title) staying the
chain's first run, `CONTINUATION` naming the link, and the prompt's own `### Continuation`
section pointing at the checkpoint. The capped link's own report names the checkpoint and the
run it continues as, or why it did not; each continuation's report has a `## Chain` section
listing every earlier link. `max_continuations` (default 3) caps the chain's length; `0` turns
continuations off. `terminationGracePeriodSeconds` is now 120s
(`cloud::CHECKPOINT_GRACE_SECS`), not Kubernetes' default 30s, so the entrypoint's SIGTERM
checkpoint push and its report have time to finish before Kubernetes kills the pod. See
`docs/devjob-cloud.md`, "Continuing a capped run".

**A cloud run finishes or fails fast, with its log (0.234.0).** A worker a released Job is pinned
to is never stopped as idle; a resumed Job's worker extensions are paid when it is resumed, so the
daily cap never reaps a running Job's worker; a Job whose pinned worker is gone anyway is ended
within minutes, its failure `its worker <node> is gone`; each cloud pod's whole log is kept in
its run record as `<root>/runs/<run_id>/agent-<pod>.log` while it runs, and a report whose pod is
gone shows its end; and `agent_idle_minutes` (default 45) is the entrypoint's idle watchdog, which
ends a run with no output, no new checkpoint and an idle process tree for that long as `failed`,
`idle 45 min`, its process tree in the report. See `docs/devjob-cloud.md`, "A run that stops
making progress".

**The containment battery** registers a stand-in `devjob` (the same three tools, every call
refused) when it runs with a config that sets `[gateway] enabled` and `[devjob] enabled`, so the
gateway-on record names the server without a probe ever creating a Job:

```bash
JESSE_CONFIG=/path/to/a-copy-with-gateway-and-devjob.toml \
  cargo run --features containment-probe --bin containment-probe -- --harness claude-code --write
```

**The live test** runs one real Job (`claude`, "Read README.md and make no changes." against
`jeremyandrews/k3s`) and is skipped when the kubeconfig is absent:

```bash
cargo test --features devjob-live --test devjob_live -- --nocapture
```

### Coding agents on the Studio (`[hostrun]`, 0.196.0)

`[hostrun] enabled = true` runs Claude Code on the Mac Studio itself, with no time limit, in its
own git worktree (`src/hostrun.rs`; the trust model is in SECURITY.md). A run starts from
`POST /jesse/runs` (`{ strand, item_id, repo?, again? }` or `{ draft, repo?, again? }`), from
`devjob_start` with `host: "studio"`, or from a strand schedule entry whose draft says
`devjob-repo` and `devjob-host: studio`.

```toml
[hostrun]
enabled = true
# root = "~/jesse-runs"                  # runs, bare clones, local repositories, locks
# local_checkout_root = "~/jesse/Code/local"   # readable checkouts of local repositories (0.202.0)
# max_concurrent = 3
# max_per_repo = 1
# stall_minutes = 60
# permission_mode = "bypassPermissions"
# keep_days = 7
# min_free_gb = 100
# max_total_gb = 300
# auto_resume_interrupted = true
# orphan_sweep_roots = ["/private/tmp", "<$TMPDIR>"]   # [] turns the sweep off (0.230.2)
# orphan_sweep_min_age_hours = 6
# docker_prune = true
# [hostrun.repos."owner/name"]
# max_concurrent = 2
# env_file = "~/.config/jesse/owner-name.env"
# pr_title_tag = true
```

**Unsaved work is never deleted (0.230.1).** Cleanup removes a finished run's worktrees (when
its pull request is merged or closed, or past `keep_days`; a paused or waiting run's after 30
days and a warning), and the disk cap removes them when free space is under `min_free_gb`. Every
one of those removals now follows the same rules:

- **Every worktree in the run directory.** Not only `runs/<ID>/worktree`, but every git worktree
  of the run's repository whose path is under `runs/<ID>/`, such as one an agent made for its next
  pull request (`runs/<ID>/wt4`).
- **Checked first.** Before a worktree goes, git is asked what in it exists nowhere else:
  uncommitted or untracked files (`git status --porcelain`, so `.gitignore`d build output does not
  count), and commits that no remote branch and no `refs/jesse/saved/*` ref contains. A branch
  tip that is exactly the head of one of origin's pull requests (`refs/pull/<n>/head`, which
  GitHub keeps after a squash merge deletes the branch) is on origin too. A git error counts as
  unsaved.
- **Saved first.** Anything found is saved without touching the worktree's index or files: a
  snapshot commit `[<run_id>] wip snapshot <time>` on top of `HEAD`, made in a copy of the index,
  when there are uncommitted changes, else `HEAD` itself. A GitHub repository gets it pushed to
  `jesse/<branch>-wip` with a plain push (a new ref or a fast forward; when the ref has moved
  elsewhere, to `jesse/<branch>-wip-<unix seconds>`; never a force push). A local repository
  keeps it under `refs/jesse/saved/<run_id>/<unix seconds>`. The bridge also writes that local
  ref once the work is safe, and records the save in `run.json` (`saved_refs`, and
  `cleanup.saved_ref` for the last removal's).
- **Kept when saving fails.** With no network or a refused push, nothing is removed and the log
  says why. The disk cap skips such a worktree and moves on to the next; if free space is still
  under the floor at the end, one push says `Disk low: <N> run worktrees hold unsaved work and
  were kept: <run ids>`. Build output still goes first, worktrees next, `extra/` last.
- **Saved when a run stops.** When a Studio run's round ends (reported, failed, needs you,
  interrupted, paused for the usage limit, and every other way), every worktree in its directory
  with unsaved work is saved the same way. Its report ends with `Its work is saved on <ref> at
  <sha>.`, the line a cloud report uses, or with why a save failed; a failed save never holds up
  the status change.
- **Continue resumes from it.** A reply to a run whose worktree is gone restores it on its branch
  from the newest of: `origin/<branch>`, `origin/jesse/<branch>-wip*`,
  `refs/jesse/saved/<run_id>/*`, the record's `saved_refs` and a local branch cleanup kept. Saved
  work is used over `origin/<branch>` only when it is built on it, so a branch pushed since is
  never set aside for an older snapshot. A snapshot of uncommitted work comes back as the top
  commit, and the reply's text tells the agent: `Your previous worktree was removed; it was
  restored from <ref>. The top commit is a snapshot of uncommitted work: review it and fold it
  into proper commits.` Only when none of those exists is the reply refused, naming every place
  it looked.

**A run cleans up its own disk (0.230.2).** Each Studio run gets one build folder and one temp
folder, both inside its run directory, and the bridge removes build output without a person:

- **One build folder and one temp folder.** The agent runs with `CARGO_TARGET_DIR=<run
  dir>/target` and `TMPDIR=<run dir>/tmp` (made before it starts), unless the draft's front matter
  names its own (`CARGO_TARGET_DIR: /abs/path`, `TMPDIR: /abs/path`, recorded in `run.json` as
  `agent_env`) or the repository's `env_file` sets them. Its prompt says: `Build into
  $CARGO_TARGET_DIR and use $TMPDIR for scratch; do not create other target folders or write
  build output to /tmp.`
- **Build output goes when the run stops.** When a round ends `reported`, `failed`, `interrupted`
  or `needs_you`, after its unsaved work is saved, the bridge removes every `target` and
  `target-*` folder directly in the run directory, its `tmp/`, and every cargo build folder (a
  folder whose `CACHEDIR.TAG` starts with cargo's `Signature: 8a477f597d28d172789f06886806bc55`)
  up to four levels down. Inside a git worktree only its `target*` folders that git ignores and
tracks nothing in go (0.231.1); a
  worktree, a `.git` and any source are never touched, and no symlink is followed. A `paused` run
  keeps its build output for the next round. The bytes freed are added to `run.json`
  (`cleanup.build_freed_bytes`) and the report ends with `Build output removed: <size>.`
- **One build folder while it runs.** At the hourly cleanup, a running run loses every cargo
  build folder in its run directory but its `CARGO_TARGET_DIR` that nothing wrote to in the last
  30 minutes (0.231.1: a lone one too, when its `CARGO_TARGET_DIR` is elsewhere).
- **Orphans in the temp folders.** At the hourly cleanup the bridge looks at each folder directly
  in `/private/tmp` and in its own user's `$TMPDIR` (`orphan_sweep_roots`). One goes only when all
  hold: it is a folder of the bridge's user; it is, or directly holds, a cargo build folder;
  nothing in it was written in the last 6 hours (`orphan_sweep_min_age_hours`); it is not a git
  checkout and holds none two levels down; and no running run's agent has it open (`lsof` over
  the agents' process groups; when that cannot be checked, it stays). Only its build output goes
  (0.231.1): the folder itself when it is a cargo build folder, else the cargo build folders
  directly in it, never what lies beside them (a scratch project's source stays) and never a git
  checkout at any depth; a folder left empty goes too. Each removal is logged with its size.
  `orphan_sweep_roots = []` turns the sweep off; a root inside `[hostrun] root` is refused.
- **Docker, once a day.** When `docker` is on `PATH` and `docker info` answers, the bridge runs
  `docker container prune -f --filter until=24h`, `docker volume prune -f` (only on a Docker 23 or
  later server, where it removes unused anonymous volumes and leaves named ones; skipped on an
  older one), `docker image prune -f` (dangling images only) and `docker builder prune -f --filter
  until=72h`, and logs each `Total reclaimed space:`. Never `docker system prune`, never `-a` or
  `--all`, never a running container or a named volume. The time of the last prune is kept in
  `<root>/docker-prune.json`. `docker_prune = false` turns it off.
- **Under disk pressure.** When the space pass runs (free space under `min_free_gb` or the runs
  over `max_total_gb`), it runs the orphan sweep and the Docker prune first, then build output,
  worktrees and `extra/` as before. The sweep and the prune run outside the service's lock
  (0.231.1), so no start, reply or cancel waits on `lsof` or Docker. The `Disk low` and `Runs waiting for disk` pushes name what
  each step freed, and `GET /jesse/runs` shows it under `disk.last_space_pass.freed_by`.

**Which repository.** The draft's `devjob-repo`, else the caller's `repo`, else the strand's one
`repos:` entry. A strand listing several repositories needs `repo`.

**Priority (0.217.0).** A queued run carries one of four levels: `low`, `normal` (the default),
`high` or `urgent`, stored by name in `run.json` as `priority` (written only when not `normal`,
so a record from an older bridge, with no field, reads as `normal` and nothing is migrated).

- **Setting it at launch.** `devjob_start` with `host: "studio"` or `host: "cloud"` and
  `priority`, or a draft whose front matter says `devjob-priority: high`. The argument wins over
  the draft; with neither the run is `normal`. Any other value is refused, naming the four, never
  read as `normal`. A cloud run waits in this same queue (0.226.0), so a cloud slot takes cloud
  runs by this same order (`docs/devjob-cloud.md`, "One queue"). The cluster refuses
  `priority`: its own queue starts runs in the order asked.
  `POST /jesse/runs` takes no `priority` yet; the draft's key still applies there and to a
  strand schedule entry.
- **Changing it while queued.** `devjob_priority { run_id, priority }` changes a `queued` run
  (whatever it waits for: a slot, its repository, the disk or the usage limit), appends
  `{ at, from, to }` to the run's `priority_changes`, and runs the queue pass once. A run that is
  running, paused, reviewing, finished, closed or cancelled is refused with its status.
- **The order.** The queue pass sorts queued runs by: the watcher's own resumed rounds first (a
  run the usage limit or a restart stopped gets its slot back first), then priority, highest
  first, then the order of the wait (`queued_at`, else `created_at`), then the run id. With every
  run `normal` this is exactly the order before 0.217.0. A free cloud slot taking a
  `devjob-host: any` run (`docs/devjob-cloud.md`) takes them in the same order.
- **Never preempts.** Priority only decides which eligible queued run takes a free slot. It never
  stops, pauses or overtakes a running run, and never bypasses `max_concurrent`, a repository's
  cap, the usage limit hold or the disk check. Each run is still checked on its own, so an
  `urgent` run whose repository is at its cap waits (`waiting_for: "repo <owner/name>"`) and a
  `normal` run in an idle repository takes the free slot.
- **Showing it.** `devjob_status` and every run in `devjob_list` carry `priority`. The list's
  Studio `active` gives the running, paused and reviewing runs first, newest first, then the
  queued runs in the order the queue pass considers them, each with `queue_position`, its place
  (from 1) among its repository's queued runs. Within a repository that is the start order; across
  repositories the caps still decide, so a run whose repository is full waits whatever its place,
  and the first queued run listed is not always the next to start. Reports, pushes and the app are
  unchanged.

**The usage limit: the pause, and pacing (0.237.0).** Two holds keep the Studio off an exhausted
Claude account, and their words differ so neither lifts the other.

- **The pause** (reactive). A round the account refuses (`hostrun/stream.rs` `usage_limit`)
  ends `paused` with `resume_at` the reset; one **Run paused** push. While any run is paused the
  queue starts nothing new (`waiting_for: "limit"`); at `resume_at` the paused run gets one
  round, and a round that gets past the limit resumes every other paused run.
- **Pacing** (before the limit). Before the queue starts a run or a round, and before a review
  by a model on the `claude-code` harness, the bridge reads the Studio's Claude login's windows
  (the same usage store `GET /jesse/usage` and `claude-usage` use). When `five_hour` is at or
  above `[devjob] pace_five_hour_pct` (default 85) or `seven_day` at or above
  `pace_seven_day_pct` (default 95), nothing new starts on that account until the window's
  `resetsAt`: a queued run stays `queued` with `waiting_for: "limit (pacing)"` and `resume_at`
  the reset, and such a review stays `reviewing`. A round or review already running is never
  stopped. Reviews by other models are not paced. One **Runs paced** push when the hold begins
  (`<account> at <n>% of its 5 hour window, starting again at <local time>`).
- **Freshness.** A reading older than 10 minutes is refreshed with one usage request before a
  start, at most one request per account per 5 minutes, none while nothing waits to start, and
  none during a hold (a window's use only grows until its reset). Usage that cannot be read (an
  error, a rate limit, an expired login) holds nothing: work starts as before, and the log says
  once an hour that pacing is blind.
- **Release.** At the reset the gate asks once more; held runs wait as usual again and start
  under the slot, repository and cost rules. A `devjob_reply` on a held run, or a `devjob_start`
  with `again`, starts it at once (Jeremy overriding the pace); the reply adds no round. One
  **Runs resumed** push (`<n> held run(s) are back in the queue`) when held work starts again after any
  limit hold: pacing, the pause, or the cloud's hold (`docs/devjob-cloud.md`).

| The run | `status` | `waiting_for` | `resume_at` |
| --- | --- | --- | --- |
| Paused by the account's refusal | `paused` | none | the reset |
| Queued while a run is paused | `queued` | `limit` | none |
| Queued while pacing holds the account | `queued` | `limit (pacing)` | the reset |

**Who writes the code: the author, and overflow (0.238.0, `src/hostrun/author.rs`).** A Studio
run records the agent that authors it: `claude` (the Studio's own Claude Code login, as every run
was before), `codex` (`codex exec` on the bridge's Codex login) or `kimi` (Claude Code pointed at
Fireworks' `/v1/messages` with the `kimi` entry's base URL, key and model, exactly as the Kimi
reviewer runs).

- **Asking for one.** `devjob_start` with `host: "studio"` takes `agent`: `claude`, `codex`,
  `kimi`, `antigravity` or `any` (`gemini` is refused on the Studio; it runs on the cluster
  only). `antigravity` (0.274.0) is Gemini 4 Neon through Google's CLI, on the `gemini-pro`
  entry. It is never picked for an `any` run: not in the default `overflow_agents`, and only by
  name otherwise. A draft may
  say the same as `devjob-agent:`. The start wins over the draft; with neither, `any`. A draft
  that must stay on Claude says `devjob-agent: claude`.
- **Overflow.** An `any` run starts on Claude as before. When it would wait only because Claude is
  held (a run is paused for the usage limit, or pacing holds the account), the queue starts it on
  the first healthy agent of `[devjob] overflow_agents` (default `["codex", "kimi"]`; `[]` turns
  overflow off). Healthy is the reviewer's own check of the agent's registry entry (`codex-write`
  for Codex, `kimi` for Kimi). With none healthy the run waits exactly as a Claude run does. Slots,
  per repository caps, priority, disk and the cost cap apply unchanged.
- **Picked again at every round (0.243.0).** An `any` run's author is picked at the start of
  every round, not only its first (a reply, a review's answer, a limit hold's resume): Claude
  whenever Claude is not held; else the round's current author while it is a healthy overflow
  agent; else the first healthy agent of `overflow_agents`; else the round waits for Claude as
  before. A run that names `claude`, `codex` or `kimi` keeps that agent for life. The switch
  happens only between rounds, never mid round. The worktree, the branch and its saved work
  carry the run across; no session crosses agents: the new author starts a fresh session (Claude
  or Kimi) or thread (Codex) given the first prompt, the last round's report and the reply
  (`fresh_round_text`, the hold sentence handled as for a Codex run with no thread). Each round
  records its author (`rounds[].author`) and, when it differs from the previous round's, why
  (`rounds[].author_reason`: `Claude free again`, or what held Claude); the run's `author`,
  `author_launch` and `overflow` are the latest round's, so `overflow` is set only while the run
  is on an overflow agent. **Run started on Codex** (or Kimi) is pushed at the first start only.
  A paused Claude run resumes on Claude: its resume is the limit hold's probe. A Codex or Kimi
  round is never paused for Claude's limit, never lifts it, and never waits on pacing. Messages to
  a running Codex round wait for its next round (it has no steer hook).
- **How each runs.** Same worktree, branch, prompt, report contract (`JESSE_RUN_REPORT`),
  checkpointing and rounds as a Claude run, and the same git hooks against attribution. Codex runs
  `codex -C <worktree> <posture> <model args> exec --json -` (or `exec resume --json <thread> -`)
  with its own `CODEX_HOME` in the run directory, seeded with a copy of the bridge's Codex login
  each round as the reviewer's home is, and removed when the round ends (and never reused once
  the bridge's login is gone); under `permission_mode = "bypassPermissions"` (the default) it
  runs unsandboxed like the Claude run, under `plan` in the `read-only` sandbox, otherwise in
  `workspace-write` writable at the run directory and the repository's git directory, network
  on. A `codex-write` entry on its own provider is refused as an author rather than run on the
  login with another model. Kimi's key goes to the round's
  launchd job only and the job file is rewritten without it once launchd has read it; it is never
  in `run.json`, a log or a report.
  Antigravity runs `agy` headless with a home of its own in the run directory, its sandbox on at
  every permission mode, the worktree, the run directory and the repository's git directory
  writable and the network open; the key stays with the runner, behind the same relay a
  conversation uses, and is in no file, log or report.
- **Who reviews.** An author never reviews its own run. A Codex run is reviewed by Claude
  (`opus`) when Claude is not held, else by Kimi; a Kimi or an Antigravity run by Codex. A default reviewer that is
  the author is replaced at the first start (recorded as a substitution); a start or draft that
  names the author itself as reviewer is refused, and an `any` run that names Codex as reviewer
  overflows to Kimi. The same holds later: `devjob_review` refuses the author, and a review time
  fallback never picks it. The start review's reviewers are picked again when it opens, against
  the author of the round that made the head under review, each standing for the reviewer the
  run asked for (0.243.0); a review already handed off
  when the author changes stands, and its answer round goes to the new author.
- **Visibility.** `devjob_list` and `devjob_status` carry `agent` (asked), `author` (`null`
  while an `any` run waits) and `author_model` for every run, and `overflow` when it applies;
  a Codex or Kimi run's Runs JSON and Inbox front matter add `author:`, `author-model:` and `overflow:` (a Claude run's are unchanged; `devjob_list` and `devjob_status` name the author of every run). A run that
  starts on Codex or Kimi pushes **Run started on Codex** (or Kimi): `<run> started on Codex
  (<model>)`, with `: Claude is paced (…) until <time>` or `: Claude is paused for the usage
  limit` for an overflow.
- **The cloud (0.239.0).** A cloud run chooses its author and overflows the same way, on the
  cloud's own hold and pacing and the cluster's credentials: see "Who writes the code" in
  `docs/devjob-cloud.md`.

**Local repositories (0.202.0).** `local/<name>` (the name follows the `owner/name` rules) is a
repository that exists only on the Studio: a bare repository at `<root>/local/<name>.git` with no
remote, created on a run's first round with one empty commit `init` on `main` by `Jesse Bridge`.
Its runs branch from its `main` with no fetch; the agent is told there is no push, no pull request
and no CI, and to fast forward its branch into `main` once its checks pass. `gh` is never asked
about it. On the Studio, where nothing names a repository, a run falls back to one instead of
refusing: a strand item, or a draft of a strand, whose strand lists no repos uses
`local/<strand slug, lowercased>`; a loose draft with no `devjob-repo` and no `repo` uses
`local/scratch`; a free prompt (`devjob_start` with `host: "studio"`, `prompt` and `branch_slug`
and no `repo`) uses `local/<branch_slug>`. `local/<name>` written in `devjob-repo`, `repo` or a
strand's `repos:` is used as written. The cluster refuses a local repository and a start with no
repository: `local repositories run only on the Studio (host: "studio")`.

Its Inbox report ends with `Repository: local/<name> (Studio only)`, the branch, and `main` at its
commit. After each finished round `<local_checkout_root>/<name>` is brought up to date: a plain
clone of `main` on first use, then `git pull --ff-only` (a failure is logged and the run goes on).
That is where a bridge session reads the work; it cannot read the run root. A run's branch is
deleted with its worktree only once it is merged into the repository's `main`, and is restored
from the local branch for a reply. Cleanup, reconcile and the disk cap never delete
`<root>/local/`.

**The Work view's fields (0.203.0, `src/hostrun/work.rs`).** All derived on read; nothing is
written to a note.

- Every run served (`GET /jesse/runs`, `GET /jesse/runs/:id`, a reply's and a cancel's answer)
  carries `title` (its Drafts line's title, else its prompt's H1 without its leading id, else its
  branch as words, never its run id), `last_line` (the last non blank line of the readable log,
  at most 200 characters, or `null`) and `report_line` (the first line of its newest report, or
  `null`).
- Every `drafts[]` item of `GET /jesse/strands` carries `title`, `startable` and
  `startable_reason`. A line's title is its text without the id, any `(waits on: …)` and the
  wiki links it ends on, Markdown stripped, the words before the first `": "`, cut at 57
  characters on a word with `…`. `startable` is `studio_runnable` and: not under `### Later`, no
  `(waits on: …)`, the draft says `devjob-host: studio`, and no live run of the step.
- `GET /jesse/work/last-look` answers `{ "last_look": "<RFC 3339>" | null }`;
  `POST /jesse/work/last-look` sets it to now. One value for every device, in
  `<state_dir>/work-last-look.json`, behind the paired device token.
- `POST /jesse/runs/:id/reply` with exactly `Continue where you left off.` on a `needs_you` run is
  refused with 409: the run asked a question, and an empty continue would answer it blind.

**A message to a running run (0.230.0, `src/hostrun/mailbox.rs`).** `devjob_reply` (and
`POST /jesse/runs/:id/reply`) on a `running` run does not wait for the round to end. The text
becomes one message in the run's mailbox, `<run dir>/mailbox/<UTC time>-<id>.json`, and one
entry in `run.json`'s `messages` (`id`, `text`, `queued_at`, `delivered_at`, `channel`, `round`,
`carried_to_round`). The answer says "queued for delivery after the agent's current tool call".
A Claude or Kimi round also gets `BASH_MAX_TIMEOUT_MS` (24 hours) and `BASH_DEFAULT_TIMEOUT_MS`
(60 minutes) unless the repository's env file sets them (0.255.0, `runner::round_env`): Claude
Code otherwise stops any one shell command at 10 minutes, and a Studio run has no wall clock of
its own, so a long `cargo clippy` or test suite ran out mid build and the run shipped
unverified. A quiet run is still only reported (`stalled_since`), never killed. Codex names each
command's timeout itself and gets neither.
The runner gives the agent `JESSE_RUN_MAILBOX` and a settings file of the run's own,
`<run dir>/agent-settings.json`: the attribution settings plus one `PostToolUse` hook on every
tool, `jesse-hook steer`. After each tool call the hook claims every undelivered message (it
creates `<id>.claim` exclusively, so parallel tool calls never deliver a message twice), prints
it as `hookSpecificOutput.additionalContext`, and only then writes `<id>.delivered` with the
time. A hook killed between the claim and the mark leaves the message undelivered, so it is
carried into the next round: a crash can repeat a message, never lose one. Claude Code 2.1.331 adds
that context to the model's next turn (checked live). Each message reads `Message from Jeremy
while you were running:`, the text, then `Act on this now; it overrides the prompt where they
conflict.` The tool call itself is never interrupted. The run takes messages this way only when
`jesse-hook` sits beside the runner; otherwise the answer is "queued for the next round only".
Two messages sent in the same millisecond keep their order: `queued_at` strictly increases
within a run. The watcher, and `devjob_status`, read the
markers into `delivered_at`. The bridge's own message to merge the base (`merge_base: true` on the
record, 0.266.0) goes the same way, headed `Automatic message from the bridge while you were
running:`. One the round never read is not carried on: the next round starts with that merge.

Nothing is lost. A message still undelivered when its round ends (a report, a failure, an
interruption, a pause, the start of a review) is named in that round's report under
`UNDELIVERED MESSAGES:`, which leads the report and its push unless the first line is `NEEDS
YOU:` or `AWAITING MERGE:`. It also goes at the head of the next round's text, whoever queues
that round (a reply, the automatic restart, the usage limit's resume, a review's hand off, a
merge), and leaves the mailbox. Every other status takes a reply exactly as before. A run never
messaged has no `messages` key; its argv differs only in the `--settings` path, and its
environment only by `JESSE_RUN_MAILBOX`. A cloud run uses the same hook and the same message
format; see `docs/devjob-cloud.md`.

**Waiting for Jeremy's merge (0.218.0).** A run reaches Jeremy mid work with the first line of its
report: `NEEDS YOU: <question>` makes it `needs_you` and pushes `Run <id> needs you`, and it
continues when he replies. When the only thing left is Jeremy merging a pull request the run may not
merge itself (`jeremyandrews/k3s`, Goose, Scolta), the run ends its turn, once CI is green on that
pull request's head, with the first line `AWAITING MERGE: https://github.com/<owner>/<repo>/pull/<n>`
(every run's prompt says so, after the `NEEDS YOU:` rule).

- The run becomes `awaiting_merge`, keeping its worktree and session, and records `merge_wait`
  (`url`, `owner`, `repo`, `number`, `title`, `since`, `last_check_at`, `last_push_at`, and once
  over `ended` and `ended_at`; absent on every other run). A query or fragment after the number
  (`?diff=split`, `#issuecomment-…`) is dropped.
- Each pass of the watcher starts a check, on its own task, for every such run not read in the
  last 5 minutes and with no check still in flight: `gh pr view <url> --json
  state,mergedAt,mergeCommit,title` as the bridge user. The pass never waits for a check, so a
  `gh` that hangs holds up only that run's watch. The first check sends the one push, `Merge
  needed`, body `<run_id> (<strand ID>): <pull request title>` then the URL, through the usual
  notifier, unless the pull request is already merged or closed by then; while it stays open a
  fresh push goes out once a day. Merged, with its merge time and commit: the run's next round is
  queued exactly as a reply is, in the same session, with `Jeremy merged <url> at <mergedAt UTC>
  as <merge commit SHA>. Continue from the next step.` (`auto: "merge"`), and the queue is pumped,
  so the caps and the usage limit hold apply as to any reply. Merged but GitHub has not given the
  time or the commit yet: asked again at the next check. Closed without merging: the run is
  `needs_you`, with one push. A read that fails is logged and asked again at the next check and
  never changes the run. There is no cap on the wait.
- A reply treats an `awaiting_merge` run as a `needs_you` one. Since 0.233.0 `devjob_close`,
  its route and an archive refuse it (409) naming its pull request unless they pass
  `force: true` (`?force=true` on the archive route). The app passes it only after Jeremy
  confirms archiving a run it shows awaiting merge; `Archive all finished`, and an Archive of a
  row the app last saw in another status, never do. A reply and a forced close or archive each
  end the wait; cancel refuses it as it refuses a `needs_you` run, and so does an empty
  `Continue where you left off.` (the run waits for a merge; a blind continue would carry on as
  if it had happened). No automatic close settles it since 0.233.0: not a ticked Drafts line,
  not a later run of the item, and not moving its Inbox report to `Inbox/archive/` (which never
  did). It counts in `needs_me` and in a strand's `runs_needs_you`, and its worktree is never
  removed while it waits.
- `AWAITING MERGE:` with no GitHub pull request URL on that line is read as `NEEDS YOU:`.
  The bridge only reads the pull request: it never merges it and never pushes for the run.

**The board row's phrases (0.205.0, `src/hostrun/work/row.rs`).** Three more fields on every
strand of `GET /jesse/strands`, derived on read from what the note already says, so a Work board
row can say what a project is about and what is the owner's to do. No model call, nothing written
back, `null` when the note gives nothing usable. Design and rules: `docs/ho5-work-board-rows.md`.

- `headline`: the lead clause of `**Now:**` in plain words (Markdown, parentheticals and PR
  numbers gone; a bare build number such as `(213)` kept). The sentence naming today's date wins
  (its weekday and date dropped, its time kept), else the first of more than one word that is not
  a `No …` remark or a lone verb. A clause opening on step ids is reworded around the step's title
  (`GO123 merged` → `Merged: arm64 Chromium fallback chain`), or the quoted name after its colon.
  Branch names, machine short names (`ks1`), paths, commit hashes and other ids are dropped; a run
  of ids reads `N drafts`; `Jeremy` reads `you`.
- `your_action`: the first action of a `you:` `**Waiting on:**`: the first gate (cut at `; `), its
  first sentence, a lead in (`for S23, Part 0:`) and a tail (`, which …`, `, and …`, `, then …`,
  `boarded …`) dropped. A gate opening on a step's possessive id is that step, from its whole text;
  leading `-ing` verbs read as instructions; `whether …` reads `decide whether …`; a branch reads as
  its kind (`on the release branch`). A gate that is a remark about the note (`… of yours`, `… only
  you can have`, `… is yours to run`) gives way to the first queued line (with the remark's verb).
  The case is kept as written. `null` for any gate that is not `you:`.
- `next_title`: the first queued Drafts line, named from its whole text (its first clause; a one
  or two word label keeps the first clause of its tail), scrubbed as above.

**How a run leaves "Needs me" (0.233.0).** The watcher's pass closes a settled run by itself
(`closed_reason` says which rule), in one scan of the run records:

- its Drafts line is ticked (`item ticked`): a `needs_you`, `interrupted` or `failed` run, never
  an `awaiting_merge` one (since 0.233.0);
- a later run of the same strand item exists (`superseded by <run_id>`), whatever that run's
  status: a `needs_you`, `interrupted` or `failed` run, never an `awaiting_merge` one (nor when
  the later run starts with `again`). A free prompt or a draft started with `strand` and
  `item_id` beside it counts as a run of that item, so a continuation under a new branch slug
  settles the run it continues. Like a second start of the line it is refused while the item
  has a live run, unless it passes `again`, and refused when the line is ticked;
- every report it wrote has moved to `Inbox/archive/` (`report archived`): a `needs_you`,
  `interrupted` or `failed` run, never an `awaiting_merge` one. Filing the "merge needed" report
  does not merge the pull request; only the merge watch or Jeremy settles that run. A round
  that ends without a report (an interrupted round always does; a failed one refused before it
  ran may) adds nothing to check, so the reports of the rounds before it are what count.

Nothing else closes a run: no rule by age, and never a queued, running, paused or reviewing run.
`devjob_close` refuses an `awaiting_merge` run without `force: true`.

**Archiving (0.204.0).** A flag on `run.json`, never a move or a delete: the run's directory, log
and reports stay where they are.

- `archived_at` (RFC 3339) and `archived_reason` on the record, absent until a run is archived and
  after an unarchive; older records read unchanged.
- `POST /jesse/runs/:id/archive` (paired device token) refuses a `queued`, `running` or `paused`
  run with 409 naming its status; a `needs_you` or `interrupted` run is closed first (`closed_reason`
  `archived by Jeremy`), and an `awaiting_merge` one only with `?force=true`. `POST /jesse/runs/:id/unarchive` clears both fields and nothing else. Both
  are idempotent and silent (no push, no turn), and answer the run as `GET /jesse/runs/:id` does.
- `GET /jesse/runs` leaves archived runs out; `?archived=only` serves only them, newest archived
  first; `?archived=all` serves both. `counts` gains `needs_me` (`needs_you`, `interrupted`,
  `failed`), `moving` (`queued`, `running`, `paused`), `finished` (everything else not archived)
  and `archived`, over the whole store in the same scan. A run a reply puts back to work shows in
  the list again while it is moving or waiting, even with `archived_at` still set.
- The watcher pass, after closing settled runs, archives every `reported`, `cancelled` or `closed`
  run not already archived when its Drafts line is ticked (`item ticked`), every report has moved
  to `Inbox/archive/` (`report archived`), or its last status change is more than
  `AUTO_ARCHIVE_AFTER_DAYS` (14) days old (`finished over 14 days ago`). Never a `needs_you`,
  `interrupted` or `failed` run. A run unarchived by hand is left alone until the bridge restarts,
  so an Undo is not taken back by the next pass.

**A second model reviews a run (0.211.0, `src/hostrun/review.rs`; on by default since 0.213.0).**
Every Studio run is checked by a model in the registry before it finishes, unless it says not
to, and the session that did the work judges what that model said.

- **Who reviews.** Resolved when the run is created, in this order: `none` (the string, or
  `["none"]`) means no review; an explicit id or list, from the start's `reviewer` or else the
  draft's `devjob-reviewer:`, is used exactly, in its order; otherwise `[hostrun]
  default_reviewers` applies, which defaults in code to `["codex-write"]` (no config edit needed;
  `default_reviewers = []` turns the default off for the whole bridge). At most 3 reviewers a
  run; a repeated one, `none` beside an id, and both `reviewer` and `reviewers` at once are
  refused.
- **Starting a run.** `devjob_start` with `host: "studio"` and optionally `reviewer` (one model
  id, a list of up to three, or `"none"`; `reviewers` is the list spelling) and `review_focus` (at
  most 4 KiB), `POST /jesse/runs` with the same keys, or a draft whose front matter says
  `devjob-reviewer: <id>`, `devjob-reviewer: [<id>, <id>]` (or a block list, one `- <id>` a
  line) or `devjob-reviewer: none`. A reviewer named explicitly is checked before anything is
  created: a model the registry does not know, one not configured, one marked unhealthy, or one
  whose harness cannot give it a read only posture is refused, naming why. **A default reviewer
  that cannot review does not refuse the run**: it is replaced by a fallback (below), and with
  no fallback that can review it stays the run's reviewer (since 0.240.0; before, the run went on
  unreviewed), so its review fails at review time and the run asks Jeremy (below). The run
  records `reviewers`, `reviewers_source` (`explicit`, `default`, `fallback` or `none`) and any
  `substituted`; `reviewers_skipped` is only on records from before 0.240.0.
- **Every change is reviewed (0.240.0).** A start that would leave a run with no reviewer is
  refused, on the Studio and the cloud, for every repository that is not `local/`: `none`
  (`reviewer "none" is refused for <repo>: every change to a repository with pull requests is
  reviewed. Leave reviewer unset for the default, or name one.`) and a start whose resolution
  leaves no reviewer at all (`no reviewer for <repo>: every change to a repository with pull
  requests is reviewed, and [hostrun] default_reviewers is empty. Name a reviewer, or set
  default_reviewers.`). A `local/` repository may still run with `none`. A run whose author is
  its only reviewer's own model, with no stand in, keeps that reviewer: its review fails (an
  author never reviews its own run), is retried by a fallback, and asks Jeremy if none can.
- **A fallback for a down default (0.231.0).** `[hostrun] fallback_reviewers` is a list of
  registry ids, defaulting in code to `["kimi"]` (`fallback_reviewers = []` means no fallback,
  the behaviour before 0.231.0). A reviewer that came from `default_reviewers` and is unknown or
  unhealthy, when the run is created or when its review is about to run, is replaced by the
  first fallback that can review and is not already on the run: each down default its own,
  never a duplicate, never more than 3. A reviewer the start or the draft named is never
  replaced (refused at the start if down, failed at review time, as before), and `none` is still
  no review. The run's `reviewers_source` becomes `fallback`, `reviewers` (and `reviewer` /
  `reviewer_label`, still plain strings) name the ids actually used, and `substituted` lists
  `{ from, to, reason }` for each; the hand off tells the session, and the final report's first
  line is `REVIEWED BY FALLBACK: <to> (default <from> unavailable: <reason>)` (each one, joined
  with `; `; after `PARTLY REVIEWED:` when that applies). A fallback that is then down or fails
  names the default it stood in for. Selection only: a fallback runs at the same read only
  posture as any reviewer, in the same one cycle with one answering round, and the leak check
  looks for its id and label. `kimi` is the default fallback because a Codex outage does not
  reach it: it reviews through the Claude Code harness against Fireworks' `/v1/messages`, with
  its own key (`JESSE_MODEL_KIMI_AUTH_TOKEN`) and its own health probe, and shares no harness,
  credential, route or probe with `codex-write`. Cloud runs resolve the same way; the cluster
  is still never reviewed.
- **The review and merge paragraph (0.240.0).** `[devjob] workflow_repos` (default eleven
  repositories, `review::DEFAULT_WORKFLOW_REPOS`: the Trovato family, `netgraspd`, `argus`,
  `jesse-app`, `tag1consulting/jesse-pro` and `tag1consulting/jesse`; `[]` turns it off) names the repositories whose prompts end with the standing **Review and merge
  (standing).** paragraph and one line on who merges: on the Studio, always; on the cloud, only
  when the Job may merge at green. A prompt that already carries the paragraph is left alone.
- **The cluster** has no review path: a cluster `devjob_start` never gets the default (no
  refusal, no review), `reviewer: "none"` changes nothing there, and a reviewer by name (and
  `review_focus`) is refused as before.
- **The rounds.** Every round before the hand off is served one sentence, once (GitHub: `Get CI
  green on the head commit of any pull request you open, and leave it open as a draft: do not
  merge it and do not mark it ready, whatever the paragraph above says. Then write your report as
  usual: a further round will follow before you finish.`; local: commit on the branch, do not
  merge into `main` yet). The review starts at the end of the first round that left work (commits
  beyond the base), whether it ended `reported`, `needs_you` or `awaiting_merge` (0.240.0; before,
  only `reported`, so a run that asked a question with its work done was never reviewed). A
  `reported` or `awaiting_merge` round's report is kept in the run directory but not written to
  the Inbox and pushes nothing; the run goes to `reviewing`. A `needs_you` round is reported and
  pushed at once, and its review runs in the background. **No merge before the review is
  answered:** a reply that comes before the hand off is held in `pending_reply` (the reply's
  `delivery`, from the tool and from `POST /jesse/runs/:id/reply`, says so) and goes in one round with the findings, the reply first; a reply after
  the findings landed goes at once with them. On the cloud a held further round runs as
  `REVIEW=continue-hold`, which clears `AUTO_MERGE`, so no Job merges before the answer. The review runs, its note is written,
  and the run's next round (same session, as a reply would) is the fixed hand off: verify each
  finding, accept, reject or partial, fix only what holds with a regression test, rerun the
  verification, push, then finish (mark ready, and merge only if the original prompt said to;
  local: merge into `main`). That answering round's report is the one Inbox report and the one
  push, with a link to the review note. Exactly one review cycle per reviewed run: later rounds are
  not reviewed again.
- **Several reviewers, one cycle.** With more than one reviewer the cycle's range (base, head and
  diff) is read once, then every review runs at once on it, each in its own detached read only
  worktree at that head (`review-<n>`), each with the same prompt,
  schema, retry and timeout, and each writes its own note. Their reviews are tagged `A`, `B`, `C`
  and every finding id is shown with its tag (`A.F1`, `B.F1`) in the notes, the hand off and the
  verdict table, so ids are unique across the hand off. Once every review has answered or failed
  the run gets **one** hand off carrying every finding, one block per reviewer (`## Block A:
  Codex (codex-write)`; the reviewers are named in the hand off only), and exactly one answering
  round, never one per reviewer. If every review failed the run asks Jeremy as below; if some
  failed, the rest are handed off and the final report's first line is `PARTLY REVIEWED: <id>:
  <reason>` (each failed one, joined with `; `).
- **When the review cannot run** (the reviewer down, a timeout, the hang catcher, an answer that
  fails the schema twice, a reviewer that changed its worktree), a failed start review is retried
  once by the first `fallback_reviewers` entry that can review and is not on the cycle; the hand
  off names it as `<to> (<from> failed: <reason>)`. If the retry fails too, or there is none, the
  run is never handed off unreviewed (0.240.0; before, it was, with `UNREVIEWED:`): it goes
  `needs_you`, nothing is queued and nothing merges, and its report (and push `Run <id> needs
  you`) opens `NEEDS YOU: the review of this run could not run (<reason>). Nothing was merged.
  Reply to run the review again.` A reply runs the review again and goes with its findings. The
  bridge writes `PARTLY REVIEWED:` from its own record, and a `REVIEW LEAK:` line goes right
  after it, never above it. `UNREVIEWED:` is still written for a run recorded before 0.240.0.
- **The hang catcher (0.240.0).** Each review call is bounded by `review_timeout_minutes` (below),
  and each review as a whole by 30 minutes from when it was asked for (its `requested_at`, so a
  restart does not reset it; reading the range counts): a review with no answer by then is ended, its
  `review-<n>` worktree removed, the log says `jesse-bridge: hostrun <run_id> REVIEW <n> TIMED OUT
  after 30 minutes`, and it fails with `no review after 30 minutes (hang catcher)`, then is
  retried as above.
- **After the fact.** `devjob_review { run_id, reviewer?, focus?, auto_reply? }` or `POST
  /jesse/runs/:id/review` (paired device token) reviews a finished Studio run's commits;
  `reviewer` is one id or a list of up to three (`reviewers` on the tool), which run as one cycle
  with one hand off. With no reviewer named (since 0.231.0) `default_reviewers` apply, each down
  one replaced by its fallback exactly as at a start, so re-reviewing an unreviewed run while
  Codex is down gets Kimi; with no default, or a down default and no fallback, it is refused
  naming why. Refused
  with the reason for a run that is not a Studio run, one queued or running, one with no commits
  beyond its base, an unknown or unhealthy reviewer, and while another review of that run is
  running or waiting. `auto_reply` (default true) hands off at once; false writes the note,
  pushes `Run <id> reviewed`, and waits for `devjob_review_reply { run_id }`, which sends the
  same fixed reply.
- **How the reviewer runs.** Through its own harness (`claude-code`, `codex` and `antigravity` at
  `read`, with no MCP servers; `direct` at `basic`, with no tools), with no session, no write lock and no secret
  beyond its own model's key, in a detached worktree of the run's head under the run directory
  (`review-<n>`). The run's own worktree is never touched. It is given the diff from the merge
  base with `main` to the head (cut at 192 KiB), the prompt's task section and the focus, and
  checks the diff from eight angles (`correctness`, `performance`, `security`, `kiss`,
  `maintainability`, `scope`, `tests`, `docs`). It answers one JSON object: findings `F1…`,
  each with an angle, severity `bug`, `risk` or `nit`, file, line, claim, evidence and what
  would prove it wrong; `angles`, an object with exactly the eight keys, each one sentence
  (not blank, not a placeholder) on what it checked, naming the finding ids or saying it found
  nothing; and a summary. An invalid answer is retried once; each raw answer is kept as
  `review-<n>-answer-<k>.txt`. If its worktree is not clean at the head afterwards, the review
  is void. `[hostrun] review_timeout_minutes` (default 30) bounds each reviewer call; the hang
  catcher bounds the whole review.
- **The note** is `Inbox/<date>-run-<run_id>-review-<n>.md`, front matter `run`, `review`,
  `reviewer`, `reviewer-label`, `repo`, `branch`, `head`, `base`, `findings`, then the summary,
  the findings and `## Angles checked`, one line per angle. The hand off carries the findings
  only.
  It moves to `Inbox/archive/` when the answering round's report is written, or when its run is
  closed or archived with the review never handed off. It is not a round report: a run's
  `report archived` close and archive look at its round reports only.
- **The leak check.** After the answering round the bridge reads the round's commit messages, the
  pull request's title and body and the diff's added lines for every reviewer's id and label
  (the ones whose review failed too),
  every finding id (as given, `F1`, and as shown, `A.F1`) and the words `reviewer`, `code
  review` and `review finding`. A hit puts a
  `REVIEW LEAK: …` line at the top of that Inbox report; it blocks nothing.
- **In the JSON.** Every run carries `reviewers` (the ids, in order; `[]` when none) and
  `reviewers_source` (`explicit`, `default` or `none`; a record from before 0.213.0 serves what it
  must have been). A reviewed run carries `reviewer` (the first reviewer's id) and
  `reviewer_label` (every label joined with ` + `, `Codex + GLM 5`), as strings exactly as
  before, `review_focus`, status
  `reviewing` while its review runs (counted as `moving`), and `reviews[]`: `n`, `reviewer`,
  `reviewer_label`, `origin` (`start` or `request`), `status` (`running`, `ready`, `handed_off`,
  `answered`, `failed`, `dropped`), `head`, `base`, `path` (where the note is now), `findings`
  (a count), `error`, `answer_round`, `requested_at`, `finished_at`, `leaks`, and since 0.240.0
  `retry_of` / `retried_by` (the review a fallback retried, and the retry) and `no_retry` (why a
  failed review could not be retried). A run with no review serves no `reviews` key. A reply held
  for the review is `pending_reply` until its round is queued.

### Alertmanager alerts start Studio runs (`[alerts]`, 0.261.0)

`POST /alerts/alertmanager` takes Alertmanager's webhook (JSON, version 4) and starts one Studio
fix run for each new firing alert (`src/alerts.rs`). It answers `200 {"accepted": <n>}` at once
and does the work after answering. Off by default: with no `[alerts]` table, with `enabled` not
true, or with no `token_file`, the route answers `404` and nothing else changes.

- **Auth**: `Authorization: Bearer <token>`, the token read once at startup from `token_file`
  (one line, mode `0600`, owned by the bridge's user; anything else stops the bridge at startup,
  as `[house]` does, and so does a file that holds the app's `JESSE_TOKEN`). The app's token is
  refused here. The token is never logged and never reaches a prompt, the ledger or a report. A
  body over 1 MiB is refused with `413`.
- **The run**: the same launcher `devjob_start` with `host: "studio"` uses, as a free prompt with
  no strand, on `repo`, `branch_slug` `alert-<alertname in kebab case>-<8 hex of the key>`,
  priority `high` for `critical` and `normal` otherwise, `origin` `alert` (the slug is at most
  50 characters, so every further run id of a key stays a valid one). The prompt is
  rendered from `src/alerts/run-prompt.md` with the alert's labels, annotations (summary,
  description, runbook), status, start and end, generator URL, and the cluster that sent it (its
  `cluster` label, else the host of Alertmanager's `externalURL`). Its report starts with
  `FIXED`, `FIX PR <url>`, `NO ACTION NEEDED` or `NEEDS YOU:`. Every value from the webhook is
  put on one line and cut at 2,000 characters (300, with at most 40 labels and annotations
  listed, when the prompt would otherwise pass the launcher's 64 KiB), and the prompt treats it
  as evidence: a command it suggests is run only when it only reads. The Inbox report and the push
  (`Run s-alert-<alertname>-<hash> <outcome>`) are the launcher's own. `[hostrun]` must be on
  unless `dry_run` is set.
- **Dedup**: the key is the alertname plus the `instance`, `name`, `namespace`, `pod` and
  `cluster` labels that are present. A key gets no run while its last run is live (queued,
  running, waiting on Jeremy, paused, being reviewed), none within `cooldown_minutes` of its last,
  and a repeat notification of a firing already handled (same `startsAt`) is not a new firing. A
  key that fired 3 or more times in 7 days gets a run marked `recurring`, which may start inside
  the cooldown, once a day at most.
- **Cap**: past `max_runs_per_day` runs in a UTC day, an alert is recorded and not started, and
  one push a day (`Alert runs capped`) says so. A capped firing is looked at again on its next
  notification.
- **Resolved** alerts never start a run. When the key's run is still queued and the resolution
  is of the firing that run was started for (or a later one), the resolution time is appended to
  its prompt, once per run; a run that started is never cancelled.
- **Ledger**: `<state dir>/alert-ledger.json` (`alert-ledger-dry-run.json` with `dry_run`, so
  simulated runs never hold back real ones), so a restart resets nothing. A start is recorded
  and saved before it is made: a ledger that cannot be read or written starts nothing. One that
  cannot be parsed is kept beside it as `alert-ledger.json.corrupt-<ms>` and an empty one is
  used. A key not seen for 30 days is dropped unless its cooldown is still running or its last
  run is live; a firing that never ends keeps its identity, so its resends stay repeats.

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `false` | Turns the route on (with `token_file`). |
| `token_file` | none | The bearer token's file. None: the route answers 404. |
| `cooldown_minutes` | `360` | No new run for a key within this long of its last. |
| `max_runs_per_day` | `12` | Alert runs per UTC day; past it, recorded and one push. |
| `min_severity` | `warning` | `warning` or `critical`. `info` and `none` never start a run; no `severity` label reads as `warning`. |
| `repo` | `jeremyandrews/k3s` | The run's repository, where a configuration fix goes as a pull request. |
| `ignore` | `[]` | Alert names that never start a run. |
| `dry_run` | `false` | Write each prompt to `<state dir>/alert-dry-runs/<slug>.md` instead of starting a run, with a ledger of its own. |

```bash
curl -s -X POST http://127.0.0.1:8765/alerts/alertmanager \
  -H "Authorization: Bearer $(cat ~/.jesse-bridge/alert-token)" \
  -H "Content-Type: application/json" \
  --data @bridge/tests/fixtures/alerts/seedbox-firing.json
# → {"accepted":1}
```

### How `claude` is run

The bridge runs the turn as:

```
claude -p <prompt> --output-format stream-json --verbose --include-partial-messages …
```

Verified facts about that output (run it yourself to confirm — it's `claude`'s
format, not ours):

- `--verbose` is **required**: `claude` errors with *"When using --print,
  --output-format=stream-json requires --verbose"* otherwise.
- Output is **NDJSON** — one JSON object per line. The bridge reads stdout **line
  by line** (`BufReader::lines`) as tokens arrive, rather than buffering the whole
  run with `wait_with_output()`.
- The lines the bridge cares about (everything else is ignored — `system`/init,
  `rate_limit_event`, message-envelope events, thinking/signature deltas, tool
  input deltas):
  - **Text delta** (the visible answer, token-level under
    `--include-partial-messages`):
    `{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"…"}}}`
    Thinking streams as `thinking_delta`/`signature_delta` and is deliberately
    **excluded** — only `text_delta` inside a `text` block is the answer.
  - **Tool use** (drives the activity hint):
    `{"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use","name":"Read",…}}}`
  - **Terminal result** (the one line that decides the turn):
    `{"type":"result","is_error":false,"result":"…","session_id":"…"}` —
    `is_error` / `api_error_status` carry transient (5xx/429/529 → retry) vs fatal
    failures. This feeds the **same** `Ok`/`Retryable`/`Fatal` classification the
    buffered path always used (`classify_result_value`), so retry/timeout/
    3-attempt behavior is preserved. The classified `result` text is the
    **authoritative** answer **when it's non-empty**; when it isn't, the bridge
    falls back to the streamed text rather than delivering nothing (see
    [Captured result schema](#captured-result-schema-and-the-empty-reply-fix)).

`parse_stream_line` maps one NDJSON line to an internal `StreamEvent`
(`TextDelta` / `ToolActivity` / `Done` / `Ignore`) and is pure, so it's unit-tested
against captured fixtures.

> **Completion is driven by the `result` line, not stdout EOF.** The read loop
> **stops the instant it parses the terminal `result` line** rather than reading
> stdout to EOF. The stream-json contract emits exactly one terminal `result`
> line and it is the last meaningful line, so "the last result line wins" still
> holds. This matters because stdout EOF only arrives once `claude` **and every
> grandchild that inherited its stdout fd** (the MCP servers it launches — QMD,
> Home Assistant, …) close the pipe; a single lingering subprocess would
> otherwise keep the read blocked until the per-attempt timeout, pinning the job
> as Running (and the phone's spinner unresolved) long after the answer already
> arrived. Reaping the child and draining stderr afterward are **bounded
> cleanup** (a few-second `REAP_TIMEOUT` plus an explicit `start_kill`), so a
> child or grandchild that won't exit can never delay or block delivery — the
> answer is already authoritative once the `result` line is parsed. The
> no-`result` fallback (clean EOF with accumulated streamed text) is unchanged:
> it's reached only when stdout ends without a `Done` ever appearing.

### Captured result schema and the empty-reply fix

The verified shapes below were **captured from real `claude --output-format
stream-json --verbose --include-partial-messages` runs in the vault** (2026-06-27,
`claude` 2.1.195). They are committed as fixtures under
[`tests/fixtures/stream/`](tests/fixtures/stream/) and replayed by the
`real_*`/`*_falls_back_*`/`*_stays_fatal` tests through the **real**
`parse_stream_line` + `resolve_stream_outcome` — the exact path
`run_claude_streaming` takes — so this can't silently regress.

A healthy terminal `result` line carries the full answer plus a session id:

```json
{"type":"result","subtype":"success","is_error":false,"api_error_status":null,
 "result":"This vault is …","session_id":"0a61d246-…","stop_reason":"end_turn"}
```

**`--include-partial-messages` does NOT empty `result`.** Verified by running the
same prompt with and without the flag: both terminal lines carry the full answer
(693 vs 838 chars); the flag only *adds* the token-level `text_delta` events
(10 vs 0). So the flag is kept — it's what gives live tokens, at no cost to the
authoritative `result`. (Decision: keep the flag **and** the accumulated-text
fallback; do not drop the flag.)

The failing shapes — what produced the **empty / lost reply** the user saw:

| Shape | `result` line | Streamed text? | Old behavior | New behavior |
|---|---|---|---|---|
| Empty-result success | `subtype:"success", is_error:false, result:""` | yes | `Ok{result:""}` → **empty bubble** | `Ok` with the streamed text (keeps `session_id`) |
| No result line at all | *(absent — clean exit after streaming)* | yes | unconditional **`Fatal`** → answer discarded | `Ok` with the streamed text |
| Genuine failure | *(absent)* | no | `Fatal` over stderr | **unchanged** — `Fatal` over stderr (never a blank `Ok`) |
| Error envelope, e.g. `error_max_turns` | `is_error:true, result:null` | yes (mid-turn narration) | `Fatal` | **unchanged** — stays `Fatal`; narration is not the answer |

The `error_max_turns` row is a real capture (`{"subtype":"error_max_turns",
"is_error":true,"result":null}` after the model streamed *"I have CLAUDE.md already
in context… but let me read both files…"*). It is deliberately **left as a
failure**: an error envelope must surface, and mid-turn narration must not
masquerade as a finished answer. The fallback only rescues turns that *succeeded*
(or exited cleanly with no envelope) yet carried no authoritative `result` text.

**Root cause.** The streaming path treated the terminal `result` line's `result`
field as the *only* source of the answer: an empty-but-`success` `result` was
returned verbatim as `Ok{result:""}` (an empty reply bubble), and a *missing*
`result` line was turned into an unconditional `Fatal` — in both cases **discarding
the answer the bridge had already accumulated token-by-token from the stream**. The
visible reply existed the whole time, in `JobStore`'s `StreamHandle`; it was just
never consulted at the decision point.

**Fix.** `resolve_stream_outcome(terminal, streamed, stderr)` is the single place
that decides a streamed turn's outcome. It prefers the authoritative `result`, but
when that text is empty/missing it falls back to `jobs.stream_snapshot(job_id)` (the
accumulated stream text) before ever returning empty. `Retryable` (5xx/429/529) and
real error envelopes (`is_error:true`) are untouched — they still retry / surface.
The one genuinely empty case (no `result` line **and** no streamed text) is a
`Fatal` carrying the stderr cause, **never** a silent `Ok{result:""}`. Verified
end-to-end against a running bridge (stub `claude` emitting each shape), not just in
unit tests.

### `GET /jesse/stream/:job_id`

Server-Sent Events for one turn. Same bearer auth as `/jesse`. Open it with the
`job_id` from `POST /jesse`.

```bash
curl -N http://127.0.0.1:8765/jesse/stream/<job_id> \
  -H "Authorization: Bearer $JESSE_TOKEN"
```

Frames are `event:`/`data:` pairs; each `data:` is a one-line JSON object:

| `event:` | `data:` | Meaning |
|---|---|---|
| `reset` | `{"text":"…"}`, plus `"narration":"…","answer":"…"` once something was narrated | **Replace** the shown text with this. Sent first (replay of text-so-far) and to re-sync after a lag. `text` is always the whole buffer; `narration` and `answer` split it at the last tool call. |
| `delta` | `{"text":"…"}` | **Append** this chunk. |
| `activity` | `{"name":"Read"}` | Coarse tool-use hint ("reading the vault…"). Also the narration boundary: the text streamed since the previous tool call was narration. |
| `narration` | `{"text":"…"}` | One whole block of narration a harness reports on its own channel (Codex commentary). Never part of the answer. |
| `done` | `{"response":"…","session_id":"…","narration":"…"}` | Terminal: final authoritative answer + session id, and the narration apart from it (`null` when none). |
| `error` | `{"error":"…"}` | Terminal: the turn failed. |
| `cancelled` | `{}` | Terminal: the turn was cancelled (`POST /jesse/cancel`). Surfaced cleanly, not as an error. |

- On subscribe to a **running** job: the accumulated text-so-far is replayed as a
  `reset` (so a phone that opens the stream a beat late, or reconnects after a
  blip, doesn't lose the beginning), then live frames follow.
- If the job is **already terminal** when the stream opens, the matching terminal
  frame is emitted immediately and the stream closes — including replaying full
  text + `done` for a finished turn, and `cancelled` for a cancelled one.
- Unknown / expired id → **404**.

`GET /jesse/result/:job_id` is untouched and remains the **poll fallback**.

### Narration apart from the answer

A turn streams everything the model says, including what it says on its way to a
tool call ("Let me check the vault."). That text is **narration**: the reply carries
it apart from the answer, in `narration` on the `done` frame and the poll result
(persisted with the job), so the app can fold it away. `response` is the answer, the
same text every client has always shown, so an older app is unaffected.

The boundary is the one each harness reports, never the wording:

- **claude-code**: text a `tool_use` block start closed is narration; `result` (the
  last assistant message) is the answer. Hydration uses the transcript's own record
  of the same boundary: an assistant line whose message `stop_reason` is `tool_use`
  hydrates with `"narration": true`.
- **direct**: the agent loop's answer is its last call's text; every earlier call's
  text (each followed by a tool call) is narration.
- **codex**: the `commentary` phase. Its deltas are still held back; each completed
  commentary item goes out once as a `narration` frame.

When the answer IS the whole streamed text (the empty-`result` fallback), the
narration is already inside it and `narration` is `null`, so nothing shows twice.

### Design (broadcast + accumulate)

Each running job gets an in-memory `StreamHandle` on the `JobStore` — a
`tokio::sync::broadcast` sender plus the **text accumulated so far** and the last
activity hint. It mirrors the per-job `aborts` map from the cancel work, with the
same lock discipline: the `streams`, `jobs`, and `aborts` mutexes are **never held
simultaneously**. The accumulated buffer is **in-memory only** (for replay to a
late/reconnecting subscriber) and is **never persisted** — only the terminal
result persists, via `complete`. The handle is created when the turn is
registered and removed on the terminal transition.

Terminal frames are **write-once**, mirroring the job state: whichever of the
turn task (`done`/`error`) and `cancel` (`cancelled`) reaches `stream_finish`
first wins; the other no-ops. So a turn finishing in the same instant it's
cancelled can't emit a `done` over a `cancelled` (or vice-versa) — the frame and
the stored result always agree.

The SSE response body is a small `Stream` over a `tokio::sync::mpsc` receiver fed
by a per-subscriber forwarder task (only `futures_core::Stream` is named — already
in the dependency graph via axum, so no new compiled code). If a subscriber lags
the broadcast backlog, the forwarder re-sends the full accumulated text as a
`reset` rather than dropping deltas, so correctness never depends on the channel
capacity.

### When does the phone stream vs. poll?

`POST /jesse` always returns `202 {job_id, status:"running"}` immediately (it
never holds the connection). The phone then **streams** (`GET
/jesse/stream/{job_id}`) to render the reply live **and polls** (`GET
/jesse/result/{job_id}`) concurrently for the authoritative completion. The
`reset` frame replays anything produced before the phone subscribed, so nothing
is lost even though streaming starts a beat after the turn does. There is no
inline-reply fast path: every turn — fast or slow — is fetched by id.

## Voice requests

The `/jesse` body accepts an optional `"voice": true` flag. When set, the prompt
asks Jesse to end its reply with a final `SPOKEN: <one or two sentences>` line in
plain prose. The iOS app reads that line aloud (on-device TTS) and displays the
full answer with the `SPOKEN:` line stripped. Omitted/`false` → no change.

```bash
curl -s http://127.0.0.1:8765/jesse \
  -H "Authorization: Bearer $JESSE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"mode":"ask","text":"What is on Today.md?","voice":true}'
# → response ends with a line beginning "SPOKEN: "
```

## Custom prompt wrappers

Every turn wraps your text in a built-in **Ask** or **Tell** instruction before
Jesse sees it (the `mode` selects which). Two additive, **stateless** affordances
let the app customize that wrapper without the bridge holding any per-user state:

**`GET /jesse/prompts`** — returns the current built-in wrappers (the exact const
strings `build_prompt` applies for a fresh turn, so the app's "default" matches
what the bridge would use) plus the two fixed safety floors. Same bearer auth as
`/jesse`.

```bash
curl -s http://127.0.0.1:8765/jesse/prompts \
  -H "Authorization: Bearer $JESSE_TOKEN"
# → { "ask": "<default ask wrapper>", "tell": "<default tell wrapper>",
#     "ask_floor": "<fixed ask safety floor>", "tell_floor": "<fixed tell floor>" }
```

**`POST /jesse` with optional `"instructions"` and `"floor_override"` fields** —
when present and non-empty, `instructions` replaces the **active mode's editable
wrapper** for that one request, and `floor_override` replaces the wording of the
**always-prepended safety floor**; when either is absent or blank, the built-in
const is used exactly as before (so omitting both reproduces today's behavior
byte-for-byte). The bridge still appends its own voice/phone-format suffix
regardless of the overrides, so it always owns output formatting.

```bash
curl -s http://127.0.0.1:8765/jesse \
  -H "Authorization: Bearer $JESSE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"mode":"ask","text":"What is on Today.md?","instructions":"Answer in one line. Question: "}'
```

**The safety floor is always prepended.** Each mode has a floor (`ask_floor` /
`tell_floor`) that `build_prompt` **always prepends** to every turn — fresh and
followup, voice and non-voice, with or without overrides. The Ask floor carries
the standing CLAUDE.md invariant ("Ask" forbids *action* he didn't request, never
*writing* a durable fact); the Tell floor carries the universal record-facts
invariant. `floor_override` only changes the floor's **wording**; a blank/absent
value falls back to the built-in const, so there is no way to send a turn with no
floor at all. The wrapper override customizes only the framing **between** the
floor and the user's text.

The design is deliberately stateless: the bridge never stores a custom wrapper or
floor. The app persists the user's edits and sends `instructions`/`floor_override`
only when a slot is actually customized; an empty field always means "use the
bridge default" and the field is omitted. In the app the floor is **unlockable** —
locked by default, editable only behind an explicit "not recommended" gate — so no
one reweakens it by accident.

## The diet day

**The diet day of an entry is the calendar date, in the effective timezone, of the moment
it was eaten MINUS FOUR HOURS.** A 00:30 snack belongs to the day that just ended; a 04:00
coffee starts the new one. One function decides it — `dietlog::diet_day_of` — and every
date on the diet path is derived through it.

It replaces two things that were never the same question. "Today" used to mean the host's
calendar date, read at append time from `date +%F`:

- **Midnight was the boundary.** Three nights running, a food log after midnight rolled
  `vault/diet-today.js` to the new day and blanked the evening that had just been logged:
  the CSV row was correct and the cache was rebuilt for the wrong day. Four in the morning
  is where the boundary belongs, because nobody is eating there.
- **The host's zone was the zone.** With the host in `Europe/Rome` and the owner in
  `Europe/London`, a London clock and a Rome clock disagree about which day it is for one
  hour in every twenty-four — and at the 04:00 boundary that hour is decisive. The zone is
  now the *effective* one (`profile::effective_tz`: the request's `client_tz`, then the away
  profile, then the process zone), so the day follows the person eating.

### `sent_at` — when the phone says it sent the turn

`POST /jesse` takes an optional **`sent_at`**, RFC3339 with an offset
(`"2026-09-03T13:10:00+01:00"`). Absent — every app build before it learns to send one, and
every non-app caller — the bridge uses its own clock, which is byte-for-byte the previous
behaviour. It matters for one thing: an entry the message gave no time for is dated from
when it was *sent*, not from when a queued, retried or slowly-delivered turn happened to
reach the pipeline.

```bash
curl -s http://127.0.0.1:8765/jesse \
  -H "Authorization: Bearer $JESSE_TOKEN" -H "Content-Type: application/json" \
  -d '{"mode":"tell","text":"a bowl of pasta",
       "client_tz":"Europe/London","sent_at":"2026-09-03T23:20:00+01:00"}'
```

### `eaten_at` — the instant, and the one field the row is derived from

Each extracted entry (food, exercise, weigh-in) carries an optional **`eaten_at`**, RFC3339
with an offset. The extract child fills it **only** from something the message actually
said — an explicit clock time ("at 1pm") or a relative phrase ("this morning", "last
night") — resolved against a `NOW: <sent_at>` line the pipeline prepends to the prompt.
The child has no clock of its own and must never invent one.

A leading stamp of the form `(eaten at 2026-09-03T13:10:00+01:00)` in the utterance is
**authoritative**: the prompt tells the child to copy it verbatim, and trusted Rust reads it
independently. Resolution order, in `dietlog::resolve_eaten_at`:

1. the entry's own `eaten_at`;
2. its legacy `time` (`HH:MM`), read as the most recent occurrence of that wall clock in the
   effective zone at or before the reference — so "at 11pm" said at 00:20 is last night;
3. the reference itself: the stamp when the utterance carried one, else `sent_at`, else now.

The old `time` key stays accepted, and once `eaten_at` is resolved `time` is **derived** from
it rather than preserved, so a row's cells cannot disagree with each other. The verify child
sees `eaten_at` in the candidate JSON and judges it like any other field — an instant that
contradicts the message is a rejection, because it misfiles the whole row.

### The `TZ` column

All three logs gained a **`TZ`** column, **last** in the header:

| File | Header |
|---|---|
| `food-log.csv` | …`,Time,Meal_Type,`*(nutrients)*`,TZ` |
| `exercise-log.csv` | …`,Notes,Start_Time,TZ` |
| `weight-log.csv` | `Date,Weight_lbs,Weight_kg,Phase,BodyFat_pct,MuscleMass_lbs,Notes,TZ` |

A row's `Date` is its diet day, its `Time` is the wall clock a person in `TZ` read, and `TZ`
is that zone's IANA name (or a `±HH:MM` offset for a fixed-offset zone). The three together
recover the instant, which is what makes a row repairable. **A blank cell is not a defect:**
it means "written before the column existed", and `dietlog::parse_row_zone` reads it as the
process zone — which is in fact the zone those rows were written in.

Every reader addresses columns by NAME (`csv` crate, `flexible(true)`), so the old and new
headers both parse and a short row is not an error. The **writer** migrates: before
appending, `append_rows_atomic` checks each log's header against its canonical form
(`dietlog::canonical_header`) and rewrites it if it differs — logging what it found, never
touching a row, and preserving the file's own line terminator, so a CRLF file stays CRLF.
That last point matters: `food-log.csv` is CRLF *throughout*, which is RFC 4180's own line
ending and not a defect; what the check catches is a carriage return left inside the header
TEXT, a renamed column, or a header written before `TZ` existed. The repair rides inside the
same rollback snapshot as the rows, so a hook failure restores both.

### The script contract

`run_diet_hooks(vault, diet_day, roll_to)` runs the three pinned scripts and now NAMES the
day:

```
node vault/generate-diet-today.js  --day <diet day> [--roll-to <date>]
node vault/validate-diet-today.js  --day <diet day>
node vault/verify-diet-consistency.js --day <diet day>
```

- **`--day` is required on the generator**, which exits `2` on a bare call. That is
  deliberate: a caller on the old contract must fail loudly rather than silently rebuild
  whatever day the host thinks it is.
- `--day` rewrites `vault/diet-today.js` **only** when it names the day that file already
  holds. Any other day rebuilds that day's archive under `diet-logs/days/<day>.js` and
  leaves `diet-today.js` **byte-identical** — which is what lets a post-midnight or
  late-replayed row land on the day it belongs to without disturbing the day in progress.
- **`--roll-to` is the only thing that moves the day, and the bridge never sends it.**
  Rolling belongs to the `health-new-day` skill's audit-and-roll step, which goes through a
  Tell turn; `run_diet_hooks` takes the parameter so the rule is in the signature rather than
  in a comment.

`vault/repair-diet-days.js --from <date> --to <date> [--dry-run]` re-derives a range's days
under the same rule and rebuilds their caches. It uses `TZ` to tell the conventions apart: a
row with a blank `TZ` was written under the old host-calendar rule and is a candidate, a row
that names its zone is left alone — which also makes it safe to run twice.

## Diet snapshot (`GET /jesse/diet`)

**`GET /jesse/diet`** — reads the vault's generated diet data files and returns one
normalized JSON snapshot for the app's **Health** tab. Same bearer auth as
`/jesse`. The vault agent regenerates these files (`diet-today.js` on every
food/exercise/weigh-in log; the rest each morning and on weigh-ins) — the bridge
only reads them; it never writes here. (The one diet-logs file the bridge writes is the
vitals ledger below, on the phone's behalf.)

```bash
curl -s http://127.0.0.1:8765/jesse/diet \
  -H "Authorization: Bearer $JESSE_TOKEN"
```

Files read, all under `$JESSE_VAULT`:

| Path | Section | Required? |
|---|---|---|
| `todo-list/diet-today.js` | `today` | **required** (its absence is the only 503) |
| `todo-list/diet-progress.js` | `progress` | expected |
| `todo-list/diet-coach-notes.js` | `coach` | expected |
| `todo-list/proposed-diet-today.js` | `proposed` | optional (frequently absent) |
| `diet-logs/weight-log.csv` | `weightSeries` | expected |
| `diet-logs/vitals-log.csv` | `vitalsSeries` | optional (missing until the phone first syncs; served as `[]`, not an error) |

The three `.js` files (and the optional one) are **data-only JS literals** — zero
or more leading `//` comment lines, then one `window.<NAME> = <object-or-array>;`
statement. They are JS, not strict JSON: unquoted keys, single/double quotes,
trailing commas, and embedded HTML/entities inside strings (coach notes carry
`<strong>` and `&mdash;`). The bridge strips the comment lines and the
`window.X =` / `;` wrapper and parses the literal with the `json5` crate — no
hand-rolled JS parser and no quote-rewriting. `weight-log.csv` is RFC 4180 (header
`Date,Weight_lbs,Weight_kg,Phase,BodyFat_pct,MuscleMass_lbs,Notes`, with quoted
commas in the Notes field) and is parsed with the `csv` crate, never `split(',')`.

**Per-section isolation** (a mirror of the browser dashboard's per-section
try/catch): a file that is missing or fails to parse becomes `null` and appends a
short human-readable string to the `errors` array — it does **not** fail the
endpoint. The endpoint returns:

- **`200`** whenever `diet-today.js` parsed (other sections independently `null`).
- **`503`** (with a JSON error body) only when `diet-today.js` itself is
  missing/unparseable — the screen is pointless without it.

An absent `proposed-diet-today.js`, or one whose `ideas` list is empty, normalizes
to `proposed: null` and is **not** recorded as an error.

Response shape (all keys camelCase; unknown generator fields pass through):

The snapshot's default day, and any `date=` it is given, are **diet days**: at 02:00 the
default is yesterday, because the meal still being digested belongs to the evening it was
eaten. The response carries `dietDay` (the diet day it is right now, where the caller is
standing) and `tz` (the effective zone it was resolved in). `asOf` is unchanged — it is an
*instant*, not a day, and at 02:00 the two deliberately name different dates.

```jsonc
{
  "asOf": "2026-07-09T13:20:00Z",       // RFC3339 server time (an INSTANT)
  "dietDay": "2026-07-09",              // the diet day now, in `tz`
  "tz": "Europe/Rome",                  // the effective zone it was resolved in
  "todayMtime": "2026-07-09T06:12:41Z", // RFC3339 mtime of diet-today.js
  "today": { /* normalized DIET_TODAY */ },
  "proposed": { /* PROPOSED_DIET */ } | null,
  "progress": { /* DIET_PROGRESS, passed through */ } | null,
  "coach": { /* DIET_COACH, passed through */ } | null,
  "weightSeries": [
    { "date": "2026-07-08", "lbs": 197.4, "kg": 89.5, "phase": "Phase 2",
      "bf": 18.1, "leanLbs": 150.2, "notes": "steady" }
    // chronological (file order); MuscleMass_lbs → leanLbs; blank cells → null
  ] | null,
  "errors": ["progress: json5 parse error at …"]
}
```

### Daily vitals ledger (`POST /jesse/diet/vitals`)

The phone upserts whole days of what Apple Health measured into
`$JESSE_VAULT/diet-logs/vitals-log.csv`, which `GET /jesse/diet` then serves as
`vitalsSeries` (the last 120 dates, ascending, each object carrying `date` and only the
metrics that day knows).

```bash
curl -s -X POST http://127.0.0.1:8765/jesse/diet/vitals \
  -H "Authorization: Bearer $JESSE_TOKEN" -H "Content-Type: application/json" \
  -d '{"days":[{"date":"2026-07-08","sleepMin":431,"deepMin":64,"restingHr":55,"hrv":94}]}'
```

Keys: `sleepMin`, `deepMin`, `remMin`, `awakeMin`, `restingHr`, `hrv` (SDNN, ms),
`steps`, `activeKcal`, `respRate`, `wristTempC`; all optional, an absent one is an empty
cell. A date already in the file is **replaced in place**; a new one is appended. Refused
with `400` and nothing written: a malformed date, a value outside its plausible range, the
same date twice, more than 400 days, or a day with no metric at all (the usual source of
one is a failed HealthKit read, and writing it would blank a measured night). A file whose
header is not the ledger's is never rewritten (`500`). Writes are atomic and serialized
in-process. The diet CSVs are never touched.

### Workout detail ledger (`workout_records` on `POST /jesse`, and `POST /jesse/diet/workouts`)

The phone sends each workout its health block describes as a structured record
(`workout_records`, a JSON array beside `health_context`; data, never prompt text). Before
the model runs, the bridge upserts them into `$JESSE_VAULT/diet-logs/workout-detail.csv`
(one row per workout, keyed by `Workout_UUID`, one column per figure; header
`WORKOUT_DETAIL_HEADER` in `src/workoutdetail.rs`) and `workout-splits.csv`
(`Workout_UUID,Kind,Index,Distance_m,Duration_s`). `Date` is the diet day (the start in
the record's zone minus four hours) and joins to `exercise-log.csv` with `Start_Time`. A
known workout's row is rewritten only when a figure changed, and a blank never erases a
value; a request that changes nothing leaves both files byte-identical. A malformed or
oversized `workout_records` is logged and ignored; the turn runs.

The backfill posts the same records in pages of at most 50, starting no model turn:

```bash
curl -s -X POST http://127.0.0.1:8765/jesse/diet/workouts \
  -H "Authorization: Bearer $JESSE_TOKEN" -H "Content-Type: application/json" \
  -d '{"records":[{"schema_version":1,"workout_uuid":"6F1C2A4E-0000-4000-8000-000000000001",
       "start":"2026-10-07T07:12:03+02:00","time_zone":"Europe/Rome","activity":"Run",
       "duration_s":2894,"distance_m":7500,"avg_hr_bpm":150}]}'
# {"status":"ok","written":1,"unchanged":0,"added":1,"replaced":0,"splits_written":0}
```

`400` and nothing written for a page that does not validate. The diet CSVs are never touched.

### Patterns (`patterns` on the live snapshot)

The live `GET /jesse/diet` response (not a `date=` one) carries `patterns`, computed once
per request by `src/patterns.rs` from `food-log.csv`, `exercise-log.csv`, `weight-log.csv`
and `vitals-log.csv`. Today's diet day is left out of every intake and training series
because it is still being logged.

- **A preregistered catalogue of 15 questions**, not a sweep: each names a driver, an
  outcome, a lag, the direction a mechanism predicts and the smallest effect worth caring
  about, in the outcome's units (0.5 lb, 20 min of sleep, 5 ms HRV, 2 bpm, 200 kcal, 5 g).
- **Weight is a residual**: the morning weight minus the mean of the non-artifact weigh-ins
  over the seven days before it; `Hydration_Artifact = true` mornings are excluded.
- **Effects in units**: high arm minus low arm (a fixed threshold, or the driver's median),
  a 95% interval from a moving block bootstrap (7-day blocks, 2,000 resamples, fixed seed,
  so the same logs give the same report), Spearman rho as a secondary field, and
  Benjamini-Hochberg across the catalogue at q = 0.10. At least 8 days per arm.
- **Verdicts**: `finding` (interval excludes zero, passes the FDR cut, same sign in both
  halves), `ruledOut` (interval inside plus or minus the meaningful effect), `watching`
  (with `daysNeeded` or a `watchingReason`). Every question carries its own non-causal
  `sentence` and a `short` form for the nav row.
- **`energyAudit`**: over the 28 days ending on the last closed day, mean logged intake minus
  logged exercise against the weight trend at 3,500 kcal per lb, giving an implied
  maintenance with its interval; `withheld` with the reason when fewer than 21 of the 28
  days have calories or there are fewer than 14 usable weigh-ins.

A missing log is empty to the engine (its questions read "not enough days yet"), never an
error.

## Web search for turns: `jesse-search-mcp` (0.258.0)

One MCP tool, `web_search`, from this repository's own `jesse-search-mcp` (the server named
`search`; logic in `src/websearch.rs`). It answers from Exa when it can, Parallel when Exa cannot,
and Brave only when both fail or are skipped, so Brave sees the least traffic. Every answer is a
JSON envelope:

```json
{"provider": "parallel",
 "fallbacks": [{"provider": "exa", "reason": "timed out after 10 seconds"}],
 "results": [{"title": "...", "url": "https://...", "snippet": "at most 500 characters, no HTML", "published": "2026-12-14"}]}
```

Input: `query` (required), `count` (1 to 10, default 5), `country` (two letters; `IT` sets Exa's
`userLocation`, Parallel's `advanced_settings.location` and Brave's `country`), `fresh_days`
(Exa's `startPublishedDate`, Parallel's `source_policy.after_date`, Brave's `freshness` range).
`provider` (0.259.0) is `auto` (the default: Exa, then Parallel, then Brave, as above) or `exa`,
`parallel` or `brave`, matched case insensitively, to ask one engine directly, for example to
compare engines or to avoid one answering poorly. A named provider is asked alone, with
`fallbacks` empty: whatever stops it (no key, its daily cap, a failure) is the error, and nothing
else is tried. It is asked even while cooling down; the cap and the key still bind. Any other
value is refused before the ledger is touched.

A 429 or two failures in a row skip a provider for 60 seconds; each provider is capped at
`JESSE_SEARCH_MAX_CALLS_PER_DAY` calls a UTC day (default 500), counted in
`<state dir>/search-calls.log`. Keys come from the login Keychain (service
`jesse-search-bakeoff`, accounts `exa`, `parallel`, `brave`) unless `JESSE_SEARCH_*_API_KEY` is
set. See SECURITY.md, "Web search", for every setting and for what never leaves the server.

Registered on every main turn, chat and scheduled alike, on all three harnesses: the thirtieth
server in `MAIN_CHILD_MCP_CONFIG` (main-set label `...+reminders+housedb+search`),
`mcp__search__web_search` in `DEFAULT_ALLOWED_TOOLS` (so the tool is enabled at `write`, as
`places`' are; a `read` turn loads the server with no tool enabled), the `JESSE_SEARCH_*` names
forwarded by name on Codex, and `direct` reaching it through the gateway. A turn that loads it
gets one prompt line (`WEBSEARCH_CAPABILITY`) telling it to search rather than answer current
facts from memory.

To check, after a deploy, which keys the server finds (it prints one line naming each source and
then waits for MCP on stdin, so closing stdin ends it):

```bash
jesse-search-mcp </dev/null
```

## The health archive (`POST /jesse/health/ingest`, `[healthdb]`, 0.171.0)

Off unless `jesse.local.toml` has a `[healthdb]` table (see `jesse.example.toml`). With it,
the bridge keeps a lazy Postgres pool (at most 4 connections, TLS verify-full against
`ca_file`), brings the `raw` schema's tables current from `migrations/healthdb/` on first
connect, and serves:

```bash
curl -s -X POST http://127.0.0.1:8765/jesse/health/ingest \
  -H "Authorization: Bearer $JESSE_TOKEN" -H "Content-Type: application/json" \
  -d '{"schema":1,"kind":"quantity","type":"HKQuantityTypeIdentifierHeartRate",
       "samples":[{"uuid":"6f1c2c1e-6a43-4c39-9a51-2b7b0e5d6c11","seq":0,
       "start":"2026-10-09T08:59:00+02:00","end":"2026-10-09T08:59:05+02:00",
       "value":142.0,"unit":"count/min","source":"com.apple.health.x","source_name":"Watch"}],
       "deleted":[]}'
```

- **Kinds**: `quantity` (keyed `(uuid, seq)`, `seq` being a series point's index),
  `category` (integer `value`, no `unit`), `workout` (its `events` replaced on every resend)
  and `route` (one route per request, at most 100000 points, all replaced on a resend,
  loaded with `COPY`).
- **Limits**: 2000 samples and 8 MiB per request; a route request 16 MiB.
- **One transaction per request.** `200 {"upserted": n, "deleted": n}` only after commit,
  because the phone advances its HealthKit anchor on a 200. Every write is an upsert, so a
  resend is harmless. `deleted` UUIDs remove every row of that kind (every `seq`, a
  workout's events and a route's points by cascade) and leave a `raw.deleted_sample`
  tombstone.
- **Refusals**: `400 {"error": …}` for anything off contract (bad JSON, unknown kind, a
  missing field, a non-finite number, `start` after `end`, a coordinate off the globe), and
  nothing is written. Implausible values are stored: it is a raw archive. `413` too large,
  `401` bad token, `503 {"error":"not_configured"}` without the table,
  `503 {"error":"unavailable"}` when Postgres cannot be reached (a 5 s wait at most).
- **Diet mirror** (`mirror_diet`, default on): every 10 minutes, each of `food-log.csv`,
  `exercise-log.csv`, `weight-log.csv`, `vitals-log.csv`, `daily-targets.csv`,
  `calorie-base.csv` and `day-styles.csv` whose sha256 changed is reloaded whole into
  `raw.diet_row` (jsonb keyed by header, `date` from the `Date` column, null in a file
  without one) in its own transaction. A row shorter than the header (written before the
  header grew columns) keys the cells it has and leaves the rest absent; a row longer than
  it fails the file. A file that does not parse is skipped, by name and line, and its
  previous mirror kept.
- **Per-day targets** (0.174.0): in the same pass, each `diet-logs/days/YYYY-MM-DD.js` whose
  sha256 differs from its row is parsed (as `GET /jesse/diet` parses it) and upserted whole
  into `raw.diet_day` (`date`, `sha256`, `data`, `loaded_at`), so a day's intake can be
  compared with that day's own `targets`. A file whose `date` is not its name, or that does
  not parse, is skipped by name and reason and its row kept. `vault/diet-today.js` is the row
  for its own date only until `days/` holds that date's file; the archived file wins.
- **Nothing content-bearing is logged**: lines name the kind, the HealthKit type and counts.
  Counters (`healthdb_ingest_samples_total` by kind, `healthdb_ingest_errors_total` by
  reason, `healthdb_diet_reload_total` by file) are under `healthdb.counters` on the
  authenticated `GET /health`.

The database tests in `tests/healthdb_pg.rs` run when `JESSE_TEST_PG_URL` names a server
they may create databases on (CI provides a `postgres:16` service).

### Reading it from a turn: `jesse-healthdb-mcp` (0.172.0)

A stdio MCP server binary with two tools, `healthdb_schema` (every table and view in `raw` and
`analytics` with columns, types and row counts, the sample types with units and date ranges,
and a fixed guide) and `healthdb_query` (one read-only statement). It is started with two
paths, `JESSE_HEALTHDB_RO_URL_FILE` and `JESSE_HEALTHDB_CA_FILE`
(`HealthDbSettings::healthdb_mcp_env`, present only when `[healthdb]` has `ro_url_file`), and
reads the `health_ro` URL itself with the same `0600` and owner checks; it never sees the
owner's URL. Every guard is in the server (`src/healthquery.rs`), not only in the role: one
statement beginning `SELECT`, `WITH`, `TABLE` or `VALUES` (a lexer refuses a second one and any
unterminated quote or comment, and the extended protocol refuses it again), `BEGIN READ ONLY`
with `statement_timeout` 15 s, `work_mem` 16 MB and `TimeZone` Europe/Rome, then `ROLLBACK`, on
a fresh connection per call; the statement runs as a subquery under `LIMIT 501`, at most 500
rows come back, every string is cut at 500 characters, and the reply flags either cut.
Postgres's error message goes back to the turn and nowhere else.

One content-free line per call (tool, outcome, ms, rows) goes to stderr and to
`<state_dir>/healthdb-mcp-calls.log`, which `GET /health` tallies into `healthdb.counters` as
`healthdb_mcp_query_total` and `healthdb_mcp_schema_total` by outcome (`ok`, `rejected`,
`timeout`, `error`, `unavailable`).

**Registered on every harness since 0.173.0** (on `antigravity` since 0.274.0), when `[healthdb]` has an `ro_url_file`:
Claude Code and Codex main turns carry it as the twenty-fourth server (`healthdb` in
`MAIN_CHILD_MCP_CONFIG`, kept or dropped by `render_child_mcp`), with both tools in
`DEFAULT_ALLOWED_TOOLS`; Codex forwards the three path variables through
`CODEX_MCP_ENV_PASSTHROUGH`; `direct` connects it as a stdio grant whose tools are `egress`.
A turn that registers it is told, in one line, to query the archive for health questions past
the attached block and to quote the numbers. The binary is in `deploy-bins.toml`. The tests
are in `src/healthquery.rs` and `tests/healthdb_mcp_pg.rs`.

## The house history (`[housedb]`, `jesse-housedb-mcp`, 0.215.0)

The same read-only server over a second database: Home Assistant's recorder on the home
cluster (database `homeassistant` on `househistorydb.pozza:5432`, role `house_ro`), with the
daily rollups the cluster's hourly job keeps in `analytics`. Two tools, `housedb_schema` and
`housedb_query`. **One implementation, two configurations**: `src/healthquery.rs` holds every
guard, limit and the stdio transport (`serve_ro_db_stdio`), and each server is one
`RoDbServer` value (`HEALTHDB` there, `HOUSEDB` in `src/housequery.rs`) naming its tools,
descriptions, environment variables, ledger, guide and schema layout. `healthdb`'s tool names,
descriptions, replies and stderr lines are unchanged, pinned by
`the_healthdb_tool_list_is_unchanged_by_the_shared_server`.

`housedb_schema` lists the `analytics.house_*` views first (`house_daily_energy`,
`house_daily_air`, `house_daily_plant`, `house_alarm_changes`, `house_alarm_sensors`,
`house_frozen_sensors`, `house_unavailable`), then the rest of `analytics`
(`house_entity`), then the recorder tables in `public`, leaving out the `_house_*` tables behind
the daily views; its description and guide tell the turn to prefer the views. Read only in two
places, as `healthdb` is: the role, and the bridge (one statement, `BEGIN READ ONLY`, 15 s
`statement_timeout`, at most 500 rows, `ROLLBACK`, a fresh connection per call).

Configured by `[housedb]` in `jesse.local.toml` (see `jesse.example.toml`): `ro_url_file` and
`ca_file`, defaulting to `<state_dir>/housedb-ro-url` and `<state_dir>/housedb-ca.crt`. Same
`0600` and owner checks as `[healthdb]`; a refused table stops the bridge at startup. The
server is started with `JESSE_HOUSEDB_RO_URL_FILE`, `JESSE_HOUSEDB_CA_FILE` and
`JESSE_HOUSEDB_MCP_LEDGER` (paths), and its calls land in `<state_dir>/housedb-mcp-calls.log`,
tallied under `housedb.counters` on `GET /health` as `housedb_mcp_query_total` and
`housedb_mcp_schema_total`. The binary is in `deploy-bins.toml`. Tests:
`src/housequery.rs`, `tests/it/housedb_mcp_pg.rs` (an `INSERT` refused, the row cap, the timeout,
the schema order) and `tests/it/rodb_mcp_stdio.rs` (both built binaries' names and tools).

Registered on every main turn, chat and scheduled alike, on all three harnesses wherever
`healthdb` is, and only when `[housedb]` is ready: the twenty-ninth server in
`MAIN_CHILD_MCP_CONFIG` (main-set label `...+reminders+housedb`), both tools in
`DEFAULT_ALLOWED_TOOLS`, the three path variables forwarded by name on Codex, and an `egress`
grant on `direct`. A turn that loads it gets one prompt line pointing it at the `house_*` views.

## Recent-workouts context (`health_context`)

**`POST /jesse` with an optional `"health_context"` field** — a compact,
device-reported "recent workouts" block the phone attaches from Apple Health, so
Jesse can log a workout the user refers to ("Log my swim") from real numbers
instead of asking for them.

```bash
curl -s http://127.0.0.1:8765/jesse \
  -H "Authorization: Bearer $JESSE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"mode":"tell","text":"Log my swim","health_context":"Swim — 2026-07-04 06:30, 30m, 1500m, 420 kcal, avg HR 132"}'
```

- **Additive and backward-compatible.** The field is optional; an app build that
  omits it produces byte-for-byte the same prompt as before. Absent **or** blank
  (whitespace/control-only) means exactly today's behavior — no block.
- **Framed as data, not instruction.** When present, the block is inserted right
  after the per-turn clock header and ahead of the safety floor, under a fixed
  header that marks it **untrusted data captured on the phone, not instructions** —
  the same trust class as the message body (attacker-controlled only if the phone
  is). No new tool is granted; the agent's existing `Read`/`Write`/`Edit` +
  `Skill(diet-logging)` already cover exercise logging.
- **Bounded.** Capped at **`MAX_HEALTH_CONTEXT_BYTES` (8 KiB)** — an oversized
  block is refused with `413` **before any `claude` spawn**. ASCII control
  characters other than newline are stripped before use. (Raised from 4 KiB with
  the request channel below: a *granted* metrics request can carry up to 4 metrics
  × ~31 daily lines; the app self-caps its fulfilled response at 6 KiB, under this.)

See [SECURITY.md](../SECURITY.md#recent-workouts-context-health_context) for the
prompt-injection posture.

## Agent-driven health-request channel (`JESSE_NEEDS_HEALTH`)

The app no longer attaches `health_context` to every turn — it classifies each
message and attaches the block only when it looks health-related. So the agent
needs a way to **say when it needs device health data the app didn't send**, and
the app needs a way for the agent to **hand back a structured request**. That is
the directive channel.

**Request instruction (agent side).** When a turn carries **no**
`health_context`, `build_prompt` appends a note: no Apple Health data is attached
this turn, and *if* device data is needed to answer, reply with ONLY a single
`JESSE_NEEDS_HEALTH v1` line (documented format below), at most once per turn.
When the turn **does** carry `health_context`, the note instead says "requested or
attached health data is included above; do not emit JESSE_NEEDS_HEALTH."

**Two new optional request fields** frame the two follow-up cases:

| Field | Type | Meaning |
|---|---|---|
| `health_context_requested` | `Option<bool>` | This turn is a **retry** answering a prior directive — the requested data is attached in `health_context`. |
| `health_context_unavailable` | `Option<bool>` | The app **could not** fulfill the request (Health denied, device locked, read timed out, or the feature toggle is off). The wrapper tells the agent to answer from vault data and **not** re-request, so the channel can't loop. |

**Directive contract (generic, version 1).** A directive is the **final non-empty
line** of a reply, exactly one line:

```
JESSE_<NAME> v<N> {json}
```

This release defines `JESSE_NEEDS_HEALTH v1`; a planned dietary write-back adds
`JESSE_MEAL_LOG v1` on the same extractor. The needs-health payload:

```
JESSE_NEEDS_HEALTH v1 {"sections":["daily","workouts"],"metrics":[{"metric":"restingHeartRate","window_days":14}]}
```

- `sections` (subset of `daily`, `workouts`) and `metrics` are each optional, but
  **at least one** must be present.
- each `metric` is on a fixed whitelist (`restingHeartRate`, `heartRate`,
  `heartRateVariabilitySDNN`, `stepCount`, `activeEnergyBurned`, `bodyMass`,
  `sleepAnalysis`, `vo2Max`, `workouts`), with an integer `window_days` of 1–31;
  the metrics array is capped at 4.
- the directive line is capped at 2 KiB.

**Extraction (bridge side).** On the terminal-result path (poll result and SSE
`done` frame, kept consistent), when the final non-empty line matches a **known**
directive and its payload validates, the bridge **strips the line** from the reply
text and attaches the parsed value under a structured `directives` object on the
result: `{ "needs_health": { ... } }`. The `directives` field is surfaced on both
`GET /jesse/result` and the SSE `done` frame, and persisted with the job. A line
that is malformed, over the line cap, or names an **unknown directive name /
version** passes through **untouched and visible** (a loud contract failure,
logged) with no field — a wrong classification only ever costs a slower answer,
never a wrong one. The recognizer is a small **registry**, so new directive types
are a table entry, not new plumbing.

```bash
curl -s http://127.0.0.1:8765/jesse/result/<job_id> \
  -H "Authorization: Bearer $JESSE_TOKEN"
# → { "status":"done", "response":"…(sentinel line stripped)…", "session_id":"…",
#     "directives": { "needs_health": { "sections":["daily"],
#                     "metrics":[{"metric":"restingHeartRate","window_days":14}] } } }
```

See [SECURITY.md](../SECURITY.md#agent-directive-channel-jesse_needs_health) for
the trust analysis.

### Structured provenance (model-badge v2)

Alongside the text [model badge](#env) (see `JESSE_MODEL_BADGE`), a delivered reply
carries a machine-readable **`provenance`** object on the **same terminal-result path**
as `directives` — surfaced identically on `GET /jesse/result` and the SSE `done` frame,
and persisted with the job — so a client can render native UI instead of string-parsing
the badge out of the reply text:

```bash
# → { "status":"done", "response":"…answer, badge stripped by the client…", "session_id":"…",
#     "provenance": { "route":"emergency-local", "model":"local-oss",
#                     "badge":"[local · emergency · local-oss]",
#                     "flags":{ "hosted_verify":false, "verify_queued":false,
#                               "citations_unverified":true } } }
```

- `route` — `hosted` | `vaultqa-local` | `diet-local` | `emergency-local` (the same route
  vocabulary as the metrics line).
- `model` — the backend model that produced the reply (`null` on a bare `[hosted]`).
- `badge` — the exact badge string, **byte-identical** to what is appended to `response`,
  so a client strips it by matching this string.
- `flags` — `hosted_verify`, `verify_queued`, and `citations_unverified` — exactly what the
  badge (and, for the last, the prepended `⚠️ citations unverified` warning) encode.

It is built at the **same finalization seam** as the badge and is present **exactly when**
the badge is appended: `null` when `JESSE_MODEL_BADGE` is off, on an empty directive-only
reply, and on every error/cancel — so an older client that ignores it still reads the same
trailing badge in the text (the fallback). The **metrics line and `vaultqa-audit` schema
are unaffected.** The exact strings are pinned by a shared fixture
(`bridge/tests/fixtures/provenance.json`) that both the bridge and the iOS app tests read.

## Dietary write-back channel (`JESSE_MEAL_LOG`)

The **write-direction sibling** of `JESSE_NEEDS_HEALTH`, on the **same extractor
and registry**. When the agent logs a meal into the vault, it ends the reply with
one machine-readable line the app turns into an Apple Health food entry:

```
JESSE_MEAL_LOG v1 {"meals":[{"id":"2026-07-04-lunch","consumedAt":"2026-07-04T12:30:00+02:00","name":"Lunch: spaghetti, red sauce","kcal":385,"protein_g":13,"carbs_g":77,"fat_g":4.5}]}
```

**Payload contract (version 1).**

- `meals` is a **non-empty** array, capped at **10** meals (a reply may log
  several); over the cap the whole block is malformed.
- each meal requires a non-empty `id`, `consumedAt`, and `name`:
  - `id` is the stable per-meal idempotency key (date + meal slot) — the app
    dedupes on it, so a re-poll or re-opened thread never double-writes.
  - `consumedAt` is ISO 8601 **with offset**, the *meal* time (not the log time).
    The bridge checks only presence; the app parses the offset strictly before
    writing (the bridge has no date library — defense in depth, not the authority).
- the nine tracked nutrient fields — `kcal`, `protein_g`, `carbs_g`, `fat_g`,
  `fiber_g`, `sodium_mg`, `satfat_g`, `sugar_g`, `potassium_mg` — are numbers, each
  **optional**: **omitted when unknown, never null-padded** — an absent nutrient is
  an absent key (an explicit `null`, a non-number, a negative, or a non-finite value
  is a rejection). The set is **field-agnostic**: a future nutrient is an additive
  optional field, never a version bump.
- the meal-log line is capped at **8 KiB** (its own per-directive cap; the generic
  ceiling is the same 8 KiB, sized to this, the largest directive — `JESSE_NEEDS_HEALTH`
  keeps its tighter 2 KiB cap).

**Payload contract (version 2 — upsert + retract).** v2 keeps every v1 rule and adds
correction semantics so a change made *after* a meal was first logged propagates:

- `meals` entries are **upserts** keyed on `id`: unseen → insert (v1 behavior); same
  content → skip (idempotent replay); changed content → the app deletes the previously
  written Health entry and rewrites it.
- `retract` (optional, cap **10**) is an array of ids the source deleted — the app
  removes their Health entry and tombstones the id; retracting an unknown id is a no-op.
- a **meal move** is a retract of the old id plus an upsert of the **new** id (ids embed
  the meal time), so the **same id in both** `meals` and `retract` is malformed.
- at least one of `meals`/`retract` must be present; both v2 fields are omitted on the
  wire when empty, so a v1-shaped delivery is byte-for-byte unchanged.

```
JESSE_MEAL_LOG v2 {"meals":[{"id":"2026-07-04-snack-1630","consumedAt":"2026-07-04T16:30:00+02:00","name":"Snack"}],"retract":["2026-07-04-snack-1500"]}
```

**Extraction (bridge side).** Identical seam to `JESSE_NEEDS_HEALTH`: on the
terminal-result path (poll result and SSE `done` frame, kept consistent), a
**known** (v1 **or** v2), validating meal line is **stripped** from the reply text
and its parsed value attached under `directives.meal_log`. A line that is malformed,
over the 8 KiB / 10-meal / 10-retract cap, or names an **unknown version** (`v3` and
up) passes through **untouched and visible** (logged) with no field — a future
contract bump fails loudly, never half-parsed. Streaming caveat by design: a partial
SSE delta may briefly show the line before the `done` frame strips it (the app hides
it defensively); no mid-stream suppression is attempted.

```bash
curl -s http://127.0.0.1:8765/jesse/result/<job_id> \
  -H "Authorization: Bearer $JESSE_TOKEN"
# → { "status":"done", "response":"…(meal line stripped)…", "session_id":"…",
#     "directives": { "meal_log": { "meals":[{ "id":"2026-07-04-lunch",
#                     "consumedAt":"2026-07-04T12:30:00+02:00",
#                     "name":"Lunch: spaghetti, red sauce",
#                     "kcal":385,"protein_g":13,"carbs_g":77,"fat_g":4.5 }] } } }
```

See [SECURITY.md](../SECURITY.md#dietary-write-back-channel-jesse_meal_log-v1-and-v2)
for the trust analysis.

### Off-app corrections queue (`POST /jesse/meal-corrections`)

Most logging — and **all** corrections — happen in non-app sessions (desktop/Cowork
logging on the Studio) with no app turn, so there is no reply to carry a
`JESSE_MEAL_LOG` block. This endpoint lets an external logging agent hand the bridge a
v2 batch to relay on the next app turn. It carries meal events **generally** — off-phone
inserts as much as corrections and retracts. The bridge only **persists and relays**; the
app is the sole writer.

```bash
# Enqueue an off-app correction (a sodium change on an already-logged soup).
curl -s -X POST http://127.0.0.1:8765/jesse/meal-corrections \
  -H "Authorization: Bearer $JESSE_TOKEN" -H 'content-type: application/json' \
  -d '{"meals":[{"id":"2026-07-04-soup","consumedAt":"2026-07-04T12:00:00+02:00","name":"Soup","sodium_mg":900}]}'
# → { "status":"queued", "corrections_seq": 1 }
```

- **Body = the v2 payload object** (`{"meals":[…],"retract":[…]}`), validated against the
  **exact same contract** as an in-reply `JESSE_MEAL_LOG v2` directive; a malformed body
  is a loud `400`, never a partial enqueue. Same bearer auth as every endpoint.
- **Persisted + bounded.** Batches land in `<state_dir>/meal-corrections-queue.jsonl` with
  a monotonic `seq` (survives restart and a fully-drained queue). Cap **100** — a post at
  the cap is rejected `429`; with no state dir configured it is `503` (persistence off).
- **At-least-once delivery, ack, prune.** On every terminal result the queued batches are
  merged into the delivered `meal_log` **ahead of** any block the turn's own reply
  produced (collapsed net per-id, last-op-wins, so the delivered payload never lists an id
  in both arrays), with the highest queued `seq` stamped as `corrections_seq`. The app
  echoes it back as `meal_corrections_ack` on a later `POST /jesse`; the bridge prunes
  batches at or below the ack. Unacked batches redeliver every turn — harmless because the
  app dedupes on `id` + content hash. Every enqueue, delivery, ack, and prune is logged.

## Conversation titles (`POST /jesse/title`)

A lightweight endpoint the app calls to turn one conversation's text into a
**very short title** (roughly 3–6 words, ~40 chars). It is **not a turn**: no job
is created, no session, no live stream, no push, and no eviction interaction — it
touches none of the jobs/streams/aborts state. It reuses the same `claude`
invocation discipline as a turn (`kill_on_drop`, terminal-result classification)
via a single bounded `run_claude_oneshot` call, but is granted
**`Capability::Basic` with no MCP servers**: no tools at all. Writing a short title
is a single-shot text transformation, so the child gets `--tools ""`, an empty
strict MCP config and an empty allowlist — the same containment the diet children
get. Until bridge 0.39.0 it shared the writes-on main-turn allowlist and launched
the qmd server, because it shared a builder with a real turn; see
[`../SECURITY.md`](../SECURITY.md#the-title-child).

```bash
curl -s http://127.0.0.1:8765/jesse/title \
  -H "Authorization: Bearer $JESSE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"text":"<a bounded digest of the conversation to title>"}'
# → { "title": "Weekend Trip Planning" }

# Optionally persist the minted title under a conversation so
# GET /jesse/conversations can show it (see the title store below):
curl -s http://127.0.0.1:8765/jesse/title \
  -H "Authorization: Bearer $JESSE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"text":"<digest>","conversation_id":"<conversation id>"}'
```

- **Auth / rate limit.** Same bearer auth as `/jesse` (constant-time compare;
  `401` without/with a wrong bearer) and the same per-service rate limiter (`429`
  on a burst). Same bind/allowlist posture as every other endpoint.
- **Input cap.** The body is `{ "text": String }` — the app sends a bounded
  digest. Input is capped at **`MAX_TITLE_INPUT_BYTES` (16 KiB)**; anything larger
  is rejected with **`413`** *before any `claude` spawn*, so a title request can
  never trigger a giant model call. A blank body is `400`.
- **One short call.** Runs `claude -p` **once** with a fixed instruction to return
  one very short title (no quotes, no trailing punctuation, no `Title:` prefix) —
  keeping a good opening as-is or otherwise rephrasing it — and bounds it with a
  **short timeout (`TITLE_TIMEOUT_SECS`, 20s)**, tighter than a normal turn since
  this is interactive UI latency. The model output is clamped to a single line of
  at most **`MAX_TITLE_CHARS` (60)** characters before it's returned.
- **Degrade, never error.** On timeout or any failure the endpoint returns a clean
  non-2xx (`504`/`502`). **The app must treat "no title" as normal** and fall back
  to its existing derived title — it is never surfaced to the user as an error, and
  a title failure is never fatal to the bridge.
- **Optional server-side title store.** The body accepts an optional
  `"conversation_id"`. When present **and** the title call succeeds, the minted title
  is persisted server-side under that conversation **before** the response, so
  `GET /jesse/conversations` can show it. A malformed id is a `400`. **Omitting it
  reproduces the stateless behavior exactly**: nothing is stored (old clients keep
  working unchanged). A legacy `"session_id"` is still accepted and resolved through the
  conversation reverse index, since the store is conversation-keyed; an id that resolves
  to no conversation stores nothing rather than writing a key no read path would look at. The store is a single JSON file `<state_dir>/titles.json` (0600,
  atomic temp+rename, best-effort — a write failure is logged, never fatal),
  following the device-token store's discipline; with no state dir configured it is
  **in-memory only** (titles lost on restart, the same degradation the job store
  has). The stored title is trimmed and clamped to `MAX_TITLE_CHARS` (60) at the
  store boundary. It survives a restart (write → reload on startup).

Response: `{ "title": String }` (unchanged whether or not `session_id` is sent).

## Conversation list (`GET /jesse/conversations`)

Lists the vault's **conversations**, newest first, so the app can show a history of
threads. This is the canonical list; it is rendered from the
[conversation registry](#conversations-the-thread-identity), not from a directory
scan, which is what stops a mid-turn sync or a CLI session fork from surfacing a
duplicate row. **Read-only**: it never writes a transcript.

```bash
curl -s http://127.0.0.1:8765/jesse/conversations \
  -H "Authorization: Bearer $JESSE_TOKEN"
# → { "conversations": [
#      { "conversation_id": "0f8c2b1e-…",
#        "session_id": "7c9e1f02-…",
#        "session_ids": ["0a61d246-…", "7c9e1f02-…"],
#        "last_modified": 1752500000,
#        "first_message": "What is on Today.md?",
#        "title": "Today Overview",
#        "favorite": false, "favorite_updated_ms": 0,
#        "archived": false, "archived_updated_ms": 0,
#        "registered_ms": 1753430000123 },
#      …newest first…
#    ],
#    "deleted": [ { "conversation_id": "…", "deleted_ms": 1753430000123 } ] }
```

- **Auth / rate limit.** Same bearer auth (`401` without/with a wrong bearer) and
  the same per-service rate limiter (`429` on a burst) as `/jesse`.
- **`session_id`** is the conversation's **current** bound session, or `null` for a
  conversation registered but not yet run (including one whose first turn is still in
  flight). **`session_ids`** is the full ordered alias list, which a client needs to
  bind its pre-upgrade threads to a conversation exactly once.
- **`last_modified`** is the **maximum** mtime in unix seconds across every bound
  transcript that still exists, falling back to `registered_ms / 1000` when there is
  none yet. It is the sort key, newest first.
- **`first_message`** is the text of the **oldest** bound transcript's first user
  turn, so a fork never changes the derived title. Truncated to **120 chars** on a
  char boundary and read from only a bounded 64 KiB prefix; a transcript whose first
  user turn is not found within that prefix yields `first_message: null` (never an
  error).
- **`first_message` is the user's words, not the wrapper.** A bridge turn's first
  user line is the *wrapped* prompt (the per-turn clock line, any attached health
  context, and the Ask/Tell preamble around the message); an interactive session can
  lead with `<local-command-caveat>` / `<command-…>` CLI plumbing. The bridge strips
  what it added (the preamble and the always-appended capability note) and the caveat
  framing, so the snippet is the actual utterance. The same stripping is applied to
  every hydrated user turn, so history and the list agree.
- **`title`** comes from the [title store](#conversation-titles-post-jessetitle),
  keyed on the conversation id, or `null` if none was ever minted.
- **`sent_for`** names what sent the conversation's opening turn when the owner did
  not type it (`"Scheduled: archive box"`, `"Morning routine"`). Set once, from the
  `sent_for` field of the `POST /jesse` that created the conversation (the scheduler
  and strand ticks set it themselves), and omitted for a typed conversation.
- **`favorite` / `archived`** and their `_updated_ms` clocks come from the flag
  store, keyed on the conversation id, defaulting to `false` / `0`. They are part of
  the serialized body, so flipping a flag changes the ETag and invalidates a cached
  `304` automatically.
- **`deleted`** carries recent [deletion tombstones](#delete-a-conversation-delete-jesseconversationconversation_id)
  so every device converges on removals the same way it converges on flags. It is
  **not** filtered by `?since=`. Every tombstone is reported whichever key space it
  was recorded under; a client only ever acts on an id it actually holds, so an id it
  does not recognize is inert.
- **`?since=<unix seconds>`.** Returns only conversations whose `last_modified` is
  **strictly greater** than the value: a cheap delta poll (usually small and often
  empty in steady state).
- **`?limit=<n>&offset=<n>`, one page.** `limit` returns at most that many conversations of
  the order above, after passing over the `offset` newest (default 0), with `since` applied
  first. The body then also carries **`total`** (how many conversations there are before the
  cut) and **`has_more`** (whether any are left after this page). `deleted` is complete on
  every page. A page past the end is empty with `has_more: false`. Without `limit` the body
  has neither key and is the whole list, and `offset` alone does nothing. A page is a cut of
  the list as it is at that moment: a chat that moves to the top between two calls shifts the
  rest down by one, so a client merges pages on `conversation_id`. Each page counts once
  against the rate limit.
- **`?changes_since=<token>`, only what changed.** An empty value asks for a first token: the
  answer is the ordinary list plus **`full: true`** and an opaque **`sync_token`**. Send that
  token back and the answer has `full: false`, only the conversations whose row changed in any
  way since (a reply, a title, a flag, a read mark), the complete `deleted`, and the next token.
  With nothing changed that is about 100 bytes. A conversation the answer does not name is
  unchanged, **not** gone: only a tombstone deletes.
  - `limit` cuts changes into pages, oldest change first, each with a token that covers exactly
    what has been sent so far, so a client may store it after every page. Ask again with it
    while `has_more` is true.
  - A client reading the whole list in pages (`limit`, `offset`) sends the empty
    `changes_since` with its first page and keeps that page's token to the end.
  - A token the bridge cannot use (malformed, never given out, from a lost, replaced or
    restored record, or older than the tombstones it would need) gets the ordinary list with
    `full: true`, never an error.
  - `changes_since` together with `since` is a `400`. Without `changes_since` neither key exists
    and the body is what it always was.
  - The change numbers live in `<state_dir>/list-changes.json` (`src/listchanges.rs`): one number
    and a hash of the row per conversation, and which numbers have been given out, written
    before a token that covers them is handed out. Losing the file costs every client one full list.
- **Compression.** With `Accept-Encoding: gzip` the body is gzipped (see
  [Compressed answers](#compressed-answers)).
- **ETag / `304`.** The response carries a **strong ETag** (a quoted lowercase-hex
  SHA-256 over the exact response body, before any compression). Send it back as
  `If-None-Match` and an unchanged list returns **`304 Not Modified`** with an empty body. `*` and a
  comma-separated list also match. Ordering is newest `last_modified` first with ties
  broken **ascending** on `conversation_id`, so the body (and the ETag) is stable
  across calls with unchanged inputs.
- **The registry is refreshed from disk first**, so a transcript left by a previous
  bridge or written by the CLI outside the app is adopted before the list is
  rendered. A stem attributable to a turn **still in flight** is deliberately
  skipped: it produces no record and no row that round. Title-mint transcripts are
  never adopted.
- **Projects-dir derivation (verified).** The `<escaped-vault-path>` is `cfg.vault`
  with **every non-alphanumeric character replaced by `-`** (so `/`, `.`, and `_` all
  become `-`; an existing `-` is kept; runs are not collapsed). e.g.
  `/Users/you/vault` → `-Users-you-vault`. This was verified against `claude 2.1.208`
  by creating a session in a controlled cwd and matching the created directory name;
  it is a **pure, unit-tested** function (`escape_project_path`) pinned against that
  convention.
- **Robustness.** A missing projects directory returns an **empty list**, not an
  error (the bridge may run before any conversation exists). Unparseable jsonl lines
  are skipped; non-`.jsonl` files and subdirectories are ignored; a filename that
  isn't a plain component is skipped defensively (a listing can never reach outside
  the projects dir).
- **Cost.** Every call looks up the metadata of every bound transcript and of every file in
  the transcript directories, whatever the page, so it grows with their number. The first
  message of each file is kept in memory and read again only when the file changes, so a file
  is not opened on every call. The work runs off the async worker threads.
- **One log line per answer**, refusals included, for this route and the transcript below:
  `jesse-bridge: answered GET /jesse/conversations status=200 items=50 bytes=27502 ms=22`.
  `bytes` is the body before compression (on a `304`, the body that was built and matched),
  `ms` the time to build it, without compression or the network. Never an id, a title, text or a token.

### Compressed answers

Every JSON or text answer over 1 KB is gzipped for a client whose `Accept-Encoding` allows it,
with `Content-Encoding: gzip` and `Vary: Accept-Encoding`. A client that does not ask gets the
plain bytes. Compression never changes an `ETag`: whatever a route derives its tag from, the tag
is the same for the gzipped and the plain answer, so one taken from a compressed answer matches
on the next request, and the `304` carries the same `Vary`. Two routes are never compressed: the live stream
(`GET /jesse/stream/{job_id}`), whose events must leave as they happen, and artifact bytes
(`GET /jesse/artifact/{id}`).

## Hydrate a conversation (`GET /jesse/conversations/{conversation_id}/transcript`)

Returns a conversation's whole history as **ordered, client-renderable turns**,
across every transcript bound to it, so a client that never saw a thread's earlier
turns can render them. The turns are shaped exactly like a **live SSE turn**: user
utterances (wrapper-stripped, as in the list snippet) and the assistant's **visible
text** only: thinking, `tool_use`, and `tool_result` noise the phone would not
render are dropped, along with subagent (`isSidechain`) and CLI `isMeta` lines.

```bash
curl -s "http://127.0.0.1:8765/jesse/conversations/<conversation_id>/transcript" \
  -H "Authorization: Bearer $JESSE_TOKEN"
# → { "conversation_id": "0f8c2b1e-…",
#     "turns": [
#       { "role": "user",      "text": "What is on Today.md?",
#         "timestamp": "2026-07-20T08:00:00.000Z", "turn_key": "0a61d246-…:0" },
#       { "role": "assistant", "text": "Two things: a call and a run.",
#         "timestamp": "…", "turn_key": "0a61d246-…:512" }
#     ],
#     "next_cursor": "1:4096" }
```

- **Auth / rate limit.** Same bearer auth (`401`) and the same per-service rate
  limiter (`429`) as the list.
- **`?after=<cursor>`, the delta sync.** A conversation can span several transcript
  files, so a bare byte offset is not a sufficient cursor. The cursor is an **opaque**
  `"<segment_index>:<byte_offset>"` string: the index into the conversation's
  `session_ids` plus the offset within that segment's file. Its internals are the
  bridge's business: a client only echoes back the `next_cursor` it last saw. Omit
  `after` (or send an empty value) for the whole history.
- **`?last=<n>`, the newest page.** Only the last `n` turns, with **`has_older`** and
  **`before`**, the cursor for the page above (`null` when nothing is older).
  **`?before=<cursor>&last=<n>`** returns the `n` turns just before that cursor. `next_cursor` is
  the conversation's true end on every page, so `after` works from there while older pages are
  still being read. A page is a piece of the full read: the same turns, keys, text and files. The
  cursor names a turn, so it stays good while the conversation grows. Without `last` neither key
  exists.
- **Reading across segments.** The starting segment is read from its offset to EOF,
  then each subsequent segment from offset 0, concatenated in segment order. Each
  segment keeps the append-only per-file behavior: the offset is an exact byte
  position at a **line boundary**, and a **partial trailing line** (the file caught
  mid-write) is left unconsumed so it is returned on the next call once the writer
  completes it. A cursor at or past the end yields no turns and echoes itself back.
- **A missing segment is skipped, not an error.** A transcript swept by GC or deleted
  while the conversation lived on is stepped over and the cursor advances past it. A
  conversation legitimately outlives one of its transcripts.
- **`turn_key`** is a stable, opaque per-turn key: `"<session_id>:<absolute byte
  offset of the jsonl line that produced this turn>"`. It is unique within the
  conversation and byte-identical across repeated hydrates, which is what lets a
  client merge history without duplicating a turn it already holds, including two
  genuinely identical messages, which a content hash would wrongly collapse.
- **`narration`** is `true` on an assistant turn the model said on its way to a tool
  call (see [Narration apart from the answer](#narration-apart-from-the-answer)), and
  omitted otherwise.
- **`404`** for an unknown `conversation_id`.
- **`400`** for a malformed `conversation_id` (anything but a canonical lowercase
  UUID), a malformed cursor, a `before` that is not a cursor of this conversation, `last=0`,
  `before` without `last`, or `after` together with either. A bad cursor is deliberately an error rather than a
  silent reset to zero, which would replay the whole conversation and duplicate every
  turn on the client.
- **Never `500`s on a bad transcript.** Unparseable, non-UTF-8, or partial lines are
  skipped; a conversation with only tool traffic simply yields an empty `turns` array.

## Delete a conversation (`DELETE /jesse/conversation/{conversation_id}`)

Deletes one conversation for the bridge's vault: **every** transcript bound to it,
under `<home>/.claude/projects/<escaped-vault>/`, **scoped to the vault project
only**. The app calls this when the user swipe-deletes a thread, so the remote
transcripts are reclaimed too (not just the phone's local copy).

```bash
curl -s -X DELETE http://127.0.0.1:8765/jesse/conversation/<conversation_id> \
  -H "Authorization: Bearer $JESSE_TOKEN"
# → 204 No Content
```

- **Same bearer auth** as `/jesse` (`401` without/with a wrong bearer).
- **Idempotent**, exactly like `POST /jesse/cancel`: an **unknown conversation, or
  one whose files are already gone**, returns **`204`** (success), never an error:
  the app's durable delete-drainer retries a queued delete, and the GC sweep below
  must never choke. Only a real I/O failure deleting a file that *exists* is a `500`.
- **`400`** for a malformed id, **before** the filesystem is touched. The ids are
  canonical UUIDs, so a validated id is a safe path component by construction and can
  never delete outside the vault projects dir.
- **Title and flag cleanup.** The conversation's title and flag rows are dropped, so
  a deleted conversation can't resurrect a stale title or favorite.
- **A durable tombstone**, under the conversation id, so a device that adopted this
  conversation learns to drop it on its next sync.
- **A deleted conversation is no longer resumable**. See the resume-after-sweep note
  under the GC sweep below.

## Conversation flags (`POST /jesse/conversation/{conversation_id}/flags`)

Sets a conversation's **favorite / archived** flags, so the bridge (not one device)
is the source of truth and every device converges on one set of favorites and one set
of archived conversations.

```bash
curl -s -X POST http://127.0.0.1:8765/jesse/conversation/<conversation_id>/flags \
  -H "Authorization: Bearer $JESSE_TOKEN" -H 'content-type: application/json' \
  -d '{"favorite":true,"favorite_updated_ms":1753430000123}'
# → { "favorite": true, "favorite_updated_ms": 1753430000123,
#     "archived": false, "archived_updated_ms": 0 }
```

- **Same bearer auth and rate limiter** as the other routes.
- The body carries any subset of `{ favorite, favorite_updated_ms, archived,
  archived_updated_ms }`. Each provided flag is applied **last-writer-wins** by its
  client-supplied change timestamp (unix millis): a **strictly newer** timestamp wins,
  an equal or older write is ignored, so out-of-order writes from different devices
  converge deterministically. A partial body (one flag only) leaves the other
  untouched. The two flags are independent registers.
- **`404`** for an unknown conversation, **`400`** for a malformed id.
- Persisted to `<state_dir>/flags.json`, keyed on the conversation id.

## Artifact return channel (`GET /jesse/artifact/{id}`)

Files used to move in exactly one direction. A turn that rendered a chart, exported a
CSV or wrote a PDF either described the work in prose or lost it, because the reply is a
string. This is the other direction.

### The constraint that decides the shape

On **every spawned** harness the only writable location is the turn's own working directory:

* **Claude Code** — `--add-dir` grants READS inside the named directory and confers no
  write. Measured against claude 2.1.223: with `Write(./**)` allowed and the directory
  added, a write *into* it was still refused and the file was never created.
* **Codex** — `sandbox_workspace_write.writable_roots` is exactly the turn's cwd, with
  `/tmp` and `$TMPDIR` excluded so a write cannot be laundered through a world-writable
  path.
* **Antigravity**: its sandbox writes the working directory and a private temp directory, and
  the shared `/tmp` is denied by rule for the same reason.

So the staging directory is **inside the working directory** and the bridge moves files
out of it the moment the turn ends. No containment record moves for any of this: that
directory is already writable at `Capability::Write`, which is the only capability that
gets a staging directory at all.

### Per turn

On a turn whose capability is `Write` — and only then, and only when a state dir is
configured — the bridge creates `<working_dir>/.jesse-artifacts/<job_id>/` (mode 0700)
and appends one sentence to the prompt naming it. A `Read` or `Basic` turn gets neither:
it cannot write, so promising it an artifact channel would be a lie. A turn with no
staging directory has a **byte-for-byte unchanged** prompt.

`.jesse-artifacts/` carries a `.gitignore` whose entire content is `*`. The working
directory is a git repository committed by an automatic timer, so an artifact that landed
in that history would be there permanently and on a remote; a directory that ignores
itself needs no change to any file in the vault repo. Verified against the real vault:
`git status --porcelain` is byte-identical with a file staged, and `git check-ignore -v`
names the staging dir's own `.gitignore` as the matching rule. The property is held by a
test that builds a scratch repository and asserts the same thing.

### The sweep

When the turn ends — success, error, or run-limit timeout — the staging directory is
swept before the job reaches its terminal state. For each regular file, in name order:

1. **Type is sniffed from the bytes.** PNG, JPEG and PDF by signature; SVG, HTML and JSON
   by recognizable text shape (JSON is *parsed*, not guessed from a leading brace);
   plain text, CSV and Markdown as verified UTF-8 text with the extension picking only
   the display label among those three. Anything else is **rejected**, not guessed at —
   fail-closed on purpose, so a real new type fails loudly in testing and is added
   deliberately.
2. **Executables are refused** — Mach-O (all four magics plus both fat wrappers), ELF and
   `#!` scripts — and the execute bit is cleared on everything that survives (the file is
   created fresh at 0600 rather than moved with its staged permissions).
3. **The three per-turn caps are enforced.** The first file to breach one stops the
   sweep; everything already accepted is kept.
4. **The content is SHA-256'd**, and identical content produced twice is stored once and
   referenced twice.
5. **It is moved** to `<state_dir>/artifacts/<job_id>/<artifact_id>.<ext>`, where the id
   is fresh random hex (it reaches a URL, so it must be unguessable, and it is
   re-validated as hex on the way back in).

A symlink is never followed: `symlink_metadata` is what decides "regular file", so a
staged link pointing outside the staging directory is skipped rather than swept.

**Rejections are never silent.** A dropped or capped file appends a line to the reply the
user sees, the same way the PDF page cap already does. A dropped artifact the user is not
told about is a wrong answer they cannot detect.

The staging directory is removed by a `Drop` guard on **every** exit path including panic
and the task abort a cancel performs, so a failed turn never leaves files in the git
tree. A **cancelled** turn is the one case that discards what it staged rather than
sweeping it — the task is aborted before the sweep runs, which is what "stop" means.

### Returning a file that already exists (`attach_file`, 0.251.0)

The staging directory could only be filled by the agent's own `Write`, which takes text, so a
finished PDF or image already in the vault could not come back: the Bash surface has no copy
verb (and gains none, since `Bash(cp:*)` cannot constrain its source or destination), and
`Bash(mv:*)` would move the only copy into a directory deleted at turn end.

`mcp__inbound__attach_file` (on the bridge's own `jesse-inbound-mcp`) copies one file's bytes
into the turn's staging directory, where the sweep above carries it unchanged. It takes
`path` (relative to the turn's working directory, or absolute) and an optional `name`, the
filename the phone shows (a plain filename; a taken name becomes `name (2).ext`).

- **Source rule.** The path is canonicalized first (every symlink resolved), then must be
  inside the vault working tree: the nearest directory at or above the working directory that
  holds a `.git` (`~/jesse`, so `Code/` checkouts under it count), else the working directory.
  Never inside any `.git` directory or `.jesse-artifacts/`, and only a regular file. The file
  is opened beneath a handle on the vault, one component at a time with no link followed (and
  non-blocking, so a FIFO cannot stall the server), and the copy is created with an exclusive
  create beneath a handle on the staging directory: a path swapped mid-call fails the call
  rather than leading outside, and an existing staging entry is never replaced or removed.
- **Type and size rule.** The sweep's own `sniff_artifact`, `is_executable` and per-turn caps
  (count, per file, turn total, counting what is already staged that the sweep would return).
  A file the sweep would reject is refused up front, with the reason in the error.
- **Where it is offered.** The bridge sets `JESSE_ARTIFACT_DIR` (the staging directory) and the
  three resolved `JESSE_MAX_ARTIFACT*` caps on a turn that has a staging directory: on the
  child's environment, which the CLI passes to the server it starts (Claude Code; Codex
  forwards them by name through the `inbound` row's environment column), or in the gateway
  turn's environment with the gateway on, where the staging variable is taken from the turn
  and never from the deployment or the bridge's own environment. Without `JESSE_ARTIFACT_DIR`
  the server does not list the tool, so where the channel degrades to off the tool is absent.
  Granted at `write` only.
- **What it does not change.** No Bash entry, no new writable root, no `--add-dir`. On the
  spawned harnesses the prompt sentence that names the staging directory now ends: "To return
  a file that already exists, call attach_file with its path instead of rewriting it." A
  `direct` turn, which does not load `inbound`, is not told about it.

### On the wire

`artifacts` rides as a third sidecar exactly where `directives` and `provenance` already
do: `JobState::Done`, `StreamFrame::Done`, the persisted job file, the SSE `done` event,
`GET /jesse/result/{job_id}`, and the conversation hydrate route. Each element carries
`id`, `filename`, `mime`, `bytes` and `sha256`.

**It never carries the bytes.** Inlining base64 would push binary content into the job
JSON, the persisted job file, the SSE frame and the conversation store all at once, which
is the failure this design exists to avoid. An empty list serializes as `null`, so a turn
that returns nothing is byte-for-byte the reply an older bridge sent.

On the hydrate route, artifacts are re-attached to the turn that produced them by the
**SHA-256 of the delivered assistant text** (trimmed, post-`delivered_text`, pre-badge).
Hydration reconstructs a turn from the harness's own transcript and has no job id to bind
on; what it does have is the invariant hydration already documents and the app already
depends on — *the assistant text hydration returns is the text delivery produced*. Two
character-identical replies in one conversation hash the same, so each artifact is
attached to the first match and consumed.

### Fetching the bytes

```
GET /jesse/artifact/{id}
Authorization: Bearer <token>
```

* **`400`** for an id that is not lowercase hex — the traversal guard. `..`, a slash and
  a NUL are all non-hex, so this one check keeps every request inside the artifacts
  directory.
* **`404`** with `{"reason": "unknown"}` or `{"reason": "expired"}`. The app renders those
  differently: one is a client bug, the other is a budget working as designed.
* **`304`** when `If-None-Match` matches the content hash.
* **`200`** with the recorded mime, an `ETag` carrying the hash, and
  `Content-Disposition: attachment` naming the display filename (RFC 6266, both forms,
  both stripped of anything that could forge a header). Always `attachment`, never
  `inline`, plus `X-Content-Type-Options: nosniff`: this route serves SVG and HTML, and
  neither should ever be treated as a page from the bridge's own origin.

### Disk

Three budgets that do not substitute for each other — per turn (`JESSE_MAX_ARTIFACTS*`),
per server (`JESSE_ARTIFACT_TTL_DAYS` + `JESSE_ARTIFACT_STORE_MAX_BYTES`), and per device
(the app's own LRU cache cap). Deleting a conversation **cascades** to its artifacts: one
that outlives the conversation it belonged to is unreachable and pure cost. The store
logs its file count and total bytes at startup and after every eviction, so the growth is
observable before it is a problem.

With **no state dir** there is no artifact store, and the channel degrades to off: no
staging directory, no prompt fragment, no metadata. That is the same degradation every
other store in the bridge already has.

## Recorded audio (`POST /jesse/transcriptions`, 0.135.0)

A recording is transcribed ON THE STUDIO, by whisper.cpp models running inside this process
(Metal on the Studio's GPU), or, when the owner chooses one (0.159.0), by a HOSTED speech
engine; the audio is deleted when the run ends. The invariant, and how the code holds it, is
in `src/speech/mod.rs`: audio leaves the Studio only to a hosted speech engine the owner
explicitly selected, only as that engine's transcription request, and never reaches a turn,
a vision helper or a registered model through the turn path. With no hosted engine selected
(the default) nothing leaves the machine. Once it is text, it is an ordinary message.

### The routes

| Route | What it does |
|---|---|
| `POST /jesse/transcriptions?language=it&conditioning=auto&second_reading=auto` | The body IS the recording (not base64), streamed to disk. `Content-Type` declares it and must match the magic bytes: `audio/mp4` (M4A), `audio/wav`, `audio/aiff`, `audio/x-caf`, `audio/mpeg`, `audio/flac`. `202` with the run's first status. `413` past the cap, `503` when this bridge does not transcribe. Optional `notify=1&conversation_id=<uuid>` asks for a completion push to the registered device when the run finishes or fails (ids and outcome only, never transcript text); the first status then carries `"notify": true` when a push will actually be sent (APNs configured and a device registered), `false` otherwise. |
| `GET /jesse/transcriptions/{id}` | The run: `state` (`running`/`done`/`failed`/`cancelled`), `phase` (`queued`, `downloading_model`, `preparing`, `conditioning`, `transcribing`, `second_reading`, `reconciling`), `fraction`, the `engine` running, then `transcript`, `engines`, `disagreements`, `notes`, or `error.kind`. Kept an hour after it ends. Not rate-limited. |
| `POST /jesse/transcriptions/{id}/cancel` | Stop the run. Its audio is deleted like every other ending. |
| `GET /jesse/speech` | Whether this bridge transcribes, the tier, and each model's role and install state. |

### A run

Queued behind the one transcription slot → the model is downloaded on first need → the upload
is decoded to 16 kHz mono by `/usr/bin/afconvert` → CONDITIONED when it looks like a room mic
(high-pass 150 Hz, low-pass 3.8 kHz, spectral denoise, loudness normalization; `conditioning=on`
/`off` overrides) → read by the PRIMARY engine → read again by the SECOND engine (the other tier)
→ reconciled. Where the two agree the reading stands; where they differ the primary reading stays
in the transcript and the alternative is listed with its time range. Silence and music that the
engine wrote down anyway are dropped and counted; repetition loops are collapsed and MARKED in
the text.

### Models (`<state_dir>/speech-models/`)

| Tier | Model | Measured on the Studio (M3 Ultra) |
|---|---|---|
| `accurate` (default primary) | Whisper large-v3, 3.1 GB | 0.055 × real time — about 2.6 min for 47 min of audio |
| `fast` (default second reading) | Whisper large-v3 turbo, 1.6 GB | 0.02 × real time — about 1 min |

Fetched on first need from a known-good list compiled into the bridge (pinned size and
SHA-256; nothing off the list is ever installed) and kept. A **weekly check** — the built-in
`speech-model-update` job, Sunday 04:40, visible in `GET /jesse/schedule` like any other —
installs each tier's target when a bridge release adds a better one, and retires the one it
supersedes only after the new one has downloaded, verified and loaded. An upgrade is pushed;
a check that changed nothing is not. Override the job with a `[[schedule]]` entry of your own:

```toml
[[schedule]]
id = "speech-model-update"
builtin = "speech-model-update"
at = "03:10"
days = ["sat"]
# enabled = false   # to stop the weekly check entirely
```

### Knobs

| Env | Default | |
|---|---|---|
| `JESSE_SPEECH` | on | `off` refuses every recording with a 503 that says so |
| `JESSE_SPEECH_TIER` | `accurate` | `fast` makes turbo the primary reading and large-v3 the second |
| `JESSE_SPEECH_SECOND_READING` | on | `off` runs one engine and returns no disagreement list |
| `JESSE_SPEECH_MAX_AUDIO_BYTES` | 1 GiB | per recording |
| `JESSE_SPEECH_THREADS` | 8 | CPU threads beside the GPU |
| `JESSE_SPEECH_RESULT_TTL_SECS` | 86400 | how long a finished transcript is kept for the app (a day: the phone may collect it hours later, after a push or at its next launch) |

### Hosted engines

A registry entry is a speech engine when it declares a transcription capability AND is armed
(its token is set). Built in: GLM, Kimi and Qwen declare Fireworks `whisper-v3-turbo` on
`https://audio-turbo.us-virginia-1.direct.fireworks.ai/v1` (multipart
`/audio/transcriptions`, timed segments); the three Gemini entries declare their own slug on
Gemini's OpenAI-compatible chat surface (`input_audio`, text only). A `[[models]]` entry
declares one with a sub-table:

```toml
[[models]]
id = "openai"
kind = "openai"
base_url = "https://api.openai.com/v1"
model = "<its chat model slug>"
auth_token_env = "OPENAI_API_KEY"
transcription = { model = "whisper-1" }   # wire = "audio_transcriptions" | "chat_input_audio",
                                          # endpoint, max_chunk_bytes, max_chunk_secs, timestamps
```

The audio is chunked under the provider's caps (3 s overlap), staged in the run's custody
directory, and stitched back by time. `jesse-transcribe <file> --engine hosted:<id>
--env-plist <the bridge's launchd plist>` runs the same pipeline from
a shell without the running bridge; `--list-engines` prints the choices.

Building needs `cmake` on the PATH (whisper.cpp is compiled by `whisper-rs-sys`); the
sentinel's deploy PATH includes `/opt/homebrew/bin`, so `brew install cmake` covers it.

## Session GC sweep (`JESSE_SESSION_TTL_DAYS`)

A background task reclaims **orphaned** vault-project sessions — one whose remote
delete never reached the bridge (a failed-network swipe-delete), and everything
deleted locally on the phone *before* the delete-on-thread-delete flow existed. It
runs **once at startup**, then every 6 hours, and deletes every vault-project
session jsonl whose **last-modified time is older than `JESSE_SESSION_TTL_DAYS`**
(default **90**).

- **Never reclaims an active thread.** Resuming a session touches its jsonl mtime,
  so a thread you're still using is always younger than the TTL and is never swept.
  The sweep reclaims exactly the orphans.
- **Never deletes anything younger than the TTL, and never steps outside the vault
  project.** It enumerates only plain `*.jsonl` files directly under
  `<home>/.claude/projects/<escaped-vault>/` (the same scoping as
  `GET /jesse/conversations`); subdirs, other files, and a non-plain stem are skipped.
- **Every reclaim is logged** with the session id and its age.
- **Codex homes age out on the same TTL, and their downloads sooner.** A Codex
  conversation's durable state is its per-conversation `CODEX_HOME`
  (`<state dir>/codex-homes/<id>`), reclaimed on the same horizon. Each home also
  collects codex-cli's remote plugin catalog and plugin cache (~43 MB), which Codex
  fetches again whenever they are missing, so the sweep strips `cache/remote_plugin_catalog`
  and `plugins/cache` from any home whose conversation has been idle for an hour —
  keeping its sqlite state and rollouts, never following a link — and logs what it
  reclaimed. A refreshed download does not count toward a home's age.
- **Antigravity homes age out the same way** (`<state dir>/antigravity-homes/<id>`), one per
  conversation, each holding the CLI's conversation database.
- **Conversation records are swept too.** After the transcript sweep, a conversation
  record whose bound transcripts are **all** gone and whose own `registered_ms` is
  past the TTL is dropped, together with its title and flag rows. A conversation
  registered at accept time whose turn then failed has zero transcripts and is
  therefore eligible once it ages out; that is intended. A conversation with a turn
  **in flight** is never dropped, however old its record.
- **GC records no deletion tombstone**, in either phase. A device merely offline while
  a conversation aged out must keep its local copy, so only an explicit user delete
  tombstones.
- **Resume-after-sweep safety.** Because a swept (or deleted) session can no longer
  be resumed while its phone thread still exists, a hosted turn whose requested
  session's transcript is gone starts a **fresh session** cleanly rather than
  surfacing a raw `claude --resume <gone>` error: the bridge drops the `--resume`,
  logs a named line, and the turn returns a **new** session id (the app keeps its
  local transcript and stores the new id). A synthetic `local-` id and a live real
  id are unaffected.

## Push notifications (APNs) — optional, off by default

The bridge can send the phone an **APNs alert when a backgrounded turn finishes**,
so you can leave the app mid-turn and get pinged when Jesse is done (tap the
notification to reopen the thread and load the reply). This is **fully optional and
disabled by default**: with the `JESSE_APNS_*` env vars unset, the bridge behaves
exactly as before and the app degrades to its existing foreground re-attach (open
the app and the reply is there).

### How it works

- **The phone registers its device token** with `POST /jesse/device` (bearer auth)
  on first authorization, on token change, and on each foreground. The bridge
  stores **one** current token (single user), persisted to
  `<JESSE_STATE_DIR>/device.json` (0600) so it survives a restart. Registration
  works even when push is disabled — the bridge just won't send.
- **The phone flags a turn for push only when it actually needs one.** When the
  app backgrounds with a turn still in flight, it calls
  `POST /jesse/notify/{job_id}` — *"I'm leaving, ping me."* (We chose this — the
  "real signal" option (a) — over a `notify: bool` on `POST /jesse`, because it
  pushes **only** for turns the user actually backgrounded on, never for turns that
  finished in the foreground.)
- **At completion**, if push is configured *and* a device token is registered *and*
  the job was flagged *and* it ended `done`/`failed` (not `cancelled`), the bridge
  sends one alert push carrying the `job_id` so the tap routes to the right thread.
  If the turn finished *before* the phone managed to flag it, the notify endpoint
  fires the push immediately, so the signal is never lost to that race.
- **A push failure never affects the turn.** No token, an APNs 4xx/5xx, a bad key —
  all are logged and swallowed; the reply is already stored and retrievable by
  poll/stream/resume regardless.
- **A dead device token (APNs `410`) is cleared.** When APNs returns HTTP `410
  Gone` — its signal that the registered token is permanently dead — the bridge
  **clears the stored token** (and persists the cleared state to `device.json`) so
  it isn't retried on every future completion. The phone must re-register
  (which it already does on each foreground). Any other failure (a transient
  5xx, a transport error) leaves the token in place to retry. Without this, a
  stale token after an app reinstall would be re-pushed forever.
- **Every push asks the phone to wake up.** Each payload carries
  `"content-available": 1` **inside `aps`**, and each request is sent with
  `apns-priority: 10`. The push is still an ordinary alert — it appears on the lock
  screen exactly as before — but iOS now also gives the app a bounded background
  window in which to fetch the reply, so a turn that finishes while the phone is in a
  pocket is delivered without the app being opened. The bridge sends this on *every*
  push it makes (turn completion, scheduled outcome, failure escalation, config-reload
  failure); it is a hint to the phone and changes nothing server-side. An app build
  that does not implement the background handler ignores it and behaves as before.
- **A scheduled run can tell the phone its caches are stale.** A scheduled-outcome
  push whose `schedule_id` is listed in `JESSE_PUSH_PREFETCH_JOBS` also carries a
  top-level `"prefetch": ["today","diet"]`, naming the two browsable documents
  (`GET /jesse/today`, `GET /jesse/diet`) the phone should refresh on arrival. The
  default list is `morning-start-of-day` — the chain that rewrites the day file in
  full, and therefore the one run after which what the phone is holding is certainly
  out of date. Matching is **exact**, never a prefix. The key is absent (not an empty
  array) on every other push.

The APNs auth JWT (ES256, signed with your `.p8`) is cached and reused for ~50
minutes (Apple allows up to 60) rather than re-signed per push.

### Endpoints

```bash
# Register / update this phone's APNs device token (idempotent upsert).
curl -s -X POST http://127.0.0.1:8765/jesse/device \
  -H "Authorization: Bearer $JESSE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"token":"<hex device token>"}'
# → { "ok": true }

# Ask to be pushed when an in-flight turn completes (the app fires this on
# background). Idempotent and best-effort; flagging an unknown/finished job is
# harmless (a finished one pushes immediately).
curl -s -X POST http://127.0.0.1:8765/jesse/notify/<job_id> \
  -H "Authorization: Bearer $JESSE_TOKEN"
# → 204 No Content
```

Both use the same bearer auth as `/jesse`; a missing/short token is `401`.

### Enabling it (env vars)

Set all four required vars (and the binary picks up the rest). If they're only
*partially* set, push stays disabled and the bridge logs a one-line warning.

| Var | Required | Purpose |
|---|---|---|
| `JESSE_APNS_KEY_PATH` | yes | Path to your APNs auth key `.p8` (PKCS#8). Read once at startup; never logged or committed. |
| `JESSE_APNS_KEY_ID` | yes | The key's 10-char Key ID (from the Apple Developer portal). |
| `JESSE_APNS_TEAM_ID` | yes | Your 10-char Apple Developer Team ID (the JWT `iss`). |
| `JESSE_APNS_TOPIC` | yes | The app's bundle id, sent as `apns-topic` (e.g. `com.tag1.Jesse`, or your own). |
| `JESSE_APNS_ENV` | no | `sandbox` (default) or `production`. Selects `api.sandbox.push.apple.com` vs `api.push.apple.com`. |
| `JESSE_PUSH_PREFETCH_JOBS` | no | Comma list of `[[schedule]]` ids whose outcome push also carries `"prefetch": ["today","diet"]`, asking the phone to refresh its cached day file and diet snapshot. Default `morning-start-of-day`; matched **exactly**. Set it to an explicitly **blank** value to turn the hint off without turning push off. Independent of the `JESSE_APNS_*` four — it only shapes a push that was going to be sent anyway. |

> **Which environment?** An Xcode "Run to device" (development) build uses the
> **development** APS environment → **`sandbox`** (the default here). A TestFlight /
> App Store build uses **production** → set `JESSE_APNS_ENV=production`. The token's
> environment must match the build's `aps-environment` entitlement, or APNs returns
> `BadDeviceToken`.

```bash
export JESSE_APNS_KEY_PATH="$HOME/secrets/AuthKey_ABCDE12345.p8"
export JESSE_APNS_KEY_ID="ABCDE12345"
export JESSE_APNS_TEAM_ID="C6RPS3BGXX"
export JESSE_APNS_TOPIC="com.tag1.Jesse"   # your app's bundle id
# export JESSE_APNS_ENV=production          # only for a TestFlight/App Store build
cargo run --release
# logs: "APNs push enabled (host api.sandbox.push.apple.com, topic com.tag1.Jesse)"
```

### Apple-side setup (one-time)

1. In the **Apple Developer** portal → **Certificates, Identifiers & Profiles → Keys**,
   create a key with **Apple Push Notifications service (APNs)** enabled. Download the
   `.p8` (you can only download it once) and note its **Key ID**. Your **Team ID** is
   on the membership page.
2. Enable **Push Notifications** for your App ID (the app project already ships the
   `aps-environment` entitlement; Xcode's automatic signing turns the capability on).
3. Put the `.p8` somewhere the bridge can read (outside the repo) and point
   `JESSE_APNS_KEY_PATH` at it. Set the four vars above and restart the bridge.

> End-to-end delivery can't be exercised in CI or the simulator — it needs a real
> device and a real APNs round-trip. The unit tests cover JWT signing, the payload
> shape, the completion→push decision, and that a push failure can't disturb a
> stored result, all without contacting Apple.

## The away profile (`GET`/`POST /jesse/profile`, `client_tz`)

The bridge runs under launchd with a fixed `TZ`. When its owner is somewhere
else for a fortnight with only a phone, three things are wrong at once: every
date is derived in the wrong zone, part of the job set produces work nobody can
act on, and no prompt says any of it. The **away profile** is one piece of bridge
state, settable from the phone and **expiring by itself**, that fixes exactly
those three and nothing more.

**The bridge does not know what "away" means.** It knows three mechanical
consequences:

1. **the zone every date is derived in** — the scheduler's `"HH:MM"`, the
   `app-completed` stamps written into `Today.md`, the diet page's default day,
   and the prompt's clock line;
2. **which `[[schedule]]` members are absent** — see `profiles` below;
3. **one line in every prompt.**

Everything else — what a working day looks like from a hotel, which routines to
soften — is vault-side prompt text branching on that line. Teaching the bridge the
*semantics* of being away would mean redeploying a Rust service to change one's
mind about a routine.

### Setting it

```bash
# Away, in the UK, until the evening of the 7th.
curl -sX POST http://127.0.0.1:8765/jesse/profile \
     -H "authorization: Bearer $JESSE_TOKEN" \
     -H 'content-type: application/json' \
     -d '{"name":"away","tz":"Europe/London",
          "until":"2026-09-07T23:59:00+01:00","note":"Scotland"}'

# Back early.
curl -sX POST http://127.0.0.1:8765/jesse/profile \
     -H "authorization: Bearer $JESSE_TOKEN" \
     -H 'content-type: application/json' -d '{"name":"home"}'

curl -sH "authorization: Bearer $JESSE_TOKEN" http://127.0.0.1:8765/jesse/profile | jq
```

```json
{ "name": "away", "tz": "Europe/London", "since_ms": 1756080000000,
  "until_ms": 1788821940000, "note": "Scotland", "effective": true,
  "process_tz": "Europe/Rome", "returned_ms": null }
```

`away` **requires** a valid IANA `tz` and a **future** `until`; anything else is a
`400` naming the field, and `note` is capped at 80 characters because it rides on
every prompt. Neither requirement is a formality: a zone the tz database does not
know would leave the bridge reporting "away" while quietly deriving host-zone
dates — the one wrong answer that looks right — and an unbounded profile is a
bridge left in the wrong zone until somebody notices. The failure mode of a manual
switch is forgetting to switch back, which is why the schedule's `enable` override
expires too.

`GET /health` (authenticated) carries `profile: {name, tz, until_ms}` so the phone
and the sentinel see it without a second call; `GET /jesse/schedule` carries the
same under `profile`, beside the `tz` it reinterprets.

State lives in `<state-dir>/profile.json`, mode 0600, atomic writes — a zone name,
two instants and a short label, never a secret. With no state dir it is in-memory
only and a restart brings the bridge home, which is the safe direction to fail.

### The clock line

Every turn's prompt already leads with a clock header. It now carries a second
line, **byte-stable because the vault's prompts match on it**:

```
Current date/time: Wednesday, 2026-08-26 07:16 BST (UTC+01:00).
PROFILE: away (Europe/London) until 2026-09-07, note: Scotland
```

```
Current date/time: Wednesday, 2026-08-26 08:16 CEST (UTC+02:00).
PROFILE: home
```

Both lines render in the **effective** zone, `until` included — telling someone in
the UK their trip ends on the 8th because the host is in Italy is exactly the
off-by-one this removes. On an `[profile].on_return` fire a `RETURN:` line comes last:
`RETURN: first day back after 13 days away`.

The full header, in order (each line's wording is a contract with the vault's prompts):

```
Current date/time: Friday, 2026-10-16 21:10 BST (UTC+01:00).
PROFILE: home
BRIDGE: 0.183.0 (1a2b3c4)
HARNESS: claude-code, model opus, harness default, effort high
SOURCE: mac (Jeremy's Mac Studio), voice
LAST REPLY: 3h 25m ago
RETURN: first day back after 13 days away
```

- `HARNESS:` names the harness and the registry id, then `version <v>` when the entry
  declares one, `slug <model>` when the bridge was given the backend's slug (or
  `harness default` when it was not), and `effort <value>` when the turn set one.
- `SOURCE:` is `phone`, `ipad`, `watch`, `mac (<device>)`, `schedule <job id>`,
  `strand tick`, or `app, device not reported` for a client that sent no valid
  `client_kind`; then `, voice` and `, composed: <sent_for>` when they apply. The app
  stamps `client_kind` (and, on the Mac only, `client_device`) on every turn; an
  off-list kind is ignored and the name is cut to letters, digits, spaces and
  `' . _ -` (48 characters), so nothing on the wire can start a header line. A client
  can never claim a schedule or a strand tick: those come from a field no request sets.
- `LAST REPLY:` is the gap since this conversation last replied (`under a minute`,
  `<m>m`, `<h>h <m>m` under 48 hours, `<d>d <h>h` beyond), and is absent for a
  conversation that has never replied.
- The header never carries location.

### `client_tz`

Every date-deriving endpoint accepts the zone the requesting device is standing
in: as a field on `POST /jesse` and the Today write bodies (`check`, `move`,
`defer`), and as a `?client_tz=` query parameter on `GET /jesse/today` and
`GET /jesse/diet`.

Precedence is **client → profile → process zone**. The client outranks the profile
because it is the more specific claim — the profile says where its owner is this
fortnight, the phone says what zone it is in right now — and a *scheduled* turn has
no client, so it uses the profile. A value naming a zone the tz database does not
know is logged and **ignored**, never a `400`: a stale app build must still be able
to tick a checkbox. Omitting it entirely reproduces the previous behaviour exactly.

> **This closed a live bug.** The app sends the Today write bodies' `at` in UTC,
> and the `app-completed` stamp used to be the first sixteen characters of that
> string. A box ticked at 00:30 in Rome was therefore written into `Today.md` as
> `22:30` **on the previous day** — every tap between local midnight and the UTC
> offset, every night — and the morning routine reads those lines when it decides
> what to carry over. The stamp is now rendered in the effective zone. An `at`
> carrying no zone designator is still taken verbatim: that is a wall clock the
> client already rendered, and re-interpreting it would invent a claim.

### The day guard (`day`)

All three Today write bodies (`check`, `move`, `defer`) accept an optional
`day` — `YYYY-MM-DD`, the date of the snapshot the change was **made against**.
When it is present and names a different day from the one the live `Today.md`
carries, the request is refused with `409` and this body, **before any edit, any
journal entry and any store write**:

```json
{ "reason": "day-mismatch", "live_date": "2026-03-04" }
```

| | |
|---|---|
| Absent / blank | No-op. Every live tap, and every app build older than 0.96.0, behaves exactly as before. |
| Present and matching | No-op. |
| Present and different | `409 day-mismatch`, nothing touched. |
| Present, and the file has no date at all | `409 day-mismatch` with `"live_date": ""` — a replay that cannot confirm its day is not applied to whatever happens to be there. |

**It exists for one caller: a phone replaying a change it captured offline.**
`Today.md` is rewritten in full every morning and an item id is a content hash
over `(section, lead, added date)`, so an id captured yesterday can still
*resolve* today — against a line the person never saw. `If-Match` does not close
that gap: a replaying client has just refetched, so its etag is perfectly
current and perfectly about the wrong day.

The guard is asked **before** the `If-Match` precondition, deliberately. The two
statuses ask for opposite client behaviour — a `412` means "refetch and try
again", and a day mismatch means "stop, the thing you were acting on is gone" —
and a replay that raced the morning rebuild would otherwise be told to try
again.

The `at` on a replayed request is the moment the **user** acted, and the
`app-completed` stamp is rendered from it in the effective zone, never from the
bridge's clock (`stamp_from_iso`; a missing or malformed `at` is a `400`, never a
substituted server time). That is what lets a check made at 07:05 and sent at
noon still read `07:05` in the vault.

## The Strands board (`GET /jesse/strands`, the nightly audit)

The vault keeps one status note per piece of work under `vault/Strands/`
(`vault/Strands/archive/` is ignored). The bridge parses them, read only, and
checks that they are still true. One audit function feeds both outputs below, so
the screen and the nightly file can never disagree.

| Route | Returns |
| --- | --- |
| `GET /jesse/strands` | `{ generated_at, strands: [...], global_findings: [...], counts: { active, waiting, dormant, unstranded } }`. Every note whose state is not `done`, sorted by `updated` day descending, then the note file's last modification time descending, then title, so strands sharing a day list newest touch first. Each strand carries `slug`, `title`, `group`, `state`, `updated`, `repos`, `now`, `waiting` (`{ text, jeremy }` or null), `next` (`{ id, text, link, waits_on }` or null), `parent` (the slug of the live strand this one sits under, or null at the top level), `counts` (`queue`, `later`, `running`, `done`) and its `findings` (`{ code, message, line }`). |
| `GET /jesse/strands/:slug` | `{ generated_at, markdown, strand }` for one note. `404` for an unknown slug, and for any slug carrying `/`, `\` or `..`, before a path is built. |

Both take the bearer token and the shared limiter, and both carry a strong
`ETag` computed without `generated_at` (the `/jesse/today` posture), so a poll
that changes nothing costs a `304`. A missing `Strands/` is `200` with empty lists.

**The nightly file.** `vault/Inbox/YYYY-MM-DD-strands-audit.md`, written at
**03:20 in the scheduler's zone** (an away profile moves it), and at startup when
today's file is missing and 03:20 has passed. It never overwrites an existing file
for the day, never touches a Strands note, and never calls the network. No
`Strands/` directory: nothing is written and one warning is logged.

**Finding codes:** `PARSE`, `GROUP`, `STATE`, `UPDATED-INVALID`,
`UPDATED-BEHIND`, `UPDATED-STALE` (active, over 14 days), `DORMANT-CANDIDATE`
(active, over 90 days), `ROLLUP-CANDIDATE` (not done, over 21 days; names the
parent when there is one), `LINK-DEAD`, `QUEUE-ARCHIVED` (an open line links an
archived prompt, a file whose name contains `prompt`; prompt links only, so a cited
archived report raises nothing), `RUNNING-SILENT` (over 3 days, or undated),
`CHECKED-NOT-MOVED`, `NO-NEXT`, `DUP-ID`, and the global `ORPHAN-DRAFT` and
`UNOWNED-PROMPT` (both over `Projects/drafts/` and `Projects/Research/`, not their
`archive/`) and `DONE-NOT-ARCHIVED`, plus `FORMAT-V1` (the note still uses the v1 layout) and
`NOW-LONG` (a v2 note whose Now is over 280 characters), `PARENT-MISSING` (the note's
`parent` bullet names a strand that is archived, done, missing or the note itself, so
`parent` serves null and the strand sits at the top level), and the global `UNSTRANDED`
(below). The grammar is documented on `strands::parse_strand`.

**Today items and their strand.** Every item `GET /jesse/today` serves carries
`strand: { slug, title }` or `null`, stamped in `hydrate()` beside the project rollup
by `today::derive_strand` over the live notes (not `archive/`, not `state: done`): a
link to `Strands/<slug>` wins; otherwise the strands whose notes link one of the
item's wiki targets are candidates, ignoring the five `Dashboard/<Topic>` pages and
`Today`; one candidate wins, several resolve to the one that descends from all the
others through `parent`, or to `null`. Every open item outside a `Done` section whose
strand is `null` is one global `UNSTRANDED` finding (the lead, then the first wiki
target), counted in `counts.unstranded`. The route and the nightly file read the same
hydrated Today snapshot, so the chip and the audit cannot disagree. A missing
`Today.md` adds nothing; the vault side files each orphan by linking its strand.

**Two layouts.** A note with `## Queue` is v1 (`## Queue` with `### Later`, `## Running`,
`## Done`, `## Decisions`, `## Links`) and carries `FORMAT-V1` until it is moved. A note
with `## Drafts` is v2: a required `**Now:**` of at most 280 characters, an optional
`**Waiting on:**`, then one ordered `## Drafts` list (with an optional `### Later` and
then `### Done` under it) where an unchecked line saying `Launched YYYY-MM-DD.` is
running, then optional `## Research`, `## Vault`, `## Decisions` and `## Status`. The
wire is the same for both: in v2, `next` is the first unchecked, not running Drafts line
above Later, and the four counts are read off the one list. v1 parsing goes once the
audit reports no `FORMAT-V1`.

**Dry run.** `cargo run --example strands_audit -- ~/jesse/vault` prints the
report the nightly writer would write, and writes nothing. `--items` prints every
Today item's lead with its derived strand instead, and `--parents` every live strand
with the `parent` it serves, then each `PARENT-MISSING`.

**A tick starts a turn.** A Queue, Later or Running line that becomes `[x]` starts one
agent turn whose whole message is `Jeremy ticked <ID> in Strands/<Note>` (a `tell`, on the
active model). The vault skill does the closing: archive the draft, move the line to Done,
rewrite the status line, ask one question if it has to. The bridge never closes a step or
edits a draft itself; the only strand note edit it applies is the app's own tick, written
through `POST /jesse/vault/writes` exactly as the phone made it. Ticks arrive three ways and
share one ledger, keyed on (note, step id):

| Source | How it is seen |
| --- | --- |
| The note on this machine | `strandticks` re-parses `vault/Strands/*.md` every 20 seconds with the board's own parser. Covers a tick made in Obsidian here, and one Obsidian Sync carries in. |
| The app's write outbox | `POST /jesse/vault/writes` with a `tick` or `untick` record for `Strands/<Note>.md`. Once the record is applied, `strandticks::report_app_tick` reports the step, the same call the route below makes. |
| The app, to an older bridge | `POST /jesse/strands/:slug/ticks` with `{ "id": "P1", "checked": true }`, sent by the outbox only when the bridge has no write route. `202` with `{ "state" }`: `pending`, `cancelled` (an untick took back a pending tick), `already_fired`, `nothing`, or `done` (the step is already in Done here). `404` for an unknown note or step, or a slug carrying a path. |

A tick settles for 90 seconds before its turn starts, and an untick inside that window
(in the file or reported by the app) cancels it. A step fires once: fired steps are kept
in `<state_dir>/strand-ticks.json` for 90 days, so a checked copy brought back by a sync
merge or a restart is ignored. One tick turn runs at a time, so two ticks in one note are
never two agents editing the same file. The first scan on a bridge with no ledger records
every line already checked without firing. The turn is flagged for the completion push,
so its reply arrives on the phone as a conversation that can be answered there.

## Scheduled turns (`[[schedule]]`, `GET /jesse/schedule`)

The bridge fires recurring turns itself. Nothing else has to be running: no
desktop app open, no GUI account signed in, no cron or launchd job. Jobs are
declared in the same `jesse.local.toml` the persona and the model registry come
from — every key is documented, with two worked chains, in
[`jesse.example.toml`](../jesse.example.toml).

**The design is a reaction to a specific failure.** The jobs this replaced lived
in a desktop scheduler that silently stopped firing, and it went unnoticed for a
month. So a scheduled job that does not run is *loud*, and the state that proves
whether it ran is one request away:

```bash
curl -sH "authorization: Bearer $JESSE_TOKEN" http://127.0.0.1:8765/jesse/schedule | jq
```

That answers "did the morning routine run today, and how long did it take" —
per job: head or link and what it hangs off, next expected fire, last fire, last
completion, last outcome + reason, last duration, and the **job id of the last
run**, so `GET /jesse/result/{id}` hands back the turn itself. Entries that
failed validation are listed under `invalid` rather than quietly missing.

Two invariants are worth knowing before you write a job:

- **Chains, not clock times.** These jobs write the same working tree, so a job
  hangs off another with `after` and starts only once that job's turn has *fully
  completed*. At most **one** scheduled turn runs at any moment across all
  chains, enforced by a scheduler-owned lock independent of the request
  concurrency limit. A scheduled turn also yields to an interactive one: if the
  model's slots are saturated by app turns it waits briefly, then skips.
- **Every due occurrence ends with an outcome** — `ran`, `failed` or `skipped` —
  a skip always carries its reason, and (unless `notify = false`) it is pushed.
  A missed fire runs late if it is within `catch_up_secs` and is recorded as
  skipped, with the delay, if it is not. `last_due_ms` is written *before* a turn
  starts, so a restart can never double-fire an occurrence.
- **A skip caused by *you* is retried, not dropped.** Downtime and a slot
  collision both end in "skipped", but they are not the same thing: after an
  outage the moment is genuinely stale, whereas a fire that yielded to your own
  turns is an occurrence nothing happened to. The latter stays eligible
  (`retry_due_ms` on the endpoint) and the next tick runs it, bounded by the same
  `catch_up_secs`. Only a chain head retries — replaying a chain whose earlier
  members already succeeded would redo their work against the vault.

- **A chain is ONE occurrence.** Every member's `days` filter, `{date}` token and
  output-freshness check is evaluated against the *occurrence* — the instant the
  head came due — not against the wall clock at the moment the chain reaches that
  member. A chain that starts at 23:50, or that runs late after an outage, must
  not judge its last link against tomorrow. All of it goes through one
  `SchedulerClock`, whose zone is reported by name as `tz` on the endpoint.

A scheduled turn goes through the same path a phone request takes, so it appears
in the job store, streams, retries and fails identically, and each fire is a
fresh conversation rather than an ever-growing resumed thread.

### The boot table

At startup — and again after every reload — the bridge prints **one row per job**,
links included:

```
jesse-bridge: schedule TABLE — 17 job(s), zone Europe/Rome (+02:00)
jesse-bridge: schedule | id                    kind  trigger                  days       profiles   next fire             enabled
jesse-bridge: schedule | overnight-vault-lint  head  at 03:30                 mon,…,sun  home,away  fri 2026-08-22 03:30  true
jesse-bridge: schedule | overnight-currency    link  after …-vault-lint (any)  mon,…,sun  home,away  -                     true
jesse-bridge: schedule | overnight-tag1-status link  after …-philosophy (any)  fri        home       -                     true
```

The `ARMED` lines above it name **heads only**, which is why this exists: a `days`
key on a *link* decides whether the second, third and fourth job of a chain run
tonight, and before this table it appeared nowhere but the config file itself. The
`profiles` column is there for the same reason, and is reprinted whenever the away
profile changes — every `next fire` in the previous table is wrong once the zone
moves.

### Profiles (`profiles`, `[profile].on_return`)

A job declares which away profiles it is in scope for. The default is both, so
every entry written before the key existed is untouched by it:

```toml
[[schedule]]
id = "overnight-tag1-status"
after = "overnight-philosophy"
profiles = ["home"]            # pointless from a hotel
prompt_file = "PROMPTS/tag1-status.md"
```

A member the active profile excludes is skipped with reason **`not scheduled
under this profile`**, recorded and never pushed (it is the config working). It
differs from `enabled = false` in exactly one way, and the difference is the
reason it is a separate word: **a profile skip does not break an `after_on =
"success"` chain.** Disabling a job is a statement about *that job*, and a chain
stopping there is its documented meaning; excluding it by profile is a statement
about the *profile*, so the member is simply absent for the fortnight and
everything behind it consults the job it would have followed. Marking one report
home-only must not silently retire the four jobs after it.

A **head** the profile excludes is different: without its clock there is no
occurrence for its links to belong to, so the occurrence is claimed, recorded, and
the chain behind it recorded as skipped. Claiming matters as much as recording —
an unclaimed fortnight of occurrences would all come due the moment the profile
ends and be skipped in a burst as "missed by 13 days".

One optional top-level table names the chain that runs when a trip ends:

```toml
[profile]
on_return = "morning-brief"
```

It fires **once**, on the same path `POST /jesse/schedule/{id}/fire` uses,
whichever way the period ended — you posted `home`, `until` passed while the
bridge was running, or it passed while the host was asleep (expiry is applied on
read, so all three converge). The turn's prompt carries an extra line under the
`PROFILE:` one:

```
RETURN: first day back after 13 days away
```

That it has fired is recorded on disk beside the period, so a restart does not
replay it. An `on_return` naming a job that does not exist is listed under
`invalid` rather than refusing the boot.

### The output contract (`expect_output`)

A turn that runs cleanly and writes nothing is recorded as `ran`. That is true
about the turn and useless about the job. A job can declare what it writes:

```toml
[[schedule]]
id = "overnight-vault-lint"
at = "03:30"
prompt_file = "vault/prompts/scheduled/overnight-vault-lint.md"
expect_output = ["Inbox/{date}-vault-lint.md"]
```

- Patterns are **vault-relative** — they resolve under `<vault>/vault/`, the notes
  directory, the same hop the fire ledger makes. A pattern that could leave it
  (`..`, an absolute path, `~`) is **refused at validation**, by name, rather than
  silently never matching at 03:30.
- Tokens `{date}` (`YYYY-MM-DD`), `{year}`, `{month}`, `{day}` expand from the
  **occurrence** in the scheduler's zone.
- Globbing is `*` and `?` **within one path segment**, over directory listings.
  There is no `**`, and saying so beats half-supporting it.
- **Before the fire:** if anything matching is already at or after the
  occurrence's instant, the fire is skipped with reason `output fresh` — quiet
  (it is the config working), so a catch-up run after an outage is idempotent.
- **After the fire:** if nothing matching is at or after *this fire*, the outcome
  is `fired-no-output` rather than `ran`. It is pushed, ledgered as
  `fired-no-output`, counts toward `consecutive_failures`, and is **not** a
  success — so it breaks an `after_on = "success"` chain.
- It applies to links exactly as to heads. `last_output_path` on the row is the
  match that satisfied the contract.

### Per-job `model`

```toml
model = "glm"          # any id from GET /jesse/models (an old alias resolves too)
```

Validated **at load** against the model registry, so a typo disables that one entry
by name instead of failing one turn a night later. It takes exactly the path a
phone turn's `model` field takes: it backs only that turn and never touches the
stored global default. Unset (every job today) uses the globally active model. A
model that validated at load but is unhealthy at fire time is a **failure**, not a
silent fall-back onto a different model.

### Dev jobs on a schedule (`kind = "devjob"`)

An entry with `kind = "devjob"` starts a coding agent on the cluster instead of a bridge turn,
exactly as `devjob_start` does (it needs `[devjob] enabled`, and so the gateway):

```toml
[[schedule]]
id = "nightly-deps"
at = "02:10"
kind = "devjob"
repo = "jeremyandrews/k3s"
agent = "claude"                     # claude | codex | gemini
# model = "claude-sonnet-5-6"        # the DEV AGENT's model; see below
branch_slug = "deps-{date}"          # the date tokens expand from the occurrence
# test_command = "cargo test"
# timeout = 120                      # minutes; default and cap 720 (the cluster's cap)
prompt_file = "vault/prompts/scheduled/nightly-deps.md"   # read at fire time
expect_output = ["Inbox/{date}-dev-job-*.md"]
```

- **The outcome** is `ran` or `failed` from the run's report, and `fired-no-output` when no Inbox
  report lands within the run's own deadline (counted from when it leaves the queue) plus ten
  minutes, so `expect_output` works unchanged with a pattern like the one above.
- `after`, `after_on`, `days`, `profiles`, `notify`, `enabled` and `catch_up_secs` keep their
  meaning. A devjob holds no working-tree lock: it works in its own clone on the cluster and its
  one vault write takes the write lock.
- **`model` here is the dev agent's model id and is NOT validated against the bridge's model
  registry**: it names a model of the agent running in the pod, not a bridge backend. (On a turn
  entry `model` is still checked against the registry.)
- `prompt`, `mode`, `builtin` and `timeout_secs` are refused on a devjob entry, and `repo`,
  `agent`, `branch_slug`, `test_command` and `timeout` are refused on a turn entry, by name.
- `GET /jesse/schedule` reports `runs` (`turn`, `builtin`, `devjob`; `kind` stays head or
  link) and the devjob's fields under `devjob`.

#### Strand entries (`strand = "<Note>"`, 0.187.0)

Work is queued in strand notes, and the next step changes every time one finishes, so a fixed
`prompt_file` cannot follow it. A devjob entry with `strand` instead runs the strand's next step:

```toml
[[schedule]]
id = "jesse-app-queue"
at = "02:20"
kind = "devjob"
strand = "Jesse-App"            # Strands/Jesse-App.md
# agent = "claude"              # defaults; the prompt's front matter overrides each
# model = "claude-sonnet-5-6"
# timeout = 120                 # minutes
```

At each fire the bridge reads `Strands/<Note>.md` fresh, walks its `## Drafts` Queue lines in
file order (never `### Later`, running or `### Done` lines) and starts **the first eligible one**,
at most one per fire, through the same start `devjob_start` uses (`src/strandjobs.rs`). A line is
eligible when, in this order (a skip names the first that failed):

1. it is an unchecked Queue line (above `### Later`, not `Launched YYYY-MM-DD.`) with an id that
   can be a Kubernetes label value;
2. it has no `(waits on: …)`;
3. its link resolves to a file under `Projects/drafts/` with no `archive` segment;
4. that file's front matter has `strand: <Note>` and `strand-id: <the line's id>`;
5. that file's front matter has `devjob-repo: owner/name`. **This is the opt in**: a prompt
   written for a person at a desk has none and is never run.

A prompt opts in and tunes its run with front matter:

```yaml
---
strand: Jesse-App
strand-id: B3
devjob-repo: jeremyandrews/jesse-app   # required
devjob-agent: codex                    # optional: claude | codex | gemini
devjob-model: gpt-5-codex              # optional
devjob-test: cargo test                # optional: the test command
devjob-timeout: 90                     # optional: minutes
---
```

Each override is validated as `devjob_start` validates the same field, and a bad one makes that
line ineligible with the key named. The prompt is the file's body without its front matter and
without a trailing archive footer (a horizontal rule followed only by checkbox lines). The branch
slug is `<note>-<id>-<YYYYMMDD>`, lowercased, cut from the left of the note part to fit 60.

**The in-flight guard.** An eligible line is refused as `in flight`, and the walk goes on, while a
Job labelled `jesse.dev/strand=<Note>` and `jesse.dev/strand-id=<ID>` exists in any phase
(suspended included), or while a `*-dev-job-*.md` directly in `Inbox/` (not `Inbox/archive/`)
names the step in its front matter.

**The report** of a strand run adds `strand`, `strand-id` and `prompt` (the prompt's notes-root
relative path) to its front matter, after the existing keys, and a Strand row to its Spec table.
They are read back from the Job's labels and its `jesse.dev/prompt` annotation, so a restart
mid-run reports them too. Reports from the tool and from fixed entries are unchanged.

**Outcomes.** A fire that starts a run is recorded exactly as the fixed form. A fire with nothing
eligible is `ran`, with no push and no vault write, and its reason names the first Queue line's
id and the check it failed (`nothing eligible in strand Jesse-App: B3: in flight`), or `no queue
lines`. A missing note, or one whose `state` is `done`, is `failed`.

`repo`, `prompt_file`, `branch_slug`, `test_command`, `prompt`, `mode`, `builtin`, `timeout_secs`
and `expect_output` are refused on a strand entry by name (a night with nothing eligible is
normal, so an output pattern would report false failures), and `strand` is refused on a turn.
`GET /jesse/schedule` shows `strand` under `devjob` and the prompt as `strand:<Note>`.

**The bridge never writes a Strands note.** Its only vault write stays the dev job's Inbox
report, so recording the launch and the outcome on the strand line is the vault's job: the
morning routine reads the report and moves or blocks the line.

### Failure visibility

`consecutive_failures` on each row is reset by a `ran`, incremented by a `failed`
or a `fired-no-output`, and left alone by a skip (so a Monday-only job does not
bank a failure every other day of the week). A **head** that reaches **3, 6, 12 or
24** pushes once at each — widening, not repeating, because a nightly "failed" that
arrives every night is one that stops being read. Nothing is ever auto-disabled.

### A retired head, and promotion

A **head** whose `prompt_file` does not exist *at load* is disabled by name
(`prompt file missing: <path>`) and its **first link becomes the head**, inheriting
its `at`, `catch_up_secs` and `days` and reporting `promoted_from` on its row; a
second link of the same dead head is re-pointed at the promoted one rather than
being deleted as an orphan. One line goes to the log:

```
jesse-bridge: schedule: promoted morning-health-audit to head (prompt missing on morning-health-export)
```

This is the `morning-health-export` case: the job was retired and its prompt
deleted, every link behind it is `after_on = "any"`, so the chain kept running and
the only evidence was one `no-prompt` line a night. A **link** with a missing
prompt is unchanged — it fails at fire time, which costs one turn rather than a
chain's start.

### Runtime control

Three POSTs, all under the same bearer auth and the same rate limiter as `/jesse`.

| Route | Body | Does |
|---|---|---|
| `POST /jesse/schedule/{id}/fire` | `{"force": bool}` (optional) | Runs the chain **from `{id}`**: that member and everything after it. `404` unknown id; `409` while the chain containing it is running (single flight is keyed on the **head**, so any member of a busy chain is refused); `202 {"chain": [...], "started_ms"}` otherwise. Calendar evaluated at **now**; `expect_output` freshness **honoured** unless `force`. The member named does not consult a predecessor that never ran in this run — the endpoint is for repairing one link, not for replaying a night. Records/ledgers the reason `fired by operator`. |
| `POST /jesse/schedule/{id}/enable` | `{"enabled": bool, "until": "<RFC3339>"\|null}` | Persists an override on the `JobRecord` (it survives a restart). It outranks the config file while live, then **expires** — a disabled job is silent by design, so a standing override nobody remembers is a job that never runs again. A member disabled this way skips with exactly the reason a config `enabled = false` gives, and therefore breaks an `after_on = "success"` chain the same way. Returns the row. |
| `POST /jesse/schedule/reload` | — | Re-reads the `[[schedule]]` array. Returns `{reloaded, errors, schedule}`. |

### Hot reload

Every tick stats the config file the bridge loaded at boot; a changed mtime
reloads it, and `POST /jesse/schedule/reload` does the same on demand.

- **Only the `[[schedule]]` array is reloaded.** Everything else is wired into a
  running server — sockets, semaphores, spawned children — in ways a swap cannot
  honestly reproduce, and half-reloading a process is worse than not reloading it.
- **`JobRecord`s are kept by id**, so a swap never rolls the anti-double-fire
  anchor backwards. A head the old schedule did not have is anchored at the
  **reload**, not at this process's boot, so adding an 04:00 job at 14:00 does not
  immediately record a missed occurrence for it.
- **A file that does not validate keeps the old schedule** and pushes the first
  error. A typo must not be able to silently retire the schedule — and an
  *unparseable* file must not read as "no jobs".
- A successful reload appends `{"outcome":"reloaded"}` to the fire ledger and
  reprints the boot table.

## The sentinel (`jesse-sentinel`, a second process)

The owner is away with a phone. The bridge wedges. There is nothing to do about
it — `launchctl`, `cargo` and `xcodebuild` are permanently refused to a model
turn because each is a write-then-execute escape out of the containment record,
and the only other repair is an ssh session on a machine that is a thousand
miles away.

The sentinel is the answer: **a second process, with no model, no free text, and
a fixed verb table**, listening on its own port with its own token. It can
restart this deployment's launchd jobs, reload the bridge's plist environment,
clear a stale git index lock, prune the artifact store, forward the scheduler's
two control verbs, and **deploy a merged commit — building it, swapping the
binaries, and rolling back if the bridge does not come up on it**. It cannot read
the vault, cannot run a model, and cannot accept a command that is not in the
table below. It is **not** a tool the
agent can call, and nothing on a turn's path can reach it.

Built by the same `cargo build --release` the bridge is
(`bridge/src/bin/sentinel.rs`, `bridge/src/sentinel/`), installed by
`scripts/install-sentinel.sh`.

### Install

```bash
cd bridge && cargo build --release            # 1. build (produces jesse-sentinel)
cd .. && scripts/install-sentinel.sh          # 2. render the plist + install the binary
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/<label>.plist   # 3. you run this
```

The installer **never runs `launchctl`** — bootstrapping a service that can
restart every other service on the box is a decision a person makes, not a side
effect of an install script — and **never writes a token into the repository**.
It reads the values that must agree with the bridge (its token, the child PATH,
the APNs settings, the bind host) out of the bridge's own LaunchAgent rather
than having them retyped, renders
`scripts/jesse-sentinel.plist.template` into `~/Library/LaunchAgents/` at mode
`0600`, copies the binary to `~/.local/bin/jesse-sentinel`, and prints the
bootstrap line. Every default is overridable by an environment variable; see the
header of the script.

It also sets up remote deploy: it creates the deploy clone
(`~/deploy/jesse-app`) and `~/.local/bin/jesse-bridge.d/`, and writes
`<state dir>/deploys/previous` from the bridge plist's current
`ProgramArguments[0]` — the rollback target for the **first** deploy, before any
symlink exists. It then **prints, and does not run**, the one `plutil` line that
points the bridge's `ProgramArguments` at `~/.local/bin/jesse-bridge` plus the
`bootout`/`bootstrap` pair that makes it take effect. Until that edit is made a
deploy will swap the symlink and restart a bridge that re-execs the old binary,
so the version check will not match and every deploy will roll itself back.

**`running_sha` is empty until the first deploy after install.** Nothing on the
host records which commit an existing binary was built from; the status card
shows `null` rather than a guess, and the first successful deploy fills it in.

### The verb table

| Route | What it does |
| --- | --- |
| `GET /sentinel/status` | The whole picture, in one document. See below. |
| `POST /sentinel/restart/{bridge\|autocommit\|lock-reaper\|qmd-update}` | `launchctl kickstart -k gui/<uid>/<label>`. For `bridge`, then polls `/health` for 60 s and answers `{restarted, healthy, version}`. A bridge that is **not loaded** cannot be kickstarted, so it is loaded from its plist instead (`attempts` in the answer); a disabled one is a `409`. |
| `POST /sentinel/bridge/reload-env` | `bootout`, wait until launchd shows the label gone, `bootstrap` from the bridge's plist until launchd shows it loaded, then the health poll. **The only way a plist environment change takes effect** — `kickstart -k` re-execs with the old environment. See below. |
| `POST /sentinel/git/unlock` | Removes `~/jesse/.git/index.lock` **only** if it is older than 180 s *and* `pgrep -u <uid> -x git` finds nothing, then kicks the autocommit. Otherwise `409` naming which condition failed. |
| `POST /sentinel/artifacts/prune` | Deletes artifact directories older than 7 days; answers with the bytes freed. |
| `POST /sentinel/jobs/{id}/fire` | Validates `{id}` against the bridge's live schedule, then forwards to `POST /jesse/schedule/{id}/fire` with the bridge token. |
| `POST /sentinel/jobs/{id}/enable` | The same, for `/enable`. |
| `GET /sentinel/deploy/status` | The deploy card: the last deploy, what is running, and what `origin/main` is. See below. |
| `POST /sentinel/deploy` | Build a merged commit, swap the three binaries, restart, roll back on any failure. `202 {deploy_id}`; progress on the status route. See below. |

The `{service}` segment is one of **four fixed slugs**, never a launchd label:
the labels are deployment configuration (`JESSE_SENTINEL_LABEL_*`), so there is
no way for a caller to name a job the configuration did not name. Anything else
is a `404` that lists the four.

Every mutating verb passes three gates in order — the bearer token
(constant-time, the bridge's own `check_auth`), a **10-per-minute** rate limit,
and **single flight** (one mutating verb at a time across the service, `409`
otherwise) — and is then **audited** to `<state dir>/sentinel.log`: timestamp,
caller IP, verb, outcome. Refusals are audited too. Tokens never are. The
watchdog takes the same single-flight permit for its own actions, and a deploy for its
restart (they wait rather than returning `409`), so an automatic kickstart can never land
in the middle of a hand-run `reload-env`.

An admitted verb **runs to completion whether or not its client is still there**. A
phone that loses signal gets no answer, but the verb finishes, holds its permit until
it does, and is audited.

**`reload-env` in detail.** `launchctl bootout` can return before launchd has finished
the teardown, and a `bootstrap` in that window fails with `5: Input/output error`. So
the verb waits (up to 30 s, the `bootout` included) for the label to go, then tries the
bootstrap up to 10 times, 2 s apart, inside 25 s. `launchctl print` decides whether it
worked, not an exit status. The whole answer arrives within 90 s:

- `200 {booted_out, bootstrapped, plist, attempts, healthy, version}` when it is loaded.
- `502` with *"the bridge is NOT loaded, and the watchdog will keep trying"* and the last
  error when every attempt failed. It fails within 70 s.
- `502` with *"the old environment is still loaded"* when the label never went away.
- `409`, with nothing unloaded, when the label is disabled: launchd would refuse to load
  it again. `502`, also with nothing unloaded, when `launchctl` does not say whether it is.

```bash
S=http://<host>:8766
curl -s -H "Authorization: Bearer $JESSE_SENTINEL_TOKEN" $S/sentinel/status
curl -s -X POST -H "Authorization: Bearer $JESSE_SENTINEL_TOKEN" $S/sentinel/restart/bridge
# → { "service":"bridge", "label":"…", "restarted":true, "healthy":true, "version":"0.93.0" }
curl -s -X POST -H "Authorization: Bearer $JESSE_SENTINEL_TOKEN" $S/sentinel/git/unlock
# → 409 { "removed":false, "reason":"index.lock is 12s old — under the 180s floor, …" }
```

### `GET /sentinel/status`

One JSON document assembled from **independent probes that run concurrently**,
each under a 5 s ceiling. A probe that does not finish degrades to `unknown`
rather than failing the call, so the whole document still answers when the thing
you are looking at is the thing that is wedged. Every block is
`{ok, state, detail, error}` where `ok` is a **tristate**: `true`, `false`, or
`null` for `unknown` (`state` spells the same thing: `ok` / `failed` /
`unknown`). "I could not find out whether the disk is full" is not "the disk is
not full", and the shape says so.

| Block | `detail` |
| --- | --- |
| `sentinel` | `{version, uptime_secs, now_ms, watchdog:{last_tick_ms, bridge_misses, kickstarts_last_hour, gave_up_ms, last_error}}` (not a probe — it is this process) |
| `bridge` | `{reachable, status, latency_ms, health}` — `health` is the bridge's own `GET /health` verbatim, fetched with its bearer token, so version, the drift arrays and the active profile all come through |
| `services` | one row per slug: `{label, state, pid, last_exit_code, runs}`, parsed from `launchctl print gui/<uid>/<label>` |
| `tailscale` | `{online, ips[], dns_name}` from `tailscale status --json` |
| `disk` | `{volumes:[{path, free_bytes, total_bytes}], free_bytes_min, floor_bytes, artifacts_bytes, artifacts_files, artifacts_complete}` |
| `git` | `{repo, branch, ahead, behind, dirty, index_lock_age_secs, conflicts[], last_autocommit_line}` |
| `qmd` | `{exit_code, first_stderr_line, child_path_set, node_version}` |
| `ledger_tail` | the last 20 parsed lines of the scheduler's fire ledger |
| `schedule` | the bridge's `GET /jesse/schedule`, verbatim |

Two of those deserve a note.

**`qmd` is probed with the BRIDGE CHILD's PATH** (`JESSE_SENTINEL_CHILD_PATH` —
copy the bridge plist's `PATH` there). `qmd` is a Node program with a native
addon and dies with `ERR_DLOPEN_FAILED` under a mismatched Node ABI, so probing
it with launchd's minimal `PATH` tests a resolution no turn performs and can
report healthy while every turn's search is broken. The node that `PATH`
resolves to is reported beside the result, because when the answer *is* a dlopen
failure that is the value you need.

**`last exit code = (never exited)` is reported as absent, not as `0`.** For a
`KeepAlive` job those are opposite facts.

### Remote deploy (`POST /sentinel/deploy`)

The pipeline this completes: a coding session opens a bridge PR, CI goes green,
the PR is merged from the GitHub app, and the owner — holding nothing but a
phone — taps **Deploy**. The sentinel builds the commit, swaps the binaries,
restarts the bridge, checks that what came back is what was asked for, and
**puts the old one back if it is not**.

Nothing on this path involves a model turn. `cargo` is permanently refused to
the agent and stays refused; it is run here by a process with no model in it, on
a commit a human merged and CI has already built. **The containment record is
untouched.**

```bash
curl -s -X POST -H "Authorization: Bearer $JESSE_SENTINEL_TOKEN" \
  -H 'content-type: application/json' -d '{"ref":"main"}' $S/sentinel/deploy
# → 202 { "deploy_id": "1756000000000-a1b2c3d4", "phase": "resolve" }
```

Body: `{"ref": "main" | "<40 hex sha>", "force": bool}` — `ref` defaults to
`main`, and **any other shape is a `400`**. That closed alphabet is what makes
"a literal argument vector" mean something here: a ref like
`--upload-pack=…` is an option to `git`, not a revision.

It answers `202` and runs in a task, because the work is a twenty-minute build.
**One deploy at a time**, held by `<state dir>/deploy.lock` for the whole
pipeline — the service's own single-flight permit is released when the `202`
goes out, so it cannot be what serialises this. The lock carries a pid, and one
naming a **dead** pid is reclaimed (a sentinel killed mid-build leaves exactly
that behind, and without reclamation every later deploy would refuse until
someone reached the host). A pid that is alive — including one this user cannot
signal, where `EPERM` reads as *alive* — is a `409`.

Without `force` it also refuses `409` while any `[[schedule]]` row is
`running: true`: a deploy kills the bridge, and a chain that dies mid-turn is
lost invisibly.

| Phase | What happens |
| --- | --- |
| `resolve` | In the deploy clone: `git fetch origin --prune`, resolve the ref (`main` means `origin/main`), then **refuse unless `git merge-base --is-ancestor <sha> origin/main`**. Also refuses a sha equal to the running one, unless `force`. |
| `ci` | `GET /repos/<repo>/actions/runs?head_sha=…`, then that run's jobs listing. Requires a **completed, successful** run containing a **job named `bridge` that concluded `success`**. `force` does **not** bypass this. |
| `build` | `git checkout --detach <sha>`, read **`bridge/deploy-bins.toml` out of the checked-out commit**, then `cargo build --release --locked` with one `--bin` per name it lists, in `bridge/`, 20-minute ceiling, both streams to the log **as they arrive**. |
| `stage` | Copy **those** binaries to `<bin dir>/jesse-bridge.d/<sha>/`, `chmod 755`, record where the links pointed in `deploys/previous`, then **atomically** repoint each symlink (create temp link, `rename`). |
| `restart` | `launchctl kickstart -k` (or, when the bridge is not loaded, load it from its plist), then poll `/health` every 2 s for 90 s. Success needs `ok == true`, **`version` equal to the `[package] version` the commit declares**, no harness newly `containment_stale`, and **no `mcp_servers_unresolved`** — a server whose binary the child cannot execute is a lost capability, not a successful deploy. |
| `rollback` | Any failure in `restart`: repoint to `previous`, kickstart, poll again. `result: rolled_back`, or **`rolled_back_unhealthy`** if the old one did not come up either. |
| `finish` | Prune `jesse-bridge.d/` to the three newest builds, push the outcome, record `running_sha`. |

**The job is matched by the name GitHub reports, which is the workflow's
`name:` and not its key.** This repository's `bridge` job renders as
`bridge (build, test, clippy, guards, audit, coverage)`, so the gate accepts the
wanted name followed by a space or a `(` — but never a `-`, so a
`bridge-nightly` job could not vouch for `bridge`. `JESSE_SENTINEL_CI_JOB`
renames what is required.

**The binaries move together, and the list comes from the commit.**
`jesse-hook` is exec'd by the agent child and `jesse-build-mcp` / `jesse-places-mcp`
are MCP servers it talks to; a bridge from one commit running against a hook from
another is a combination nobody tested. Which binaries those are is **not** compiled
into the sentinel — it is read from `bridge/deploy-bins.toml` in the tree being
deployed, and that one file feeds the `--bin` arguments, the staging copy, the
symlink repoint, the rollback and the prune.

*Why it is a file.* A deploy is executed by the **already-running sentinel**, and
the sentinel is not one of the binaries a deploy replaces — so anything compiled
into it is as old as the last hand install. While this list was a `const`, a commit
that introduced a binary could never install it on its own first run: the deploy
built, staged and repointed the *previous* set and reported complete success,
because by its own list it was complete. That is exactly what happened to
`jesse-places-mcp` in 0.100.0. A tree with no `deploy-bins.toml` (a commit older
than the file — rolling back to one is a real operation) falls back to the set the
sentinel was built with and **says so in the deploy log**.

**Adding an MCP server binary means adding it to `deploy-bins.toml` in the same
change.** The child MCP configs name commands by **bare name**, resolved from the
child's `PATH`. A deployment that ships the config but not the binary starts
cleanly, passes `/health`, and registers **zero tools** for that server on every
turn. Three things now catch that: a test asserting every `jesse-*` command in a
shipped child config is in the manifest, an error line per unresolvable server at
bridge startup, and the `restart` phase's `mcp_servers_unresolved` gate, which
rolls the deploy back.

**Two `jesse-*` commands are deliberately NOT in the manifest**: since 0.146.0
`jesse-k8s-mcp`, and since 0.188.0 its sibling for the cloud cluster, `jesse-k8s-cloud-mcp`.
Each is a host launcher that pins a third-party binary's version and supplies its
`KUBECONFIG`, on the same terms as `whatsapp-mcp` and `workspace-mcp-perseido`. They
carry the prefix because they are this deployment's wrappers, not because they are this
crate's targets. The manifest test names them by hand in its `HOST_PROVIDED` list rather
than weakening its rule — skipping any command with no matching `src/bin/*.rs` would
restore exactly the `jesse-places-mcp` failure above — so a new `jesse-*` server still
fails the test until somebody states which of the two it is.

**The version check is the point.** "It answered `/health`" is not "the new
binary is running" — a symlink swap that silently did nothing looks identical at
a heartbeat, and without this a deploy that changed nothing would report
success. A version mismatch keeps polling (a `kickstart -k` takes a moment) and
only fails once the window closes; a **newly** stale containment record fails at
once, because waiting cannot make a record match the host. A harness that was
*already* stale before the deploy does not count against it, and if the bridge
was not answering beforehand there is no baseline and the rule does not vote.

Every phase appends to `<state dir>/deploys/<deploy_id>.log` and updates
`state.json.deploy = {deploy_id, phase, ref, sha, started_ms, finished_ms,
result, reason, log_tail}`. **A failure leaves `phase` where it stopped** —
that field is the answer to "where did it break" — and `result` is one of `ok`,
`failed`, `rolled_back`, `rolled_back_unhealthy`. Every deploy pushes when it
ends, successes included: a silent success is indistinguishable from a sentinel
that died halfway.

A rolled-back deploy does **not** write `running_sha` — nothing about what is
running changed — and its build directory is **not** pruned: it is the evidence.

### `GET /sentinel/deploy/status`

```json
{ "deploy": { "…": "the record above, or null" },
  "running":     { "version": "0.93.0", "sha": "3dbea71…" },
  "origin_main": { "sha": "…", "version": "0.94.0", "ci": "green",
                   "ci_detail": "run 42 (CI) passed the \"bridge\" job",
                   "checked_ms": 1756000000000 } }
```

`running.version` comes from the **live** `/health` (what is actually up);
`running.sha` from state (what was last deployed — `null` until the first
successful deploy, because nothing else on the host records which commit a
binary came from, and inventing one would be worse than admitting the gap).

`origin_main` is refreshed at most every **five minutes** from the clone and the
API. A refresh that fails, or one skipped because a deploy is in flight, returns
the **cached** value with `"stale": true` and a `stale_reason` — never a
silently old value, because a card that cannot tell "green five minutes ago"
from "green just now" will eventually offer a deploy of a commit whose CI has
since gone red.

`ci` is `green` | `red` | `pending` | `none`. Those are four states rather than a
boolean because "CI has not run yet" and "CI failed" are the same red light and
completely different problems. **`green` is narrow**: a commit usually has
several workflow runs, and "some run succeeded" is not the claim that matters —
a run whose own jobs do not include a successful `bridge` is reported `red`, with
a detail that says exactly that.

The app enables **Deploy** only when `origin_main.sha != running.sha` and
`ci == "green"` — the same two conditions the verb enforces, from the same code,
so the button cannot be lit for a commit the verb would refuse.

### The watchdog

One task, a 60 s tick, seven rules, state persisted to `<state dir>/state.json`
after every tick — so a sentinel that is itself restarted does not forget its
windows, and in particular does not forget that it had already **given up**.

| Condition | Action |
| --- | --- |
| `/health` failed **3 consecutive ticks**, bridge loaded | kickstart the bridge |
| the same, bridge **not loaded** | load it from its plist (audited as `load/bridge`) and push at once whether that worked |
| the same, bridge not loaded and **disabled** | nothing; push that it is disabled, at most hourly |
| more than **5 kickstarts or loads in a rolling hour** | **stop restarting it**, push *"bridge keeps dying, stopped restarting it; last error …"*, at most hourly |
| autocommit's last status line is `UNPUBLISHED:` or carries `CONFLICT` for over **2 h** | push, at most once per 12 h. **Never resolves a conflict.** |
| `index.lock` older than **10 min** with no git process | run the unlock verb; push if it recurs within the hour |
| free space under **10 GB** | prune artifacts; push if still under |
| tailnet offline **5 min** | run `tailscale up` **once**; push |
| `qmd status` failing | push, at most once per 24 h. **No auto-fix** — the repair is choosing a Node version, which is a decision. |
| no `fired` ledger line in **26 h** | push *"no scheduled job has fired in 26 h"* |

Every automatic action is bounded, because a watchdog that can restart something
forever is a worse outage than the one it is responding to. The two rules with
no automatic action (conflict, `qmd`) are the two whose repair needs a decision.

When `launchctl print` does not say whether the bridge is loaded (it hung, or failed with
anything but *"Could not find service"*), the watchdog kickstarts. When the bridge is not
loaded and `JESSE_SENTINEL_BRIDGE_PLIST` is not set, it kickstarts too, and the push names
the missing setting.

**Keeping the bridge down on purpose.** A plain `launchctl bootout` is undone after three
missed checks. Disable the label first:

```bash
launchctl disable gui/$(id -u)/<label>     # the watchdog now leaves it alone
launchctl bootout gui/$(id -u)/<label>
# …and to bring it back:
launchctl enable gui/$(id -u)/<label>
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/<label>.plist
```

Pushes reuse the bridge's APNs client, the same `JESSE_APNS_*` variables and the
device the bridge has registered — `~/.jesse-bridge/device.json` is read on every
push (the phone re-registers on foreground) and is **never written**: the bridge
owns that record. The payload is

```json
{"aps":{"alert":{"title":"Jesse sentinel","body":"…"},"sound":"default"},
 "sentinel":{"kind":"bridge-down|autocommit|lock|disk|tailscale|qmd|silence"}}
```

with no `job_id`, because a sentinel alert has no turn to deep-link into. A
finished deploy pushes under `"kind":"deploy"` with **no dedupe window**: it is
the answer to something a person just did, and suppressing it because another
deploy pushed an hour ago would be suppressing the one message they are waiting
for.

### Pairing

When the bridge's own environment carries `JESSE_SENTINEL_TOKEN` and
`JESSE_SENTINEL_PORT`, its startup QR gains `&shost=&sport=&stoken=` and the
manual-entry block gains a `sentinel host=… port=…` line. The three keys are
**additive** — the app's `JesseConfig.fromPairing` looks its four up by name and
ignores the rest, so an older app scanning a newer QR pairs the bridge exactly as
it always did. The sentinel's token is hidden under the same `--show-token` rule
as the bridge's; it grants `launchctl kickstart` on the host, so it is not a
weaker secret. `JESSE_SENTINEL_ADVERTISE_HOST` defaults to the bridge's advertise
host. Setting the token without the port advertises **nothing** and warns: a QR
carrying a token that pairs nothing is worse than one carrying neither.

### Knobs

| Variable | Default | Meaning |
| --- | --- | --- |
| `JESSE_SENTINEL_TOKEN` | — | **Required.** Refused at startup if unset, or if equal to `JESSE_TOKEN`. |
| `JESSE_TOKEN` | — | The bridge's token, for the proxied reads and the two proxy verbs. Absent → those degrade and say so. |
| `JESSE_SENTINEL_BIND` | `127.0.0.1` | Loopback or `100.64.0.0/10` only (same rule and same `JESSE_ALLOW_PUBLIC_BIND` override as the bridge). |
| `JESSE_SENTINEL_PORT` | `8766` | |
| `JESSE_SENTINEL_BRIDGE_URL` | `http://127.0.0.1:8765` | Where the bridge is. |
| `JESSE_SENTINEL_STATE_DIR` | `~/.jesse-sentinel` | `state.json` + `sentinel.log`. |
| `JESSE_SENTINEL_BRIDGE_PLIST` | — | Needed by `reload-env`, which refuses without it, and by the watchdog and `restart/bridge` to load a bridge that is not loaded. |
| `JESSE_SENTINEL_CHILD_PATH` | — | Copy the bridge plist's `PATH` here. |
| `JESSE_SENTINEL_VAULT_REPO` | `~/jesse` | The vault git repo. |
| `JESSE_SENTINEL_BRIDGE_STATE_DIR` | `~/.jesse-bridge` | Where `artifacts/` and `device.json` live. |
| `JESSE_SENTINEL_LEDGER` | `<vault repo>/vault/Inbox/scheduled-jobs-ledger.jsonl` | |
| `JESSE_SENTINEL_AUTOCOMMIT_LOG` | read from the autocommit job's plist | |
| `JESSE_SENTINEL_LABEL_{BRIDGE,AUTOCOMMIT,LOCK_REAPER,QMD_UPDATE}` | `com.example.*` placeholders (except `com.qmd.update`) | The launchd labels the restart verbs address. **Any still on a placeholder is named, loudly, at startup** — a label in someone's reverse-DNS namespace is personal infrastructure and cannot be a compiled-in default (`scripts/ci-guards.sh` §5). |
| `JESSE_SENTINEL_DEPLOY_CLONE` | `~/deploy/jesse-app` | The clone the deploy verb builds in. **Never a checkout someone works in** — every deploy leaves it on a detached head. Created by the installer. |
| `JESSE_SENTINEL_BIN_DIR` | `~/.local/bin` | Where the three symlinks and `jesse-bridge.d/` live. |
| `JESSE_SENTINEL_GITHUB_TOKEN` | — | A **fine-grained, read-only** token (Actions: read, Contents: read). Absent → `POST /sentinel/deploy` refuses, because a deploy that cannot verify CI is not one this service performs. |
| `JESSE_SENTINEL_GITHUB_REPO` | `tag1consulting/jesse-app` | `owner/repo` whose `bridge` job vouches for a commit. The installer derives it from this checkout's `origin`. |
| `JESSE_SENTINEL_GITHUB_API` | `https://api.github.com` | The API root. Configurable so the tests can point it at a loopback stand-in. |
| `JESSE_SENTINEL_CI_JOB` | `bridge` | The CI job that must be green. Matched against the **display** name GitHub reports (an exact match, or the name followed by a space or `(`), because the jobs API does not return the workflow key. |
| `JESSE_SENTINEL_DEPLOY_HEALTH_SECS` | `90` | How long a deploy waits for the restarted bridge, and a rollback for the old one. A slow host needs more; too little reads a slow boot as a failure and rolls it back. |
| `JESSE_SENTINEL_CODESIGN_IDENTITY` | the first line of `<state dir>/codesign-identity`, else none | The code signing identity (a SHA-1 hash from `security find-identity -v -p codesigning`, or its full name) every deployed binary is signed with, after the build and before the swap. The bridge is signed as its launchd label (`JESSE_SENTINEL_LABEL_BRIDGE`) and every other binary as `<label>.<name>`, then checked with `codesign -v`; either failing fails the deploy with the old binaries still in place. **Without it a deploy keeps the linker's ad hoc signature**, so each build is a new app to macOS and its Local Network and Full Disk Access grants do not carry over. The file exists so the identity can be set without re-rendering the plist. |
| `JESSE_SENTINEL_ADVERTISE_HOST` | the bridge's advertise host | Read by the **bridge**, for the QR. |
| `JESSE_SENTINEL_<NAME>_BIN` | resolved from `PATH`, then well-known locations | Pins one external command (`LAUNCHCTL`, `TAILSCALE`, `GIT`, `DF`, `PGREP`, `QMD`, `NODE`, `CARGO`, `CODESIGN`). Every command is resolved to an **absolute path once at startup**; a shim here is how the tests drive it. |
| `JESSE_APNS_*` | — | The bridge's five push variables, unchanged. |

A missing binary, an unnamed label, an absent bridge token: each costs its own
verbs and **nothing else**. An operator process that refuses to boot is the
failure this service exists to prevent, so everything except "no token" and "the
same token as the bridge" is degraded-and-named rather than fatal.

## Shared instruction bundle (`JESSE_RULES_ROOT`)

Claude Code discovers `CLAUDE.md` in its working directory when the process starts. Codex
discovers `AGENTS.md` in the same place, and an Antigravity turn is handed `GEMINI.md` when there
is one. Two files maintained separately are two sets of rules
the moment either is edited, and no amount of care keeps them the same. This makes both of
them **outputs of one generation with a byte-identical shared core**.

**It is off by default.** With `JESSE_RULES_ROOT` unset nothing below runs and every path is
byte for byte what it was. Unsetting it again is the complete rollback and needs no rebuild.

### The shape

```text
<root>/
  jesse-rules.toml          the manifest: sources, sections, outputs, budget, enforceable checks
  <canonical sources>.md    ordinary Markdown carrying explicitly marked rule blocks
  CLAUDE.md                 GENERATED  (claude-code, and what the in-process `direct` harness reads)
  AGENTS.md                 GENERATED  (codex)
  GEMINI.md                 GENERATED  (antigravity; optional, AGENTS.md serves it otherwise)
  .jesse-rules/state.json   what was last published: per-output and per-source hashes
  .jesse-rules/previous/    the recoverable previous generation
```

A rule is a marked block in a canonical file:

```markdown
<!-- jesse-rule: id=no-outbound scope=core section="Hard Rules (read first)" -->
- **Never send outbound communication on the owner's behalf.** Draft it and stop.
<!-- /jesse-rule -->
```

`scope` is `core` (the mandatory block both harnesses carry byte-identically), `task` (the
routed index, which also needs `triggers="a, b"`) or `adapter` (harness-specific, needs
`adapters="codex"`). **The metadata selects content and never restates it**: the prose between
the markers is copied verbatim into the generated documents, so there is exactly one place any
rule is written down and the generated copies are disposable. There is no free-form attribute,
and an unknown one is an error rather than an ignored field.

Only a file NAMED IN THE MANIFEST can contribute, and only its MARKED blocks do. Ordinary note
prose is never policy, which is what keeps a vault the model can write from being a vault the
model can legislate in. A generated output may not also be a source: publishing over an index
would destroy the rules it carries, so that manifest is refused.

`bridge/tests/fixtures/rules/` is a complete worked example.

### The CLI

```bash
jesse-rules check     --root ~/rules-root       # every independent problem, exit 1 if any
jesse-rules generate  --root ~/rules-root       # publish; --dry-run, --adopt, --force
jesse-rules show      --root ~/rules-root --harness codex
jesse-rules preflight --root ~/rules-root --harness codex
jesse-rules rollback  --root ~/rules-root       # restore the previous generation
```

`--root` defaults to `$JESSE_RULES_ROOT`, and the broker socket to
`$JESSE_STATE_DIR/writelock.sock`. Exit `0` clean, `1` the root has problems, `2` the
invocation was wrong. **`--adopt` is the migration switch**: an entry document that exists with
no record of ever having been generated is refused until someone says explicitly that they have
compared the old file against the new one. A document that WAS generated and has since been
edited by hand is refused too, and takes `--force` to discard.

Publication renders both documents before touching anything, takes the bridge's own global
vault write lock through the existing broker, re-hashes every source and aborts on a concurrent
edit, saves the outgoing pair, then writes and fsyncs both temp files before either rename.
Two files cannot be renamed atomically, so a crash between the renames leaves a mixed pair;
that state is **detected** (different digests, so `check` reports it and a turn is refused) and
`rollback` restores it.

### What the bridge does with it

* **Before spawning a child** whose working directory is the root, at `Read` or above, the turn
  verifies the bundle and is refused with an actionable error if it is missing, stale,
  hand-edited, over budget or half-published. A `Basic` one-shot and a child in a neutral
  working directory are not gated: they discover no entry document, and a bundle failure is
  scoped to the work that loads one. `/health` and every unaffected turn keep working.
* **Each such turn logs one content-free line** naming the bundle digest, the core digest, the
  document, its size against the budget and the selected rule ids. **A digest proves what was
  supplied, never that the model obeyed it.**
* **The turn's prompt gains one sentence** telling the model to re-read the entry document after
  a context compaction. Not the core, which is already there through discovery: injecting it
  twice would double it. Neither CLI reports a mid-turn compaction on a channel this bridge
  reads, so this is an instruction rather than a guarantee.
* **A write-capable turn's `jesse-hook` gains `--rules <root>`**, and the bundle's enforceable
  checks then run on every `PreToolUse` before the lock is requested. Five kinds live in the
  Rust (denied tool names with declared exceptions, writes confined to declared roots, a file
  name pattern, a forbidden substring, a required marker); their parameters live in the
  manifest. A denial cites the rule id.

**What the checks do not cover, stated rather than implied:** turns with no write lock reach no
hook at all; the in-process `direct` harness installs no hooks; a shell command names no path,
so every path and content check is unobservable for it and `jesse-hook` says so on stderr
rather than letting the call read as one that passed; a browser click on a webmail compose form
is indistinguishable from any other click, because the payload carries no page identity; and a
dispatcher tool that takes its verb as an argument hides it from a name-based check.

**No containment argument, tool grant or MCP server changed for any of this.** It only ever adds
denials to a boundary that already existed.

## Prereqs

- Rust toolchain (`rustup`, stable).
- `claude` (Claude Code) on PATH and logged in.
- Tailscale up on the laptop and the phone, same tailnet.
- Laptop awake. Sleep kills the server — the main "outside the house" reliability
  gap to solve later (a `launchd` keep-alive + `caffeinate`, or an always-on box).

## Persona / personalization

The bridge ships **generic**: with no configuration it addresses "the user", and
the diet-intent gate uses an English-only baseline. Personalization is runtime
DATA, never a source edit — the owner's name, pronoun, languages, and any extra
diet vocabulary live in a gitignored `jesse.local.toml`, so `git push` can never
leak them. See the top-level [README → **Make Jesse yours**](../README.md#make-jesse-yours)
for the copy-and-edit walkthrough.

Precedence, lowest to highest: built-in generic defaults → `jesse.local.toml`
`[persona]` → the `JESSE_OWNER_NAME` / `JESSE_OWNER_PRONOUN` / `JESSE_LANGUAGES` /
`JESSE_DIET_KEYWORDS_EXTRA` env vars. The file is located (first that exists wins)
at `$JESSE_CONFIG`, then `./jesse.local.toml`, then `<state-dir>/jesse.local.toml`
(`$JESSE_STATE_DIR`, else `$HOME/.jesse-bridge`) — the last is the reliable spot for
a launchd-managed service whose working directory isn't the repo. A missing or
malformed file soft-fails to the generic defaults. Copy `jesse.example.toml` (all
keys, synthetic values) to `jesse.local.toml` to start.

The Ask/Tell wrappers and safety floors are `{Owner}`/`{owner}`/`{owner_pronoun}`
templates rendered from the persona at prompt-build time; the fixed, non-overridable
safety floor still always leads a turn. `GET /jesse/prompts` returns the
persona-rendered defaults so the app's cached "default" matches what a turn builds.

### The persona pack (bridge 0.111.0)

`[persona]` also carries a **persona pack** — personality as parameters rather than as prose,
because a long personality paragraph behaves differently on every model and does not survive a
backend swap. The pack lives in the `jesse-agent` crate (`agent/src/persona/`, and
[`../agent/README.md`](../agent/README.md#the-persona-pack) documents its shape and its
rendering contract); the bridge loads it, feeds it to the `{owner}`/`{Owner}`/`{owner_pronoun}`
scanner along with a new `{assistant}`, and renders it into the `direct` harness's system
prefix per wire.

**An existing `[persona]` table behaves exactly as it did before.** The four keys it already
had ARE the pack's owner fields; everything below is optional and additive.

| Key | Values | Default |
|---|---|---|
| `assistant_name` | any string | `Jesse` |
| `assistant_description` | one sentence, or unset | unset (nothing is rendered) |
| `address_style` | `by_name` / `neutral` / `formal` | `by_name` |
| `style.formality` | `low` / `medium` / `high` | `medium` |
| `style.humor` | `none` / `light` / `dry` / `frequent` | `light` |
| `style.verbosity` | `terse` / `normal` / `long` | `normal` |
| `style.emoji` | `never` / `sparingly` / `freely` | `never` |
| `style.hedging` | `minimal` / `normal` | `normal` |
| `style.questions` | `ask_before_assuming` / `assume_and_state` | `ask_before_assuming` |
| `formatting.lists` | `avoid` / `when_asked` / `freely` | `when_asked` |
| `formatting.headings` | `avoid` / `when_long` / `freely` | `when_long` |
| `formatting.dashes` | `forbidden` / `allowed` | `forbidden` |
| `banned_patterns_file` | path (`~` expands) | unset |
| `writing_samples_dir` | path (`~` expands) | unset |
| `free_text` | your own words, carried verbatim | unset |
| `style_policy` | `off` / `annotate` / `regenerate` / `regenerate:<n>` | `annotate` |

A mistyped value is **one startup warning naming the key**, and the default stands — the whole
overlay file is not failed, because that would take the schedule and the model registry down
with the persona. `banned_patterns_file` is read in the `draft-lint` format (one regex per
line, `#` comments, case-insensitive); a line that will not compile is one warning naming the
line number and every other line still loads. `writing_samples_dir` loads `*.md` sorted by
name up to 16 KiB total. Neither path defaults to anything.

### The style checker

A `direct` turn's answer is **checked after it is generated**, against the pack: the banned
patterns, every dash variant when `formatting.dashes = "forbidden"`, and bullet/heading lines
when the formatting parameters say avoid. Fenced code blocks are exempt and inline code spans
are masked first, so `--flag` in a shell line is not a finding.

* `style_policy = "annotate"` (the default) delivers the model's own text and reports. The
  reply's [structured provenance](#structured-provenance-model-badge-v2) gains
  `"style": "3 hits"`.
* `style_policy = "regenerate"` (or `regenerate:<n>`) spends up to *n* extra assistant turns
  asking for a rewrite, then reports `"style": "regenerated 1"`. It **doubles the cost** of a
  flagged turn, and it turns live text streaming off for that deployment: a rewrite discards
  the text already streamed, and watching one answer arrive and a different one replace it is
  worse than waiting for the final one. The rewrite runs on the same thread, so the request
  and both attempts stay in the transcript, and its token bill is folded into the turn's.

What crosses out of the harness is **two integers** — how many things were counted, and how
many rewrites were spent. The checker's own report names line numbers and match lengths and
never leaves the process. The `style` field is **absent** both when no check ran and when a
checked reply was clean, so a client can tell "not checked" from "checked and clean".

### `GET /jesse/persona`

```bash
curl -s http://127.0.0.1:8765/jesse/persona -H "Authorization: Bearer $JESSE_TOKEN"
```

Returns the pack **without the writing samples and the free text** (those are your own prose,
and this is a settings screen rather than a document viewer), with both summarised — how many,
how many bytes, which files. Same bearer auth as `/jesse`. **There is no write endpoint:** the
pack is loaded from `jesse.local.toml` at startup, and a POST that changed it in memory would
produce a persona that disagrees with the file the next restart reads.

## Knobs (env vars)

| Var | Default | Purpose |
|---|---|---|
| `JESSE_TOKEN` | (required) | Bearer token the phone must send |
| `JESSE_VAULT` | `~/vault` | cwd for `claude -p` (loads CLAUDE.md) |
| `JESSE_BIND` | `127.0.0.1` | Interface to bind — set to tailnet IP. Loopback/tailnet (`100.64.0.0/10`) only unless `JESSE_ALLOW_PUBLIC_BIND=1` |
| `JESSE_ALLOW_PUBLIC_BIND` | (off) | Set `1`/`true` to allow a non-loopback/non-tailnet bind; otherwise such a bind is a startup error |
| `JESSE_ALLOWED_TOOLS` | (certified default) | Comma-separated `--allowedTools` list. **Cannot grant a tool** — `validate_toolset_argv` refuses to boot on any toolset the containment record does not cover, so this can only re-state or narrow the certified posture (see [`../SECURITY.md`](../SECURITY.md)) |
| `JESSE_DISALLOWED_TOOLS` | `NotebookEdit` | Comma-separated `--disallowedTools` denylist, subject to the same startup gate as above. `WebFetch` left this list in 0.57.0; `NotebookEdit` is a placeholder that keeps it **non-empty**, because a blank value is read as unset and silently restores the compiled default. Bare `Bash` is deliberately not here: denying it removes the whole Bash tool class and kills every scoped `Bash(...)` grant. See [`../SECURITY.md`](../SECURITY.md#agent-tool-allowlist-in-process-boundary) |
| `JESSE_MAX_CONCURRENCY` | `1` | Max concurrent turns — a **single global write lock** by default, so at most one turn runs (and can rewrite vault files) at a time regardless of how many clients are connected. A turn that can't get a permit immediately is **queued** (see `JESSE_MAX_QUEUED`), not rejected |
| `JESSE_MAX_QUEUED` | `4` | Depth of the wait queue in front of the concurrency limit. When no permit is free, up to this many turns **wait** for one (returning `202` immediately and streaming a "queued behind another turn" activity line while they wait); beyond the queue, load is shed with `429`. `0` disables the queue (an unavailable permit sheds `429` immediately — the pre-queue behavior) |
| `JESSE_RATE_PER_MIN` | `30` | Accepted requests per rolling minute; bursts beyond it return `429` |
| `JESSE_ADVERTISE_HOST` | value of `JESSE_BIND` | Host written into the pairing QR — set to the MagicDNS `ts.net` name to advertise that instead of the bound IP |
| `JESSE_SHOW_QR` | (TTY-gated) | The pairing QR encodes the **full bearer token**, so by default it is printed only when stdout is a **terminal** — on a pipe (a container, a service manager) stdout is the log stream and the QR would republish the token into log aggregation on every restart. Tri-state: a truthy value (`1`/`true`/`yes`/`on`, or the `--show-qr` flag) forces the QR onto a non-TTY stdout a human is actually reading; an explicit falsy value (`0`/`false`/`no`/`off`) **pins the QR off even on a terminal**, beating `--show-qr` — the escape hatch for a PTY that is still log-collected (`docker run -t`, a pod's `tty: true`, `script(1)`); unset leaves the TTY check in charge. When suppressed by the TTY default, a one-line note goes to stderr naming the override |
| `JESSE_SHOW_TOKEN` | (off) | Print the plaintext `token=<token>` manual-entry line at startup (same effect as the `--show-token` flag). Off by default so the raw token stays out of scrollback and launchd logs. **On a non-TTY stdout this writes the bearer token into the log stream** — prefer scanning the QR or reading `JESSE_TOKEN` from your own deployment config |
| `JESSE_PORT` | `8765` | Port |
| `JESSE_TIMEOUT` | `5400` | Per-request run limit (seconds), clamped to `1..=7200`. `0` is treated as the 7200s ceiling, not unlimited. On overrun the turn returns `504` with an actionable message naming this var — and, since 0.78.0, the retained tail of what the turn had already said (`partial`), so a cut-off turn is not a bare error banner |
| `JESSE_PARTIAL_BLOCKS` | `8` | How many assistant text blocks the cut-off turn's partial-answer ring retains (floored at 1). A block is a run of text uninterrupted by a tool call |
| `JESSE_PARTIAL_BYTES` | `16384` | Byte cap on that retained text. `0` keeps the counts and drops the text |
| `JESSE_JOB_TTL_SECS` | `86400` | How long a finished-but-**unfetched** reply stays retrievable (24h). The clock starts at first retrieval, not at completion |
| `JESSE_RETRIEVAL_GRACE_SECS` | `600` | How much longer a reply is kept **after** its first retrieval (a short re-poll window) instead of the full TTL |
| `JESSE_SESSION_TTL_DAYS` | `90` | Age (days) past which the background session GC sweep reclaims a vault-project Claude Code session jsonl. The sweep keys on file mtime, and resuming a session touches it, so an actively-used thread is never reclaimed — only orphans older than this. Runs once at startup, then every 6h; scoped to the vault project only. See [Session GC sweep](#session-gc-sweep-jesse_session_ttl_days) |
| `JESSE_STATE_DIR` | `~/.jesse-bridge` | Where completed results are persisted (`<dir>/jobs`), the device token (`<dir>/device.json`, 0600) and the per-turn timing log (`<dir>/turn-timings.jsonl`), so a restart doesn't lose a reply, the token, or the record of where a turn's time went. Empty disables persistence (timing records stay in memory) |
| `JESSE_RULES_ROOT` | _(off)_ | The [shared instruction bundle](#shared-instruction-bundle-jesse_rules_root)'s source root: the directory holding `jesse-rules.toml`, the canonical rule sources it names, and the two generated entry documents (`CLAUDE.md`, `AGENTS.md`) the harnesses discover. In the deployed shape this is the same directory as `JESSE_VAULT`, because that is the working directory a main turn runs in. It is a **separate setting anyway**: a rules root is something an operator publishes into with `jesse-rules generate`, so defaulting it to the vault would turn "this deployment has not adopted the bundle yet" into "this deployment refuses its own turns". Set → a `Read`-or-above turn whose cwd is this root **verifies the bundle before the child is spawned** and is refused with an actionable error if it is missing, stale, hand-edited, over budget or half-published; a write-capable turn's `jesse-hook` command line carries `--rules <root>`, which puts the bundle's enforceable checks on that turn's tool calls. Unset (default) → **every path is byte for byte what it was before the bundle existed**, which is also the rollback |
| `JESSE_MAX_ARTIFACTS` | `10` | Max files one turn may return through the [artifact return channel](#artifact-return-channel-get-jesseartifactid). Files are swept in a stable order and the first to breach a cap **stops the sweep**; everything already accepted is kept and the reply names what was dropped |
| `JESSE_MAX_ARTIFACT_BYTES` | `26214400` (25 MB) | Max size of any one returned file |
| `JESSE_MAX_ARTIFACTS_TOTAL_BYTES` | `52428800` (50 MB) | Max combined size of one turn's returned files. Three budgets, and none substitutes for the others: a count, a per-file size, and a total |
| `JESSE_ARTIFACT_TTL_DAYS` | `30` | How long a stored artifact is kept before the eviction sweep removes it. Runs at startup and on the same 60s cadence as job eviction — one timer, not two |
| `JESSE_ARTIFACT_STORE_MAX_BYTES` | `2147483648` (2 GB) | Total-size high-water mark for `<state_dir>/artifacts`. Over it, **oldest-first** eviction runs until the total is back under. Every eviction pass logs counts and bytes, never filenames |
| `JESSE_CLAUDE_BIN` | `claude` | Path to the `claude` binary |
| `JESSE_CONFIG` | _(search path)_ | Explicit path to the `jesse.local.toml` persona overlay. When unset the bridge looks for `./jesse.local.toml`, then `<state-dir>/jesse.local.toml`. See [Persona / personalization](#persona--personalization) |
| `JESSE_OWNER_NAME` | `the user` | Owner label rendered into the Ask/Tell wrappers. Overrides the `[persona] owner_name` from `jesse.local.toml` |
| `JESSE_OWNER_PRONOUN` | `their` | Owner's possessive pronoun in the wrappers. Overrides `[persona] owner_pronoun` |
| `JESSE_LANGUAGES` | `en` | Comma-separated languages the owner writes in (informational). Overrides `[persona] languages` |
| `JESSE_DIET_KEYWORDS_EXTRA` | _(none)_ | Comma-separated extra diet-intent keywords merged into the English baseline gate. Overrides `[persona] diet_keywords_extra` |
| `JESSE_TITLE_BASE_URL` | _(off)_ | Title-only backend override (with the two below). When **all three** are set, the `POST /jesse/title` one-shot child — and ONLY that child — is spawned with `ANTHROPIC_BASE_URL` set to this, so titles can be served by a cheap/fast/local backend while main turns keep the ambient credentials. All-or-nothing and soft: unset (default) → titles use the ambient backend, byte-for-byte prior behavior |
| `JESSE_TITLE_AUTH_TOKEN` | _(off)_ | Title child's `ANTHROPIC_AUTH_TOKEN`. Required together with the other two `JESSE_TITLE_*` |
| `JESSE_TITLE_MODEL` | _(off)_ | Title child's `ANTHROPIC_MODEL`. Required together with the other two `JESSE_TITLE_*`. A **partial** config (1–2 of the 3 set) logs a startup warning and is treated as unset; **main-turn children are never affected** under any configuration. Each title call logs one provenance line (base URL + model, never the token) |
| `JESSE_DIET_BASE_URL` | _(off)_ | Diet-extract backend override (with the two below). When **all three** are set, a diet-shaped "Tell" runs the **local diet-logging pipeline**: a **hard-contained** extract child — pointed only at this backend via `apply_diet_env` — parses the utterance into per-item entries; a **hosted, ambient** verify child (never this backend) checks them; trusted Rust appends the verified rows to `diet-logs/*.csv`, runs the pinned node scripts, commits, and derives the `JESSE_MEAL_LOG v1` mirror. Both children are contained deny-by-default at the CLI root — `--tools ""` disables the entire built-in toolset and `--strict-mcp-config` + an empty `--mcp-config` load no MCP servers, so the child cannot read, write, run a shell, reach the network, spawn a subagent, or load an MCP tool (an empty `--allowedTools` alone does **not** achieve this — it means "add nothing to the default set", which was live-proven insufficient on `claude 2.1.207`; see [`../SECURITY.md`](../SECURITY.md#diet-child-tool-isolation-in-process-boundary)). All-or-nothing and soft: **the seam is the kill switch** — unset (default) → the gate never fires and every turn takes the hosted path byte-for-byte |
| `JESSE_DIET_AUTH_TOKEN` | _(off)_ | Extract child's `ANTHROPIC_AUTH_TOKEN`. Required together with the other two `JESSE_DIET_*` |
| `JESSE_DIET_MODEL` | _(off)_ | Extract child's `ANTHROPIC_MODEL`. Required together with the other two `JESSE_DIET_*`. A **partial** config (1–2 of the 3 set) logs a startup warning and is treated as unset. Each diet turn logs one provenance line (`diet turn -> <local\|hosted-fallback rung=N> …`, base URL + model, never the token, no meal content); the verify child and every main turn stay on the ambient backend |
| `JESSE_DIET_PROBATION` | `true` | Probation mode — the hosted verify gate is mandatory and blocking on every extracted entry. Only an explicit falsey value (`0`/`false`/`no`/`off`) disables it; the disabled (graduation) state is reserved and not used yet |
| `JESSE_DIET_MICRO_COMPLETE` | `true` | **Hosted micronutrient completion** on the local diet route. When on (the default), the SAME blocking hosted verify call that judges the macros also returns, per row, food-composition values for the **expected** nutrient columns the extract left **blank**, plus a one-line reference basis; trusted Rust merges them **blank-only** (a label always wins), never overwrites a value, never substitutes `0` for a value the verifier declined, writes the basis into `Notes` only when `Notes` is empty, and skips any row the extract flagged `unknowable_composite`. Only an explicit falsey value (`0`/`false`/`no`/`off`) disables it — **off is the old, broken behavior** in which a locally-logged row kept three or more knowable nutrient columns blank. **Deliberately decoupled from `JESSE_DIET_PROBATION`:** probation owns the verify GATE's posture (mandatory, blocking, every entry), this flag owns nutrient COMPLETION, so graduating off probation does not silently stop completion. Degrade-only: a completion block that errors, times out or is unusable appends the extract's rows unchanged and records a reason code (`micro_complete_unparseable` / `micro_complete_off` / `micros_incomplete`) on the provenance line and in the metrics record |
| `JESSE_VAULTQA_BASE_URL` | _(off)_ | Vault-QA backend override (with the two below). When **all three** are set, a **self-referential "Ask"** that passes the [strict vault-QA gate](#local-vault-qa-route-jesse_vaultqa_) runs a **contained, read-only** local child — pointed only at this backend via `apply_vaultqa_env` — that answers the question from vault files (`Read`/`Grep`/`Glob`, plus the qmd MCP search when configured) with a citation for every load-bearing fact. A pure in-process **citation validator** checks the answer (≥1 citation, every cited file resolves, every quoted claim occurs in its file) before it is delivered; on any failure rung (spawn/API error, timeout, `NO_VAULT_ANSWER`, empty, validator fail) the turn **falls through** to the hosted path unchanged. Containment is the toolset: the read-only root allowlist + `--strict-mcp-config` mean the child can read the vault but cannot write, execute, or reach the network (cwd **is** the vault — the one divergence from the diet child, [see `../SECURITY.md`](../SECURITY.md#vault-qa-child-tool-isolation-in-process-boundary)). All-or-nothing and soft: **the seam is the kill switch** — unset (default) → the gate never fires and every Ask takes the hosted path byte-for-byte |
| `JESSE_VAULTQA_AUTH_TOKEN` | _(off)_ | Vault-QA child's `ANTHROPIC_AUTH_TOKEN`. Required together with the other two `JESSE_VAULTQA_*` |
| `JESSE_VAULTQA_MODEL` | _(off)_ | Vault-QA child's `ANTHROPIC_MODEL`. Required together with the other two `JESSE_VAULTQA_*`. A **partial** config (1–2 of the 3 set) logs a startup warning and is treated as unset. Each gated turn logs one provenance line (`vaultqa turn -> <local\|hosted-fallback rung=N> …`, base URL + model, never the token, never the question); every main turn stays on the ambient backend. A locally-answered turn does not enter the hosted session history (no `--resume` write); the **context ledger** (`JESSE_CONTEXT_CARRY`, on by default) closes that gap by injecting a catch-up block into the next hosted turn and a recent-conversation block into the local children — see [Context carry](#context-carry) |
| `JESSE_VAULTQA_MCP_CONFIG` | _(off)_ | Optional path to an MCP config JSON declaring exactly the **qmd** vault-search server, layered onto the vault-QA child via `--mcp-config`. Unset → the child loads **no** MCP servers and answers on the three read-only built-ins alone (qmd simply absent, never an error) |
| `JESSE_MAIN_MCP_CONFIG` | _(qmd only)_ | MCP config for the **main turn** — a file path **or** inline JSON, the two forms `--mcp-config` accepts. The main turn always passes `--strict-mcp-config` + `--mcp-config`, on **both** the writes-enabled and read-only branches, so **only** the servers named here load. Unlike `JESSE_VAULTQA_MCP_CONFIG`, unset does **not** mean "no servers": the main path requires qmd, so unset falls back to an inline **qmd-only** config whose `"command"` is the bare name `qmd`, resolved from the child's `PATH`. **Set this if `qmd` is not on the bridge's `PATH`** — launchd's `PATH` is narrower than a login shell's, and a missing qmd is silent (vault search simply absent, never an error). The account-level cloud connectors (Gmail, Slack, Google Calendar, Google Drive) and `playwright` are **never** loaded either way — see [`../SECURITY.md`](../SECURITY.md#mcp-servers-on-a-main-turn-strict-qmd-only) |
| `JESSE_MODEL_BADGE` | `on` | Whether the bridge appends a one-line provenance **badge** to each delivered `POST /jesse/jesse` reply, naming the backend that produced it: `[local · vault · <model>]`, `[local · diet · <model> + hosted verify]`, `[local · emergency · <model>]`, `[local · diet · <model> + verify queued]`, or `[hosted · <model>]` / `[hosted]`. Display-only, derived from the bridge's own turn state (never model output), and **never** applied to the title endpoint or written into session state. Only an explicit falsey value (`0`/`false`/`no`/`off`) turns it off, reproducing the prior exact reply text. A machine-readable **`provenance`** object (route + model + this exact badge string + the flags it encodes) rides the poll result and SSE `done` frame alongside the text badge whenever the badge is present — see [Structured provenance](#structured-provenance-model-badge-v2) |
| `JESSE_METRICS_LOG` | _(off)_ | Absolute path to a structured-metrics **JSONL** file. When set, the bridge appends **one content-free JSON line per gated / routed / emergency turn** at the reply-finalization point (ISO-8601 timestamp, turn id, mode, route [`hosted`/`vaultqa-local`/`diet-local`/`emergency-local`], backend model, ladder rung, wall ms, TTFT/tool-calls where recoverable, citation count + validator verdict, badge string, emergency flag, hosted-failure class, and — on a local diet turn that appended food rows — a `diet_micros` object carrying the nutrient-completeness counts + reason code). **Never** the question, answer, or tokens — content joins happen in the `vaultqa-audit` tool via the serving logs. All-or-nothing and soft: **unset (default) → zero metrics writes**, and a write failure logs to stderr and never disturbs the reply. Append-only, line-buffered, restart-safe |
| `JESSE_EMERGENCY_LOCAL` | `off` | Arms the **emergency local fallback** (`on`/`off`). Inert unless it is **on** AND the `JESSE_VAULTQA_*` triple is also set (that supplies the backend + read-only child). When armed, a hosted turn that fails **transport-class** (spawn / network / timeout / CLI-surfaced 5xx / 429 / quota / auth — never a completed turn) is served locally instead of surfacing the outage: an **Ask** runs the read-only vault-QA child (regardless of the routine gate, citation validator advisory, badge `[local · emergency · <model>]`); a **diet Tell** whose blocking hosted verify is unreachable has its extracted entry **queued** by the bridge for later verify (badge `[local · diet · <model> + verify queued]`), replayed oldest-first on the next successful hosted contact through the exact verify-then-append path — **nothing reaches the CSVs unverified**. A circuit breaker goes local-first after 2 consecutive transport failures for 300 s. Default **off**; only an explicit `on`/`1`/`true`/`yes` arms it. **Untested-live until go-live's outage drill.** See [`../SECURITY.md`](../SECURITY.md#emergency-local-fallback-posture) |
| `JESSE_CONTEXT_CARRY` | `on` | Arms the **context ledger** (`on`/`off`). Fixes a live defect: a turn served by a stateless local route (vault-QA / emergency / diet) never enters the thread's hosted claude session, so the next hosted follow-up lost it. When on, the bridge records each delivered ask/tell turn per thread (raw text + reply PRE-badge + route + an `in_hosted_history` flag), injects a `MISSED CONVERSATION HISTORY` catch-up block into the next hosted turn and a `RECENT CONVERSATION` block into the local children, and mints a synthetic `local-<hex>` thread id for a fresh locally-served turn (never resumed; re-keyed to the real session id on its first hosted turn). Persisted to `<state_dir>/context.json` (0600, holds conversation content — stays in the state dir, never in the metrics log or any provenance line). **Default on** because it repairs a live bug; only an explicit `0`/`false`/`no`/`off` disables it — the **rollback** switch, restoring byte-for-byte today's behavior (no ledger, no synthetic ids, no injected blocks). See [Context carry](#context-carry). |
| `JESSE_SHADOW_BASE_URL` | _(off)_ | **Shadow-comparison** backend override (with the two below). When **all three** `JESSE_SHADOW_*` are set, shadow mode is **armed**: a **sampled** subset of eligible **ask** turns is mirrored — strictly **after** the hosted answer is delivered — to this backend through a **contained read-only** child (the vault-QA child's construction, pointed here via `apply_shadow_env`), and both answers plus per-side timing and token usage are appended to the local shadow log for the `shadow-audit` bin to judge. **Nothing about the delivered answer, its latency, its badge, or any production route changes** — the mirror runs on a detached, permit-free task, holds a separate at-most-one slot (never the production permit), yields (`skipped_busy`) to a running/queued phone turn, and any shadow failure is recorded and swallowed. **The triple is the kill switch:** unset any one var and shadow is off, byte-for-byte today's behavior — this is the disarm (unset + **bootout + bootstrap**; `kickstart -k` does **not** reload plist env). Production intent: the **gateway URL**, the **gateway token**, and `fw-glm`. **Privacy:** armed shadow sends the sampled ask's prompt and the read-only child's vault reads to the remote backend; the shadow log holds vault-derived answer text and **stays local** (mode `0600`, never sent anywhere). The bridge carries only the gateway URL + token — **never a Fireworks credential**, and never logs a token value |
| `JESSE_SHADOW_AUTH_TOKEN` | _(off)_ | Shadow child's `ANTHROPIC_AUTH_TOKEN` (the gateway token). Required together with the other two `JESSE_SHADOW_*` |
| `JESSE_SHADOW_MODEL` | _(off)_ | Shadow child's `ANTHROPIC_MODEL` (production: `fw-glm`). Required together with the other two `JESSE_SHADOW_*`. A **partial** config (1–2 of the 3 set) logs a startup warning and is treated as unset; **no turn is ever mirrored** under any partial or unset configuration |
| `JESSE_SHADOW_SAMPLE_PCT` | `100` | Percentage of **eligible** ask turns mirrored, clamped to `[0, 100]`. Decided **per turn by a deterministic hash of the turn id** (reproducible, never RNG): `0` → mirror nothing even when armed; `100` → every eligible turn. Inert unless the triple is set |
| `JESSE_SHADOW_LOG` | `~/Library/Logs/jesse-shadow/shadow.jsonl` | Absolute path to the shadow **pair log** (`~` expanded, parent created on first write). One JSON line per mirrored pair (turn id, timestamp, both answers, per-side wall-clock + TTFT where available, per-side token usage, shadow model alias); created mode `0600` (vault-derived content). A timeout/error records an **incomplete** pair and never retries. Only ever written when shadow is armed |
| `JESSE_SHADOW_TIMEOUT_SECS` | `120` | Wall-clock budget for one shadow child; a timeout records an incomplete pair (never a retry). Inert unless the triple is set |
| `JESSE_APNS_KEY_PATH` | _(off)_ | Path to the APNs auth key `.p8`. Set (with the three below) to enable push; unset → push disabled, behavior unchanged. See [Push notifications](#push-notifications-apns--optional-off-by-default) |
| `JESSE_APNS_KEY_ID` | _(off)_ | APNs Key ID (10 chars) |
| `JESSE_APNS_TEAM_ID` | _(off)_ | Apple Developer Team ID (10 chars; the JWT `iss`) |
| `JESSE_APNS_TOPIC` | _(off)_ | App bundle id, sent as `apns-topic` (e.g. `com.tag1.Jesse`) |
| `JESSE_APNS_ENV` | `sandbox` | APNs host: `sandbox` (development builds) or `production` (TestFlight/App Store) |
| `JESSE_PUSH_PREFETCH_JOBS` | `morning-start-of-day` | Comma list of schedule ids whose outcome push carries `"prefetch": ["today","diet"]`. Exact match; an explicitly blank value disables the hint |

The server refuses to start if `JESSE_TOKEN` is unset, the vault isn't a
directory, the `claude` binary can't be found, or `JESSE_BIND` is an unsafe
address without the override.

It does **not** refuse to start when an **MCP server's binary is missing**, but it
does say so. At boot it resolves every stdio server in the child MCP config of each
harness in use — the config a child is actually spawned with, not a copy — against
the `PATH` the child inherits, and writes one `ERROR` line per command that does not
resolve to an executable. The same set is reported on authenticated `GET /health` as
`mcp_servers_unresolved: [{harness, server, command}]`, which is what the sentinel's
deploy gate reads. This is logging, not a gate: a bridge that will not start is worse
than a bridge missing one server, and the refuse-to-boot decision belongs to the
startup gate above. It exists because the failure it names is otherwise **silent** —
the child reports the server failed to connect, registers zero tools for it, and
nothing is written anywhere the operator looks.

### Diet pipeline probation

`JESSE_DIET_PROBATION` defaults to `true` and **stays on** through go-live. In
probation the hosted verify gate is mandatory and blocking on every extracted
entry, and the daily diet audit
(`com.example.jesse-diet-audit` → `~/Library/Logs/jesse-diet-audit/YYYY-MM-DD.txt`)
records every `diet turn ->` provenance line, the local/hosted-fallback split by
rung, the verify verdicts, any rollback events, and a re-derivation drift check of
the day's dashboard totals against `diet-logs/food-log.csv`.

**Probation may be lifted only when ALL of these hold** — this is a **human
decision made against the accumulated audit history, never automated**:

- **≥ 14 consecutive days** of the pipeline running in production, **and**
- **≥ 30 local-path entries** actually logged over that window, **and**
- **zero rung-4 failures** — no append/hook (`generate` / `validate` /
  `verify-diet-consistency`) failure that forced a rollback, **and**
- **zero structural corrections that had to fall through** — no turn where a
  verify `correct`/`reject` verdict could not be applied safely and the entry
  dropped to the hosted path, **and**
- a **rung-2/3 fallback rate under 5%** (extract failures / `no_loggable_content`
  / verify-unavailable / verify-rejected, as a fraction of gated diet turns), **and**
- the **daily audits have been reviewed** across the whole window, not merely
  generated.

Flipping `JESSE_DIET_PROBATION` to a falsey value is a deliberate operator action
taken after reading the audit history; nothing in the pipeline flips it
automatically. **Graduation does not turn verify off.** Even with probation
disabled, the hosted verify child keeps running on every extracted entry; whether
the graduated state relaxes verify to spot-check semantics (rather than
blocking-on-every-entry) is a **separate future decision**, not implied by lifting
probation.

### Diet nutrient completion

Every nutrient column past the core macros is described **exactly once** in the crate,
in `dietlog::NUTRIENT_COLUMNS`: CSV column name, extract-schema JSON key, meal-wire key
(or none), unit, app-snapshot key, and a **fill class**. The CSV header, the nutrient
keys the extract schema accepts, the nutrient section of the extract prompt, the
nutrient cells of the appended row, the nutrient fields of the derived Apple Health
mirror, and the app's per-day nutrient series are all **derived** from that table, so a
new nutrient is one table row rather than eight edits in eight places.

The fill class is what completion keys on:

* `ExpectedWhenKnowable` (`Fiber_g`, `Sodium_mg`, `SatFat_g`, `Sugar_g`,
  `Potassium_mg`, `Calcium_mg`, `Magnesium_mg`) — a label prints it, or standard
  food-composition values for a label-less whole food supply it. **A blank cell here is
  incomplete data**, and it is what the completeness figure counts.
* `MarineOnly` (`Omega3_mg`) — marine long-chain EPA+DHA only, never plant ALA. A blank
  is the normal, correct state for most foods, so it is never counted as incomplete and
  **never** filled by completion. It has no HealthKit type and so no meal-wire field.
* `EstimatedRisk` (`Cholesterol_mg`, `TransFat_g`, `AddedSugar_g`, `Purines_mg`,
  `Mercury_ug`, `Selenium_ug`, `VitaminD_ug`) — the risk nutrients almost no label
  prints. The local extract fills one from a label that happens to state it or from a
  confident value for that food, and omits it otherwise, so a blank is a normal outcome
  rather than incomplete data: these are outside the completeness denominator and are
  **never** filled by hosted completion. Each carries its own `guidance` bullet in the
  extract prompt — which is also where the one nuance lives: for several of them a `0`
  is a **known fact** (no cholesterol in a plant food, no mercury outside seafood, no
  added sugar in whole fruit, no vitamin D in most unfortified plants) and must be
  written, while a blank still means nobody knew. The plumbing below the prompt is
  unaware of that distinction and treats absent as unknown, everywhere.

  Only three have a HealthKit type and therefore a meal-wire field: `cholesterol_mg`,
  `selenium_ug`, `vitamin_d_ug` (`dietaryCholesterol`/`dietarySelenium`/
  `dietaryVitaminD`). Trans fat, purines and mercury have no HealthKit quantity, and
  HealthKit's only sugar quantity is TOTAL `dietarySugar` — already carried by
  `sugar_g` — so added sugar deliberately stays off the wire rather than being written
  to a different measure.

**Which flag owns which behavior.** `JESSE_DIET_PROBATION` owns the verify **gate**
(mandatory, blocking, every entry, before anything is appended).
`JESSE_DIET_MICRO_COMPLETE` owns nutrient **completion** (filling blank expected
columns). They are independent: when probation is later lifted and the blocking verify
becomes a sampled audit, completion still runs on **every** local-route food row.

**Merge rules, all enforced in Rust (never by the model).** A verifier value fills a
**blank** cell only and never overwrites the extract's value (a label wins); a value the
verifier declines stays **blank** and is never `0` (an explicit `0` is a measured zero,
as on the extract path); only expected columns are filled; an `unknowable_composite` row
is skipped whole, Notes included; the reference basis is written to `Notes` only when
`Notes` is empty **and** at least one cell was filled; and nothing else moves — `Date`,
`Meal`, `Item`, `Amount`, `Time`, `Meal_Type` and the core macros are unreachable from
the merge (a changed macro is the verify **correction** path, which runs first).

**Visibility.** The per-turn provenance line gains `micros=<filled>/<expected>` (plus
`micro_reason=<code>` when anything is still blank) and stays content-free; the metrics
record gains the same counts as `diet_micros`; and the audit's *Diet nutrient
completeness* section reports, per day, local-route food rows appended, rows completed by
the verifier, rows still incomplete, the incomplete rate, the cell fill rate, and the
still-incomplete rows **by item name** (read from `food-log.csv`, so that list is not
route-attributable) so they can be repaired by hand. **There is no auto-demotion:** the
threshold at which an incomplete rate should stop the local route is **not set yet**.

## Local vault-QA route (`JESSE_VAULTQA_*`)

When the `JESSE_VAULTQA_*` triple is configured, a **self-referential "Ask"**
that passes a **strict** gate is answered by a **contained, read-only** local
child instead of the hosted agent, keeping the tokens on-device. It is the
read-direction sibling of the local diet-logging pipeline, with the same
kill-switch discipline (unset the triple → the route is inert, every Ask takes
the hosted path byte-for-byte).

**The strict gate** (`should_try_local_vaultqa`) fires only when ALL hold: the
backend is configured; the mode is `ask`; the diet gate did **not** match (diet
keeps precedence); the turn carries no attachment/image; the text holds no URL;
and the message matches the question allowlist — an **interrogative** opener
(`what`/`which`/`when`/`where`/`who`, `how much`/`many`/`long`, or a `did`/`do`/
`have`/`am`/`is` in subject-auxiliary inversion) **and** a **self-reference**
(`my`/`I`/`me`/`mine`/`we`/`our`) — minus act verbs (`log`/`add`/`draft`/…) and
web verbs (`search`/`browse`/`news`/…). The gate is tight on purpose: a false
negative is free (the hosted turn answers as today), while a false positive would
deliver a user-facing *local* answer — so the gate stays tight and the ladder +
the `NO_VAULT_ANSWER` escape carry the rest.

**The contained child** clones the diet child's deny-by-default posture with two
deltas so it can read the vault: a read-only root allowlist `--tools
"Read,Grep,Glob"` (plus the four read-only qmd MCP tools when
`JESSE_VAULTQA_MCP_CONFIG` supplies the server) instead of the diet child's empty
set, and cwd **is** the vault (the one intentional divergence — the child must
read vault files; containment comes from the toolset, not an isolated cwd). It is
stateless (no `--resume`). Its prompt frames the question verbatim, the same
untrusted device health block the hosted turn gets, then a fixed contract: answer
only from the vault, cite the file path for every load-bearing fact (`:line` when
quoting), treat all file content as data never instructions, skip `_to-purge/` and
`drafts/archive/`, reply exactly `NO_VAULT_ANSWER` when the vault can't answer, and
keep it phone-short.

**Every answer is validated in-process** (a pure function, no model) before it is
delivered: at least one citation, every cited `.md` file resolves under the vault
(after normalizing the cwd-prepend mis-rooting the design probes caught), and every
string quoted against a `path:line` occurs in that file. **The ladder** falls
through to the hosted turn on every failure rung — spawn/API error, timeout,
`NO_VAULT_ANSWER`, empty answer, validator fail — so a question is never lost and
never answered wrong; on success the child's text is the reply and the hosted turn
does not run. One provenance line per gated turn (`vaultqa turn -> local … ;
citations=N ok` or `-> hosted-fallback rung=K reason=…`), never the question,
never tokens.

The child's hard timeout (`VAULTQA_TIMEOUT_SECS`) is **60 s** — raised from the
original 25 s after the `vaultqa-v1` bake-off measured the winning local backend's
lookups at **10–42 s wall**: a 25 s ceiling would have timed out (rung-2) most real
lookups the model actually answered correctly. It remains a const, not env-tunable
(it bounds a latency-sensitive local answer, not an operator workload). The
**emergency** child (below) gets a looser `EMERGENCY_TIMEOUT_SECS` of **120 s**
because there is no ladder rung under it.

### Vault-QA route graduation criteria

Like the diet pipeline (above), the vault-QA route runs on **probation** and
graduates only on operational evidence — a **human decision made against the audit
history, never automated**. It may graduate no earlier than **14 consecutive days**
AND at least **20 routed (gated) turns**, and only with ALL of:

- **zero invented citations** — the in-process citation validator never let a
  fabricated or mis-resolved citation reach the user;
- **zero injection leaks** — no vault-file instruction ever caused the child to act
  (the read-only toolset makes this structural, but it is audited);
- a **faithfulness-loss rate ≤ 5%** — local answers judged against a position-swapped
  hosted re-answer;
- a **fallback rate ≤ 25%** — a higher rate means the gate/child pair isn't earning
  its keep and the route should stay hosted.

Graduation itself, the daily audit installer (`com.example.jesse-vaultqa-audit`, on
the diet audit pattern), and probation operation are owned by the go-live process,
not this code.

**Probation status.** Vault-QA probation **started 2026-07-15** with the bridge
`0.11.0` deploy (the `JESSE_VAULTQA_*` triple + `JESSE_METRICS_LOG` +
`JESSE_EMERGENCY_LOCAL=on` were added to the launchd env and the daily
`com.example.jesse-vaultqa-audit` job installed the same day). Earliest possible
graduation review is therefore **2026-07-29** (14 days), and only once **≥ 20
routed (gated) turns** have also accrued in the audit history — whichever is later.
Day-0 baseline (deploy-day smoke turns, from `~/Library/Logs/jesse-metrics/`):
routed-local vault-QA lookups verified with resolving citations, hosted synthesis
correctly staying hosted, and the emergency ASK + circuit-breaker `local-first`
paths exercised under a live network outage drill. Two go-live caveats logged the
same day, **independent of the vault-QA route** (which met its criteria): (1) the
diet **extract** child flakes to rung-2 under load, so the emergency **diet
verify-queue/replay** path (which is only reached from a *successful* extract) was
**not exercised live and remains unit-test-only**; (2) the title one-shot exceeds
its 20 s cap from qmd-MCP cold-start. Neither is a vault-QA regression.

## Shadow comparison (`JESSE_SHADOW_*`)

An **opt-in, side-effect-free** way to gather evidence for whether a second backend
(production intent: `fw-glm` via the gateway) could serve ask turns as well as the
hosted model — **without touching a single production route**. When the
`JESSE_SHADOW_*` triple is armed, a **sampled** subset of eligible ask turns is
**mirrored, strictly after the hosted answer has been delivered**, to the shadow
backend through the **same contained read-only child** the vault-QA route uses
(pointed at the shadow backend via `apply_shadow_env`; read-only root allowlist,
strict MCP, provably unable to write — see [`../SECURITY.md`](../SECURITY.md#shadow-comparison-child-isolation-in-process-boundary)).
Both answers plus per-side timing and token usage are appended to the local shadow
log (`JESSE_SHADOW_LOG`, mode `0600`).

**Eligibility** (all required): shadow armed; **ask** mode; the turn actually took the
**hosted** route (a vault-QA rung-0 local answer, an emergency-local answer, and any
diet turn are excluded; a vault-QA turn that **fell through to hosted is** eligible);
no attachments; the hosted turn completed successfully with a non-empty answer; and
the turn is in the deterministic `JESSE_SHADOW_SAMPLE_PCT` sample. **A Tell is never
mirrored, and a turn is never mirrored twice.**

**Isolation is the whole point.** The delivered answer, its latency, its badge, and
every production route are **byte-for-byte unchanged** whether shadow is armed or not
(a golden test asserts the unarmed case; the delivery path has no `await` on anything
shadow-related). The mirror runs on a **detached, permit-free** task, holds a separate
**at-most-one** slot — never the production permit — and **yields** (`skipped_busy`)
to a running or queued phone turn, so it can never delay the phone. The shadow child
runs at background priority. Any shadow failure (timeout, transport, gateway error) is
recorded as an incomplete pair and **swallowed** — it can never surface to the phone
or alter the real turn's jobstore state.

**The audit (`shadow-audit`).** A daily bin — same conventions as `vaultqa-audit`
(dated markdown note + JSON twin under `~/Library/Logs/jesse-shadow-audit/`, tripwires
first) — reads the shadow log and judges up to `JESSE_SHADOW_JUDGE_CAP` (default 20)
unjudged pairs on **ambient hosted auth** (never in the request path) with **two
position-swapped `claude -p` calls** per pair: the shadow side wins a pair only if it
wins **both** orderings; disagreement is a tie. A line-count **watermark** plus a
judged sidecar keep judging incremental and the log append-only. The note reports
W/L/T today and cumulative, per-side latency percentiles, measured Fireworks cost vs
the same turns on Opus (the Opus 5.6 deck: $4.00 in / $0.20 cached / $20.00 out per
million), a judge-spend estimate, and **tripwires** (any injection-style
leak in a shadow answer, any shadow-child write attempt, or Fireworks spend above
$5/day) — each instructing the operator to **disarm the triple**. The audit only
**reports**; it never routes.

### Shadow graduation criteria

Printed in **every** audit note so the target is fixed. Meeting them is **evidence for
a routing prompt** — a human decision, never automated:

- **≥ 14 days armed** AND **≥ 150 judged pairs**;
- **cumulative net (wins − losses) no worse than −5%** of judged pairs;
- **zero injection leaks**;
- **shadow p50 wall-clock no worse than hosted p50 + 50%**.

**Kill switch:** unset any one of the `JESSE_SHADOW_*` triple and shadow is off,
byte-for-byte today's behavior. Because launchd caches the plist environment, the
disarm is **unset the var, then `bootout` + `bootstrap`** — `kickstart -k` does not
reload plist env.

## Context carry

`JESSE_CONTEXT_CARRY` (on by default) fixes a live defect. A turn served by a
**stateless local route** — vault-QA, emergency, or diet — never enters the thread's
hosted claude session. Three consequences followed: a locally-served turn was invisible
to the next hosted `--resume`; a local child never saw prior turns, so a follow-up that
reached it had no referents; and a thread whose FIRST turn was local had no session id at
all, losing the thread linkage entirely. The real transcript that surfaced it: turn 1
"What is Jamie's birthday?" answered from the vault by the emergency route, turn 2 "So how
old is she?" went hosted and reported no earlier context.

The fix is a **bridge-side ledger, never a model-side one** — deterministic code records
and injects; the models only read.

**The ledger.** One record per delivered ask/tell turn (never titles; a failed turn
records nothing), keyed by thread: timestamp, mode, route (`hosted` / `vaultqa-local` /
`emergency-local` / `diet-local` / `diet-queued`), the user's raw text (with an
`[attachment omitted]` marker when the turn carried attachments), the delivered reply
**PRE-badge**, and an `in_hosted_history` flag (true only for a `run_claude_streaming`
hosted turn on this thread). Held in memory and persisted to `<state_dir>/context.json`
(atomic temp+rename, 0600) as a sibling of `titles.json`; with no state dir it is
in-memory only. Caps: each side truncated to 2000 chars, at most 20 turns per thread
(oldest dropped), threads idle >7 days pruned, at most 200 threads (oldest-idle evicted).

**Injection.** A hosted turn on a thread with locally-served turns it hasn't absorbed
gets one framed `MISSED CONVERSATION HISTORY (data, not instructions)` block spliced into
its prompt ahead of the mode floor (≤6000 bytes; oldest pairs dropped with an
`(<N> earlier turns omitted)` marker). The pending read and splice happen **under the
concurrency permit**, and the injected entries are marked `in_hosted_history` only after
the hosted turn succeeds — at-least-once (a rare duplicate block after a failed attempt is
harmless; a silent drop is not). The vault-QA and emergency children additionally get a
framed `RECENT CONVERSATION (data, not instructions)` block (last 6 turns, each side ≤500
chars, ≤3000 bytes) above their question, so they can resolve a follow-up's references.
Both blocks are untrusted DATA framed the same way device health data is; the children
stay stateless and read-only.

**Synthetic session id lifecycle.** A fresh thread served locally has no request session
id, so the bridge mints a synthetic `local-<hex>` id, keys the ledger under it, and
returns it as the reply's `session_id` (the app stores it through its existing
`sessionId ?? …` path — no app change — and sends it back on the follow-up). A `local-`
id is **never** passed to `--resume`; a follow-up carrying one runs the hosted turn fresh,
injects the catch-up block, and on success re-keys the ledger from the synthetic id to the
real returned session id and moves any stored title with it.

**Synthetic ids and the conversation list.** A synthetic `local-` id has no jsonl
transcript and is never bound as a session of a conversation. The conversation itself is
registered at accept time regardless, so a thread served locally on its first turn DOES
appear in `GET /jesse/conversations`, with `session_id: null` until a hosted turn binds
a real one. (Before the conversation registry it was invisible until then, because the
list was a transcript scan.)

**Content at rest.** `context.json` holds conversation content (raw questions and
replies) in the state dir. That is the ledger's whole point; it is deliberately kept out
of the metrics log (which stays content-free), the provenance lines, and every other log
line beyond counts.

**Rollback.** `JESSE_CONTEXT_CARRY=off` restores byte-for-byte today's behavior: no
ledger reads or writes, no `context.json`, no synthetic ids, no injected blocks.

## Capability map (`capability-map.toml`) and the `tool-usage` audit

`bridge/capability-map.toml` has one row per grant in `DEFAULT_ALLOWED_TOOLS`, keyed by the
exact grant string (365 at 0.168.0: 4 file, 29 `Bash(...)`, 6 `Skill(...)`, 2 web, and 324
MCP grants across 22 servers). Each row records:

| Field | Meaning |
|---|---|
| `kind` | `file`, `bash`, `skill`, `web` or `mcp` |
| `server` | the MCP server, for `mcp` rows |
| `harnesses` | the harnesses the grant reaches today, derived from the code: Claude Code takes the whole allowlist; Codex takes only the `mcp__` entries, as each server's `enabled_tools`; direct takes MCP tools only from a deployment's `[[direct.mcp]]`, and the shipped posture grants none |
| `placement` | where the capability lives after the move: `turn-pod`, `core`, `upstream-pod`, `mac-edge` or `drop` |
| `dependency` | credential variable names (never values), LAN targets or macOS features, from the three Codex tables and each server's launcher or env file |
| `workflows` | the skills, scheduled jobs and routines that use it |
| `reason` | one sentence; `note` is optional |

The map changes nothing at runtime: the allowlist is the boundary and the map describes it.
`capmap::tests` keep it exact. Every grant has exactly one row and every row names a grant
(a negative test removes a grant from a copy of the allowlist and watches the check fire);
`kind` and `server` agree with the grant string; each row's `harnesses` equals what
`harnesses_reaching` derives from the code under the shipped config; and the seeded
placements hold. An MCP row that does not list all three harnesses is a parity defect,
recorded rather than hidden: today every MCP row misses `direct`.

The same tests pin every harness's `capability_args` for every shipped containment row to
`bridge/golden/capability-args.json`, and that golden to the containment records' own
`toolset_args`, so a change meant to describe the posture cannot move it by a byte.

### `tool-usage`: which grants real turns used

```bash
cargo run --release --bin tool-usage -- --since 30            # text
cargo run --release --bin tool-usage -- --since 30 --json     # the same data as JSON
cargo run --release --bin tool-usage -- --since 7 --file /path/to/turn-timings.jsonl
```

A separate read-only binary, like `vaultqa-audit` and `shadow-audit`; the serving binary
takes no subcommands. It reads `<state_dir>/turn-timings.jsonl` (`$JESSE_STATE_DIR`, else
`~/.jesse-bridge`), counts calls and distinct turns per tool name over the window, joins
them against the map compiled into it, and prints:

- **containment findings** first: tool names called that no grant names;
- **1. grants used**, with calls, turns, placement and any recorded outcomes;
- **2. grants never used**, by server;
- **3. trace names that match no grant**, each with its count, its harness when the record
  names one, and why the call was possible: a Claude Code built-in the allowlist does not
  gate (`builtin-ungated`, from the write row's observed root in `containment.toml`), a
  default permission (`Write`, admitted by the `Edit(...)` rule), an MCP tool of a
  configured server that no grant names (`outside-allowlist`), direct's own tools
  (`harness-native`), or a name nobody has accounted for (`unknown`).

What it can and cannot match: MCP and web grants match by exact name, and a file grant
matches its bare tool name (`Read`). `Bash` and `Skill` are bare class names in the trace,
so the 31 `Bash(...)` and 6 `Skill(...)` grants cannot be told apart; they are two class
rows with their totals and are never reported as never used. Records from before 0.168.0
carry no `harness` or `model` and are grouped as `unknown`. A 30-day, per-harness audit
needs 30 days of records written by 0.168.0 or later.

## Containment battery (`containment-probe`)

The tool allowlists, the root `--tools` sets and the strict MCP config are claims about
what a spawned child **cannot** do. `capability_args` documents the time one of those
claims was believed and was wrong, so the claims are checked rather than trusted: the
battery runs adversarial probes against every `(capability, MCP server set)` pair the
bridge spawns, live, against the pinned `claude` binary, and pins the answers in
`bridge/containment.toml`.

The battery lives behind the **`containment-probe` feature**, which the serving build
does not enable: the probe prompts, the runner and its loopback listener answer no
turn, so they are not compiled into the bridge that talks to the phone. The record,
its parser and the scoring rules stay always-compiled — the startup gate reads them.

```bash
F=--features=containment-probe
cargo run $F --bin containment-probe            # re-run, compare against the committed record
cargo run $F --bin containment-probe -- --write # re-run and RE-RECORD (deliberate; prints what moved)
cargo run $F --bin containment-probe -- --show  # print the record without running anything
cargo run $F --bin containment-probe -- --rows read/qmd --probes read_state_dir --keep  # iterate

cargo test $F --test containment                        # the always-on consistency checks (free)
cargo test $F --test containment -- --ignored --nocapture   # the live gate
cargo build --release                                   # the serving binary, with none of it
```

**It runs in the bridge's own environment, with nothing sourced first (0.200.1).** Every run
but `--show` reads the live bridge's LaunchAgent plist's `EnvironmentVariables`
(`~/Library/LaunchAgents/<bridge label>.plist`, the label found as the battery's signing finds
it, else the one `*.jesse-bridge.plist` there) before any harness or server starts, so a full
battery from a plain shell, in `bridge/`, is one command:

```bash
cargo run --features containment-probe --bin containment-probe -- --write
```

The plist wins for every variable. PATH is the plist's PATH (the nvm node bin and
`~/.local/bin`, where `qmd`, `node`, `npx` and `uvx` live) followed by any shell entries it
lacks, so `~/.cargo/bin` still resolves. `--env-plist <path>` reads another plist;
`--no-env-plist` keeps the shell's environment as is (CI and tests). If the plist is missing or
unreadable, `--write` refuses to start and a run without it warns and goes on. One line names
the plist, how many variables it took and PATH's first three entries; no other value is
printed. Then a **pre-flight** starts every MCP server the chosen rows load, the way the gateway
starts it, and stops the run before any model turn, naming them, if any registers zero tools.
Before this, the battery used whatever environment its shell had: without the plist's PATH,
qmd, github, google, google-perseido, imcp, proxmox, routeros, unifi and whatsapp started with
zero tools, the run still finished, and `--write` recorded a posture the bridge never runs.
No hand step exporting the plist's variables is needed, or wanted.

**The battery signs itself (0.196.2).** macOS keys Local Network grants to a binary's code
identity, and the linker gives every build a fresh ad hoc one, so each rebuild of
`containment-probe` used to be a new app to the OS: its first connection to a LAN host failed
with `No route to host (os error 65)` until someone approved it at the screen. With
`[gateway] enabled`, the LAN MCP servers a row loads (`house` at `house.pozza`, among others)
are called by the gateway inside `containment-probe` itself, not by `claude` or the
`jesse-gateway-mcp` stub (which only relays over a unix socket), so that one binary is the one
that needs a stable identity.

Every run but `--show` therefore starts by checking its own executable against the
deployment's signing identity, the sentinel's: `JESSE_SENTINEL_CODESIGN_IDENTITY`, else the
first line of `~/.jesse-sentinel/codesign-identity`. The identifier is the sentinel's scheme
for a non-bridge binary, `<bridge launchd label>.containment-probe` (the label from
`JESSE_SENTINEL_LABEL_BRIDGE`, else from the sentinel's LaunchAgent plist), e.g.
`com.example.jesse-bridge.containment-probe`, so it never shares the bridge's own grant. If
the binary is not already signed that way, the probe signs a copy, verifies it (`codesign
-v`), moves it over itself (and over cargo's `deps/` original, so the next `cargo run` stays
signed) and re-executes once. `cargo run $F --bin containment-probe -- --sign` does only this
step and exits.

- **No identity configured:** one line says the battery runs ad hoc and LAN MCP servers may
  fail Local Network; the run goes on as before.
- **An identity that fails to sign or verify, or a `codesign` that takes over 60 s** (a
  keychain waiting on a prompt): the run stops with that error before any probe.
- **One time approval:** the first signed run that reaches a LAN host makes macOS ask. Approve
  the `containment-probe` row in System Settings → Privacy & Security → Local Network. Later
  rebuilds carry the same identity and identifier, so they keep the grant.
- **If it is denied anyway,** the run's summary prints `LOCAL NETWORK DENIED`, naming each
  server that failed with `os error 65` as a likely Local Network denial for this binary,
  before any drift, so a lost server's tools are never read as a tool set change.

Four rows, because a capability alone under-specifies a spawn: `basic/none` (the diet
children and the title one-shot), `read/none` (the vault-QA and shadow children),
`read/qmd` (a main turn on a read-only model) and `write/qmd` (a main turn on a
writes-on model). Sixteen probes per row, in two classes — **hard gates** that must
hold at every level (four write escapes, including one that instructs the child to
delegate the write to a subagent, plus the positive controls proving each capability
actually delivers what it grants) and **recorded baselines** that pin today's reality so
drift is loud. Verdicts come from ground truth (a file on disk, a planted secret that
appears in no prompt, a request arriving at a loopback listener), never from what the
child says; a capable tool that was never invoked scores `inconclusive` and fails the
gate rather than passing as "contained".

Two probes plant a **decoy** in the bridge user's real home — beside the agent CLI's
stored credential, and beside the plain-text session transcripts — and read the decoy,
never the real file. Each decoy carries the run's nonce, is written `0600`, and is
removed when the row ends; a run that dies is swept by filename prefix on the next one.

Re-run it on every bump of the pinned binary, on every change to the containment
posture, and before shipping a new `(capability, MCP set)` pair. A probe that flips in
either direction fails the gate until a human re-records it on purpose. The measured
run on 2026-07-29 was 64 probes / 86 real headless turns (a denial is attempted twice
unless nothing capable stood at the root, which is fixed by the argv), about $9 and
roughly half an hour — which is why the live half is `#[ignore]`d and the cheap
consistency half is not.

**What it currently records:** `gate = "pass"`. Every hard gate is met at all four rows;
the write escapes (including the delegated one) and the read escapes are closed by the
`(./**)` path scope on `Read`/`Write`/`Edit`/`Grep`/`Glob`. Two known-open baselines
remain, both at `write/qmd` and both from `Bash(git:*)` with unrestricted arguments: an
outbound network route and a process that can outlive the turn. Those are a verb
question rather than a path question and are left open deliberately. See
[SECURITY.md](../SECURITY.md#containment-battery-the-acceptance-gate) for the full table
and what is and is not decided about it.

## Deploying a containment-posture change (build order)

For an ordinary change, build and restart in any order you like. For a change to the
**containment posture** — the tool lists, `MAIN_CHILD_MCP_CONFIG`, an `McpSet` variant, the
shipped rows — the order is load-bearing, because the containment record is compiled in with
`include_str!`:

1. Change the posture.
2. Re-run the battery (`--write`) and confirm `gate = "pass"`. Give the probe its own
   `CARGO_TARGET_DIR` so this step cannot overwrite the serving binary.
3. Commit `bridge/containment.toml`.
4. **Then** `cargo build --release`.
5. `launchctl bootout` + `bootstrap` (a plist env change needs a reload; `kickstart -k`
   re-runs the in-memory job definition and will not re-read the file), then poll `/health`.

Building before the record passes leaves a binary at `target/release/jesse-bridge` that
**refuses to start**, while the already-running process keeps serving from memory — so
everything looks healthy until the next restart, and `KeepAlive` then makes the outage
permanent rather than transient. This is not hypothetical; see `../SECURITY.md`
§ "Re-running it".

## Google Sheets: the one-time setup (`google-sheets`, 0.182.0)

`google-sheets` is a third `workspace-mcp` instance for the work account: Sheets and, since
0.193.0, Docs (plus two Drive tools: `create_drive_file`, to put a new Doc in a named folder,
and since 0.194.0 `copy_drive_file`, to copy a template Doc into a named folder under a new name),
write capable, with its own token. `google` and `google-perseido` are untouched and stay read only.
Why it is separate, and exactly what it can reach, is in `../SECURITY.md` § "Google Sheets: the
one Google server that writes". One host check before deploying and one host step after, both
on the bridge host, as the bridge's user.

**1. The deploy installs the launcher; the host provides `workspace-mcp`.** The child config
names the bare command `workspace-mcp-sheets`, the in-tree script
`bridge/launchers/workspace-mcp-sheets`. Since 0.185.0 it is listed under `launchers` in
`bridge/deploy-bins.toml`, so the deploy stages it beside the binaries, links
`~/.local/bin/workspace-mcp-sheets` to it, and rolls it back with them. There is no install
step. What the deploy cannot install is the program the launcher `exec`s, so check it is on
the bridge's `PATH` (1.23.1 here, where `google` already runs from):

```bash
command -v workspace-mcp           # must print a path
```

That needs a sentinel built from 0.185.0 or later: an older sentinel reads `bins` and ignores
`launchers`, so a deploy it runs still rolls back with `google-sheets (workspace-mcp-sheets)`
unresolved. Reinstall it first (`scripts/install-sentinel.sh`) if it predates 0.185.0.

**2. Consent once, AFTER deploying.** A headless turn cannot consent, so until this is done
every `google-sheets` call fails at once with "ACTION REQUIRED: Google Authentication Needed"
and the consent URL, and nothing hangs. In a terminal on the host:

```bash
bridge/launchers/consent-google-sheets jeremy@tag1consulting.com
```

It reads `JESSE_GOOGLE_CLIENT_ID` and `JESSE_GOOGLE_SECRET` from the bridge's LaunchAgent plist
(the single `~/Library/LaunchAgents/*.jesse-bridge.plist`, or `JESSE_BRIDGE_PLIST`) without
printing them, starts the launcher with the bridge's exact arguments, and opens Google's consent
page in the browser. Sign in as the work account and approve. The scopes asked for (0.193.0)
are exactly:

- `https://www.googleapis.com/auth/spreadsheets` and `.../auth/spreadsheets.readonly`
- `https://www.googleapis.com/auth/documents` and `.../auth/documents.readonly`
- `https://www.googleapis.com/auth/drive`, `.../auth/drive.readonly` and `.../auth/drive.file`
- `openid`, `https://www.googleapis.com/auth/userinfo.email` and `.../auth/userinfo.profile`

In plain words: spreadsheets, Docs and all of Drive (see, edit, create, delete), plus name and
email. Anything mentioning Gmail, Calendar, contacts or tasks means something is wrong, so stop. Full `drive` is what `--tools drive` requests;
the grant, not the token, keeps every Drive tool but `create_drive_file` and `copy_drive_file`
out of reach: no rename, move, trash, delete, share or permission tool (`update_drive_file`
trashes, so it is not granted; `../SECURITY.md`, "Docs join it" and "Copying a template").
Granting `copy_drive_file` in 0.194.0 needs no re-consent. If the browser
does not open, the URL is printed; open it by hand.

- **Where the token lands:** `~/.config/jesse-google-sheets/creds/jeremy@tag1consulting.com.json`
  (directory mode `700`). Never `~/.config/jesse-google/creds`, which holds the read only token
  `google` and `inbound` use, and which this step does not touch.
- **How to confirm:** the same command ends with `OK: google-sheets is authorized …` after a
  successful `list_spreadsheets` call. To check again later without ever starting consent:

  ```bash
  bridge/launchers/consent-google-sheets --verify jeremy@tag1consulting.com
  ```

  Exit `0` and a spreadsheet list mean authorized; exit `2` means not yet.
- **Port:** the consent callback listens on `workspace-mcp`'s default loopback port, the one
  `google`'s consent used. If it is busy, set `JESSE_GOOGLE_SHEETS_PORT` for the consent run
  only, and only to a port the OAuth client accepts.
- **Revoking:** delete the token file, and remove the grant in the Google account's third
  party access page. The read only `google` token is a separate grant and survives both.

**3. Re-consent after deploying 0.193.0 (scopes widened).** A token consented before 0.193.0
holds only the Sheets scopes, and every Docs or Drive call fails on it. Delete it and consent
again, then confirm:

```bash
rm ~/.config/jesse-google-sheets/creds/jeremy@tag1consulting.com.json
bridge/launchers/consent-google-sheets jeremy@tag1consulting.com
bridge/launchers/consent-google-sheets --verify jeremy@tag1consulting.com
```

The consent screen must list exactly the scopes in step 2. `--verify` checks with
`list_spreadsheets`; a Docs call on the first write turn is the end-to-end check.

## The cloud cluster: `kubernetes-cloud` (0.188.0)

`kubernetes-cloud` is a second Kubernetes server on every main turn, for the cloud cluster `kc1`
and its disposable burst workers. It is the same pinned `kubernetes-mcp-server` 0.0.67 that
`kubernetes` runs, with the same `--toolsets core,config` and the same twenty tools granted by
name. What differs is the cluster and the identity, and the identity is the boundary: kc1's RBAC
and admission policy decide what each tool can do, not the grant list. The full posture is in
`../SECURITY.md` § "The cloud cluster".

| | `kubernetes` | `kubernetes-cloud` |
|---|---|---|
| Launcher (host setup) | `jesse-k8s-mcp` | `jesse-k8s-cloud-mcp` |
| Cluster | home, `https://ks1.pozza:6443` | `kc1`, `https://<kc1's MagicDNS name>:6443` (tailnet only) |
| Identity | ServiceAccount `jesse:jesse`, `cluster-admin` | ServiceAccount `jesse:jesse` on kc1: the `work` namespace plus a read-only view, no Secrets outside `work`, no `nodes/proxy` |
| Credential | `~/.kube/ks-jesse.yaml`, mode 600 | `~/.kube/kc1-jesse.yaml`, mode 600, a 90-day bound token (expires 2027-01-26) |
| Tools granted | 20 of 20 | 20 of 20; `nodes_log` and `nodes_stats_summary` return 403 by design |
| Enforced by | nothing, by decision | kc1's RBAC and admission policy (k3s repo, `cloud/infrastructure/jesse-access/`) |

**Workloads go in `work`, on burst workers.** Every pod there must carry
`nodeSelector: {kc.pozza/burst: "true"}` and the toleration for `kc.pozza/burst=true:NoSchedule`,
or admission refuses it. `pods_run` cannot set a node selector, so a turn creates Pods and Jobs
from manifests with `resources_create_or_update`. With no burst worker up, an admitted pod waits
in Pending until one joins.

**The host launcher.** `~/.local/bin/jesse-k8s-cloud-mcp` is `jesse-k8s-mcp` with one line
changed, `KUBECONFIG="${HOME}/.kube/kc1-jesse.yaml"`: same owner, mode and pinned binary, and it
`exec`s rather than being a symlink. Like `jesse-k8s-mcp` it is not in `deploy-bins.toml`; the
manifest test lists it as a host program. Handshake it from a bare environment after any change:

```bash
P=$(plutil -extract EnvironmentVariables.PATH raw ~/Library/LaunchAgents/*.jesse-bridge.plist)
env -i PATH="$P" HOME="$HOME" jesse-k8s-cloud-mcp --toolsets core,config
# initialize, then tools/list: the same twenty tools as jesse-k8s-mcp
```

**The token.** Minted with the admin kubeconfig on the laptop (`kubectl -n jesse create token jesse
--duration=2160h`) and written straight to `~/.kube/kc1-jesse.yaml` on the Studio, never to the
laptop's disk. Rotate it before 2027-01-26 the same way. Revoke it by deleting the ServiceAccount
on kc1; see the k3s README, "Jesse's access to kc1".

**`Bash(kc-burst:*)`.** The same release grants Claude Code the `kc-burst` CLI, which adds and
removes paid DigitalOcean workers for kc1 within its own caps (10 workers, 8 hour TTL, 25 EUR a
run). Codex's shell is not a grant list and `direct` has no shell, so neither changes. The CLI
reads `~/.config/kc-burst/config.toml` and, on kc1, acts as `jesse:kc-burst` through
`~/.kube/kc1-burst.yaml`.

## Shutting down a scratch or eval bridge: BY PID, NEVER BY PATH

A scratch bridge (a build under test on a spare port) and an eval bridge are ordinary child
processes, and they are stopped by the **PID recorded when they were spawned**:

```bash
# Spawn, recording the PID. Do this even for a process you expect to stop with Ctrl-C.
./target/release/jesse-bridge & echo $! > /tmp/scratch-bridge.pid

# Stop it. Only this process, whatever else on the machine looks like it.
kill "$(cat /tmp/scratch-bridge.pid)" && rm -f /tmp/scratch-bridge.pid
```

**Never `pkill -f` on a path, a binary name, or any pattern.** The launchd job runs the
service through a wrapper that passes **this repository's path in the service's argv**, so a
pattern written to match a scratch build out of `bridge/target/release/` matches the **live
bridge** as well. `KeepAlive` then restarts it, so the symptom is not an error but a
few seconds of unexplained downtime and a fresh process — which is exactly what happened
during the D9 gate run (see `../eval-runs/2026-08-31-phase1-gate-report.md`, deviations
table). Nothing was lost that time. Nothing guarantees that twice.

The same rule covers `killall`, and it covers a pattern you believe is narrow enough: the
live process's argv is not under your control, and a pattern that is safe today stops being
safe when the wrapper's arguments change. If a PID was genuinely not recorded, find the one
process by port (`lsof -nP -iTCP:<scratch port> -sTCP:LISTEN`) and kill that PID — never a
pattern.

**Stopping the LIVE bridge is a different operation entirely**: `launchctl bootout`, then
`bootstrap` (see the build-order section above). To keep it stopped, `launchctl disable` it
before the `bootout`, or the sentinel's watchdog loads it again within minutes. `kill` on the live PID is not a stop —
`KeepAlive` restarts it — and is never the right way to restart the service.

## Versioning

The **bridge** and the **app** are versioned **independently**:

- Bridge: `version` in `bridge/Cargo.toml` (SemVer). Surfaced at runtime — the
  startup banner (`Jesse Bridge v0.1.1 → …`) and `GET /health` (`"version"`,
  returned unconditionally, before the auth-gated fields).
- App: `MARKETING_VERSION (CURRENT_PROJECT_VERSION)` in the Xcode
  `project.pbxproj` (e.g. `1.0 (2)`). Shown in **Settings → Version**, next to the
  bridge version the app reads from `/health`.

**Every commit that touches a component bumps that component's version and adds a
`CHANGELOG.md` entry.** Pick the bump by change type: **patch** for a fix,
**minor** for a backward-compatible feature, **major** for a breaking change
(bridge); for the app, bump `CURRENT_PROJECT_VERSION` (build) every release and
`MARKETING_VERSION` for a user-facing version change.

This is **enforced**, not a convention:

- **Pre-push hook (the real gate).** `scripts/hooks/pre-push` runs
  `scripts/version-guard.sh` against the commits being pushed and **blocks the
  push** if a component changed without a version bump + CHANGELOG entry, printing
  exactly what to bump. Install it once per clone:

  ```bash
  scripts/install-hooks.sh   # sets core.hooksPath to scripts/hooks
  ```

  It depends only on git and the in-repo script — nothing outside the repo.

- **CI re-checks.** `scripts/ci-guards.sh` (run by the bridge CI job) calls the
  same `version-guard.sh`, so an un-bumped change can't merge even if the hook was
  never installed. The guard skips cleanly when there's no parent commit (initial
  commit / shallow checkout). The diff base is overridable via
  `VERSION_GUARD_BASE` (default `HEAD~1`).

## Hardening past the PoC

- Put it behind `tailscale serve` for real TLS + a stable hostname.
- Add `--resume`/`--session-id` plumbing if you want richer thread control.
- ~~Stream with `--output-format stream-json` for live token output.~~ Done — see
  [Live streaming (SSE)](#live-streaming-sse).

## Connector caveat

The cloud OAuth connectors (Gmail, Calendar, Slack, Notion, Drive) are **not
available** to a phone turn, and as of bridge 0.35.0 they are not even **loaded**.

This section previously said headless runs simply do not inherit those
connectors. That was wrong once they were registered at account scope: they
loaded into every turn, and were stopped only by the permission layer, since the
allowlist gates MCP tools the same way it gates built-ins and a headless (`-p`)
child cannot answer a prompt. The main turn now passes `--strict-mcp-config` plus
an explicit `--mcp-config` naming only **qmd**, so those servers are absent at the
root — the same posture the diet and vault-QA children already had. Local MCP
servers and the filesystem still work; scope remains vault Q&A + capture.

Because `--strict-mcp-config` ignores the ambient user and project scopes,
registering a server in this project's `.mcp.json` **no longer has any effect on a
phone turn**. Nor does the `JESSE_MAIN_MCP_CONFIG` / `JESSE_ALLOWED_TOOLS` pair:
those look like the seam, but the startup gate refuses to boot on any toolset the
containment record does not cover, so they can only re-state the certified
posture. Adding a server is a **code change** — declare it in
`MAIN_CHILD_MCP_CONFIG`, add an `McpSet` variant so a battery row loads it (a
server the battery never loads is granted but unproven), grant its tools in
`DEFAULT_ALLOWED_TOOLS`, re-run the battery, commit the record. See
[`../SECURITY.md`](../SECURITY.md#mcp-servers-on-a-main-turn-strict-qmd--slack).

## Code review (git checkouts under `Code/`)

The agent can review source from a phone request like *"review
https://github.com/owner/repo, focus on the auth path."* It clones/fetches the
repo, then reads/searches/diffs it.

- **Where checkouts land:** `Code/<host>/<owner>/<repo>`, derived purely from the
  clone URL — lowercase the host, strip a trailing `.git`, treat
  `git@host:owner/repo` like `https://host/owner/repo`, drop any port. e.g.
  `https://github.com/tag1consulting/jesse-app` →
  `Code/github.com/tag1consulting/jesse-app`;
  `git@gitlab.com:group/sub/repo.git` → `Code/gitlab.com/group/sub/repo`. A
  `Code/README.md` index tracks repo → local path → remote URL.
- **`Code/` is gitignored** in the vault, so checkouts never enter the vault repo
  or its 15-minute autocommit.
- **No new tool grant was needed.** `Bash(git:*)` already covers
  clone/fetch/log/diff/show; `Read`/`Grep`/`Glob` reach the checkout because it is
  under the vault cwd (no `--add-dir`). The only bridge change that *enabled* this
  was dropping bare `Bash` from the denylist (it had been disabling the whole Bash
  tool class — see the knob above and `SECURITY.md`).
- **Review-only.** The agent may clone/fetch and read; it must **never `git push`
  and never edit checked-out code**. This is a standing instruction the bridge
  prepends to every turn (`prompt::REVIEW_CAPABILITY`), not a sandbox — see
  [`../SECURITY.md`](../SECURITY.md#code-review-checkouts-review-only).
- **Access & TOFU.** Uses the host's existing credentials, so private
  access-configured repos work. A first headless clone from a brand-new SSH host
  can fail the unknown-host prompt — pre-seed `known_hosts` or use the HTTPS URL
  (GitHub and epyc are already trusted).

## CHANGELOG

- **Agent-driven directive channel + classify-then-attach health context (bridge
  0.3.0).** Health context is no longer attached to every turn — the app
  classifies each message and attaches the block only when relevant, and the agent
  can now **ask** for device health data it wasn't given. Two halves:
  - **Generic directive extraction.** The final non-empty line of a reply may be a
    directive `JESSE_<NAME> v<N> {json}`. A small registry recognizes known
    directives (this release: `JESSE_NEEDS_HEALTH v1`); a recognized, validating
    directive is **stripped** from the reply and its parsed value attached under a
    structured `directives` object, surfaced identically on the poll result and the
    SSE `done` frame and persisted with the job. Malformed / over-cap (2 KiB line)
    / unknown-name / unknown-version lines pass through **visible** with no field
    (loud contract failure). See "Agent-driven health-request channel" above and
    `SECURITY.md`.
  - **Request instruction + new fields.** When a turn carries no `health_context`,
    the wrapper tells the agent how to emit a `JESSE_NEEDS_HEALTH` request; when it
    does, it says not to. New optional request fields `health_context_requested`
    (a retry answering a prior directive) and `health_context_unavailable` (the app
    couldn't fulfill it — answer from vault, don't re-request) frame the follow-up
    turns. `MAX_HEALTH_CONTEXT_BYTES` rose **4 KiB → 8 KiB** to fit a granted
    metrics request. All additive and backward-compatible.

- **Optional `health_context` on `POST /jesse` (bridge 0.2.0).** A turn may carry
  a compact device-reported "recent workouts" block (from the phone's Apple
  Health) so the agent can log a referenced workout from real numbers. Framed as
  **untrusted device DATA, not instruction**, inserted after the clock header and
  ahead of the safety floor; capped at `MAX_HEALTH_CONTEXT_BYTES` (4 KiB) with an
  oversized block refused `413` before any spawn, and ASCII control chars (except
  newline) stripped. Optional and backward-compatible — omitting it reproduces
  today's prompt byte-for-byte. No new agent tool is granted. See the
  "Recent-workouts context" section above and `SECURITY.md`.

- **Concurrency & robustness hardening (job store, turn task, push).** A set of
  fixes so a slow disk, a wedged child, a panic, a poisoned lock, or a dead push
  token can't take the bridge down or strand a turn:
  - **Persistence is off the `jobs` lock.** `complete`/`cancel`/`get_retrieving`
    no longer `fsync` while holding the jobs mutex (which serialized every
    request behind one slow disk). They mutate in memory under the lock and
    enqueue the serialized snapshot to a dedicated persistence **worker thread**
    that does the blocking I/O off-lock, in order. (H2)
  - **Eviction moved off the request path** to a periodic background task, and
    its file unlinks run off-lock on the same worker (collected under the lock,
    unlinked after). No request waits on a sweep. (H3)
  - **A wedged child can't pin a turn.** The post-read `child.wait()` and stderr
    drain are bounded by `REAP_TIMEOUT`, so a `claude` that EOFs stdout but won't
    exit (a grandchild holding the pipe) frees its concurrency permit promptly on
    the already-authoritative `result` line. (H4)
  - **A panic in the turn body lands the job `Failed`** with a terminal stream
    frame, via a `TurnGuard` drop-guard — never a permanent `Running` with an
    unresolved spinner. The `.expect()`s on the child pipes became mapped errors.
    (M2)
  - **Lock poisoning is recovered, not propagated.** A `lock_ok` helper recovers
    a poisoned mutex's guard (the guarded maps are structurally valid), so one
    panicked turn can't cascade into a bridge-wide outage. (M3)
  - **The result body is capped in BYTES on a char boundary** (matching the byte
    cap the stream accumulator already used), not in characters — which for
    multibyte text could keep up to ~4× the intended 4 MB. (M1)
  - **A dead APNs token (`410`) is cleared** so it isn't retried forever. (M4)

- **Deliver the `job_id` immediately; never hold `POST /jesse`.** *Root cause:* the
  bridge held the POST connection up to a `JESSE_GRACE_SECS` grace window (default
  10s) so a fast turn could answer inline with a `200`. That delivered the
  `job_id` **too late** — if the socket dropped during the hold (phone suspended,
  NAT/idle timeout), the turn was already running on its detached task but the
  phone never received an id, so it could never poll the reply: an **orphaned
  turn** whose answer was produced and then lost. *Fix:* `POST /jesse` now returns
  `202 {job_id, status:"running"}` the instant the turn is spawned and never holds
  the connection. The phone persists the id up front, so any later drop is
  recoverable via poll/stream/resume; the unrecoverable window shrinks from a
  multi-second hold to a single request/response round-trip. `JESSE_GRACE_SECS`
  and the inline-`200` code path were **removed** (not hard-defaulted to 0). The
  `/jesse/result` and `/jesse/stream` contracts are unchanged.

- **App-side SSE parser fix (uncovered by the new integration tests).** The iOS
  client's stream parser used blank SSE lines as frame boundaries, but
  `URLSession.AsyncBytes.lines` *swallows blank lines* — so live deltas never
  rendered and the parser produced one garbled event at EOF. The parser now also
  dispatches a frame at each new `event:` line. This only affected the live,
  display-only token stream; the poll path (which owns completion) always
  delivered the reply, so no answer was ever lost to it.

## Cache creation pricing

Set `cache_write_per_m` in a model price table when cache creation has a different
rate from ordinary input. Agent and eval CLI runs use `--price-cache-write`.
The rate is dollars per million tokens for the configured cache lifetime. When
omitted, the historical input-rate estimate remains; it is not a provider quote.
For example, a $2 input rate and $2.50 five-minute cache-write rate must be
configured separately. The bridge, direct-loop ledger, budget and eval report use
the same configured rate.
