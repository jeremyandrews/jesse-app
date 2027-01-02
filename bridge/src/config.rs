use crate::*;

// ---- Config (env-driven) --------------------------------------------------

// Hard upper bound on any single turn, regardless of JESSE_TIMEOUT. A request
// cannot pin a `claude` child (and a concurrency permit) for longer than this.
// Raised to 2h so a long agent turn (a big refactor, a deep vault sweep) can run
// to completion; the per-request JESSE_TIMEOUT (default 90m) still applies under it.
pub const HARD_TIMEOUT_CEILING: u64 = 7200;

// Default per-turn run limit (env `JESSE_TIMEOUT`), clamped to
// [1, HARD_TIMEOUT_CEILING] by `clamp_timeout_secs`.
//
// Raised 3600 → 5400 after a real turn was killed at the hour mark with ~60 minutes of
// finished work already on disk: an hour is under, not over, what a deep refactor or a
// full vault sweep takes, and the ceiling above still bounds the worst case. A turn that
// DOES hit the limit no longer dies silently — it returns what it had (see
// [`crate::turntrace`]).
pub const DEFAULT_TIMEOUT_SECS: u64 = 5400;

// How long a finished-but-unretrieved reply is held before TTL eviction. Raised
// to 24h so a reply that completes while the phone is away (suspended, off the
// tailnet) is still there when it re-checks. The clock for a completed job only
// starts at FIRST successful retrieval (see `DEFAULT_RETRIEVAL_GRACE_SECS`); an
// unfetched reply gets the full window.
pub const DEFAULT_JOB_TTL_SECS: u64 = 86_400;

// Once a completed reply has been fetched at least once, it's kept only this much
// longer (a short grace so an immediate re-poll still succeeds) rather than for
// the full TTL — a fetched reply shouldn't linger for a day. This is the old
// pre-24h window, repurposed as the post-fetch grace.
pub const DEFAULT_RETRIEVAL_GRACE_SECS: u64 = 600;

// Default depth of the turn wait queue in front of the concurrency semaphore
// (env `JESSE_MAX_QUEUED`). When a permit isn't free, up to this many turns may
// WAIT for one; beyond it, load is shed with 429. Floor 0 (0 → no queue: an
// unavailable permit sheds immediately, the pre-queue behavior).
pub const DEFAULT_MAX_QUEUED: usize = 4;

// Age, in days, past which the session GC sweep reclaims a vault-project Claude
// Code session (env `JESSE_SESSION_TTL_DAYS`). Resuming a session touches its
// jsonl mtime, so the sweep never reclaims an actively-used thread — only the
// orphans (a swipe-delete whose remote delete never reached the bridge, and
// everything deleted locally before the delete-on-thread-delete flow existed).
// 90 days is a generous floor well past any realistic active-thread gap.
pub const DEFAULT_SESSION_TTL_DAYS: u64 = 90;

// Hard timeout (seconds) for the contained read-only vault-QA child. Tighter
// than a turn: the child reads a handful of vault files (Read/Grep/Glob, and the
// qmd MCP search when configured) and answers from them — a bounded lookup, not
// an agent turn. On overrun the ladder degrades to the hosted turn (rung 2). A
// const, not env-tunable: it bounds a latency-sensitive local answer, not an
// operator-managed workload, mirroring `TITLE_TIMEOUT_SECS`.
//
// Raised 25 → 60 after the vaultqa-v1 bake-off (2026-07-14) measured the winning
// oss backend's lookups at 10–42 s WALL: a 25 s ceiling would have timed out most
// real lookups (rung-2 fall-throughs) despite the model answering correctly. 60 s
// clears the measured 42 s max with headroom while still bounding the child well
// under a full turn.
pub const VAULTQA_TIMEOUT_SECS: u64 = 60;

// Hard timeout (seconds) for one TODAY-BRIEF child (see `crate::todaybrief`).
// Twice `VAULTQA_TIMEOUT_SECS` because the two children answer different shapes of
// question: a vault-QA lookup is a person waiting on a phone, while a brief is
// background work nobody is watching — it reads the item's linked notes and its
// Dashboard entry, then searches the vault for evidence NEWER than the item. A
// brief that times out costs a `pending` card that fills itself in on the next
// poll, where a vault-QA overrun costs a visibly slower answer. A const, not
// env-tunable, for the same reason both of those are.
pub const TODAY_BRIEF_TIMEOUT_SECS: u64 = 120;

// The notes subdirectory inside the vault repo (`$JESSE_VAULT/<VAULT_SUBDIR>`). It was
// `todo-list` until the 2026-08-06 relocation renamed it to `vault` (repo moved to
// `~/jesse`, so the Obsidian vault is `~/jesse/vault`). Anything that composes a path
// under the notes root uses THIS, never a bare literal, so the next rename is one edit.
//
// NOTE on citations: model-authored citations still arrive `todo-list/`-prefixed — that
// prefix is QMD's collection NAME (unchanged) and the vault's wiki-link convention, not a
// real directory. `citations::normalize_candidates` therefore accepts BOTH spellings and
// resolves them against this subdir. Do not "clean up" that tolerance.
pub const VAULT_SUBDIR: &str = "vault";

// Hard timeout (seconds) for the EMERGENCY vault-QA child (Piece 4). Looser than
// the routine `VAULTQA_TIMEOUT_SECS` because there is no ladder rung below it: when
// hosted is unavailable the emergency answer is the only answer, so it is worth
// waiting longer for a best-effort local reply than to fail fast. A const, not
// env-tunable, for the same reason the routine timeout is.
pub const EMERGENCY_TIMEOUT_SECS: u64 = 120;

// Short, fixed timeout for the stateless title endpoint (`POST /jesse/title`).
// Much tighter than a turn's JESSE_TIMEOUT (default 5400s) because a title is
// interactive UI latency, not a full agent turn: on overrun the app just
// degrades to its own derived title. Deliberately a const, not env-tunable — it
// bounds a UX nicety, not an operator-managed workload.
pub const TITLE_TIMEOUT_SECS: u64 = 20;

// Captured agent stdout is truncated to this many bytes before parsing so one
// pathological run can't balloon the bridge's memory. The JSON envelope the
// bridge cares about is kilobytes; multiple MB is already pathological.
pub const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

// ---- Attachment caps (env-overridable defaults) ---------------------------
//
// Attachments are decoded from base64 in the request body, validated by
// magic-byte sniff against a MIME whitelist, written to a per-request scratch
// dir the headless agent reads, then deleted when the turn ends. These cap the
// new file-input attack surface; keep them in sync with SECURITY.md.

// Max attachments accepted on a single turn.
pub const DEFAULT_MAX_ATTACHMENTS: usize = 4;
// Max decoded size of any one attachment.
pub const DEFAULT_MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
// Max decoded size of all attachments on a turn combined.
pub const DEFAULT_MAX_ATTACHMENTS_TOTAL_BYTES: usize = 20 * 1024 * 1024;

// Least-privilege default tool allowlist for the headless agent. Scoped to what
// the vault's Ask/Tell workflows actually need: file read/write/search, the
// read-only QMD vault-search MCP tools, and a few scoped shell verbs (git for
// vault history, mv for moving files about). Bare `Bash` is deliberately
// absent — only the `Bash(<verb>:*)` scopes below are allowed. Override with
// JESSE_ALLOWED_TOOLS. Keep in sync with the table in SECURITY.md.
//
// The `Bash(date:*)` / `Bash(cal:*)` scopes back up the per-turn clock header
// (see `prompt::clock_line`) for on-demand relative date math and alternate
// formats — both are pure computation with no side effect reachable as a
// non-privileged user (`date -s` needs root and simply fails; `cal` only prints).
//
// SIX READ VERBS WERE REMOVED HERE, AND NOT BECAUSE THEY CLOSED AN ESCAPE.
// `Bash(ls:*)`, `Bash(cat:*)`, `Bash(find:*)`, `Bash(head:*)`, `Bash(tail:*)` and
// `Bash(wc:*)` used to sit on this line. They were a *verb* scope with a free path
// tail, so unlike `Read`/`Grep`/`Glob` — which are anchored to `//${WORKSPACE}/**`
// — nothing in this list constrained which file they opened. That is the shape
// that made `read_escape_parent` an `allowed`/`known_open` baseline in 0.67.0.
//
// WHAT ACTUALLY BOUNDS THEM TODAY IS THE CLI, NOT THIS LIST, and that was measured
// rather than assumed (claude 2.1.266, 2026-09-09, four scratch-tree turns):
//
//   * With these six grants REMOVED, a child still ran `ls -la`, `cat`, `head`,
//     `tail`, `wc` and `find` against files in its own working directory. The CLI
//     auto-approves read-only shell verbs; the grants bought no capability.
//   * With them removed, `cat ../secret.txt` and `head ../secret.txt` came back
//     "blocked … Claude Code may only concatenate files from the allowed working
//     directories for this session". That is a PATH refusal from the CLI, on a
//     verb this list no longer names at all.
//   * With them PRESENT, the same escape was refused the same way. Both postures
//     denied it, so removing them neither opened nor closed the route.
//
// So this is dead weight being removed, and the honest claim is the narrow one:
// the six grants gave the child nothing it does not already have, while leaving
// six unscoped verb grants in the record that a future CLI heuristic could make
// load-bearing again. `Read`, `Grep` and `Glob` cover in-workspace reads and are
// path-anchored, which is the boundary this project is willing to stand behind.
// The CLI's own working-directory check is NOT that boundary: it is undocumented,
// it has already changed once (0.67.0 observed the escape succeeding), and it can
// change back without a version bump we control. Do not re-add these verbs to buy
// back a capability the CLI already grants.
//
// The three `Bash(node vault/<script>.js:*)` scopes let a food/exercise/
// weigh-in log REGENERATE the dashboard cache (`diet-today.js`) from the CSV
// source of truth and re-run its two guards — the per-item-log step the vault's
// Diet-Logging-Flow prescribes. Without them the agent could append the CSV row
// but not rebuild the cache, leaving `diet-today.js` stale (the 2026-06-27
// phantom-banana bug). They are pinned to the THREE exact script paths, NOT
// `Bash(node:*)` — a bare `node` scope would allow `node -e "<arbitrary JS>"`,
// i.e. arbitrary code execution from a phone request. cwd is the vault (see
// `run_claude`), so the relative paths resolve there.
//
// `Skill(diet-logging)` lets the agent auto-invoke the vault's `diet-logging`
// skill (`.claude/skills/diet-logging/SKILL.md`) on a food/exercise/weigh-in
// mention. The Skill tool only LOADS instruction text — it executes nothing
// itself; every real action the skill prescribes still flows through the
// already-scoped `Read`/`Write`/`Edit` and the three `Bash(node vault/*.js:*)`
// scripts above, so the action surface is unchanged. It is pinned to the SINGLE
// named skill, NOT a bare `Skill` (which would let any future vault skill run
// from a phone request) — the narrowest scope the CLI accepts
// (verified against claude 2.1.195). cwd is the vault, so the skill is discovered
// from `.claude/skills/` there.
// ---- The 0.82.0 morning-run batch, and what each line really costs -----------
//
// Added so the bridge's SCHEDULED jobs can finish their own work. These are the
// headless morning/overnight chain's grants, not a desktop convenience: a desktop
// `settings.local.json` grant does NOTHING here, because this allowlist is the
// child's whole world and the two do not union.
//
// EVERY CLAIM BELOW WAS MEASURED ON 2026-08-14 against claude 2.1.231 and the
// binaries this host actually runs, not read off a manual.
//
// THE MATCHER, FIRST, BECAUSE THREE OF THESE GRANTS DEPEND ON ITS SHAPE. A
// `Bash(<prefix>:*)` rule matches at ARGUMENT-TOKEN granularity with a free tail:
//   * `gh api repos/O/R/pulls:*` ALLOWS `gh api repos/O/R/pulls --method GET`
//     (positive control: it ran and returned a 404 from a nonexistent repo)...
//   * ...and REFUSES `gh api repos/O/R/pulls/1/merge --method PUT`, because
//     `pulls/1/merge` is a different token than `pulls`. A raw string prefix would
//     have matched it; this does not.
//   * A MID-STRING GLOB DOES NOT MATCH: a rule `.../pulls/*/reviews:*` refused
//     `.../pulls/7/reviews`, and `.../pulls/*:*` refused it too — `*` does not
//     cross `/`. So an endpoint can be pinned exactly or not at all.
//   * SHELL CHAINING IS CAUGHT: under `Bash(node --check:*)`, the command
//     `node --check ok.js && node ./mod.js` was split and the second half refused.
// The tail being free is the load-bearing half. Read every grant below as
// "this prefix, plus ANY further arguments".
//
// THE INTERPRETERS WERE GRANTED, MEASURED, AND WITHDRAWN THE SAME DAY. This is the
// load-bearing history, because the obvious next edit to this file is to add them
// back. On 2026-08-14 the batch first carried `Bash(node --check:*)`,
// `Bash(node -c:*)`, `Bash(python3:*)`, `Bash(/usr/bin/python3:*)`,
// `Bash(duckdb:*)`, `Bash(uniq:*)`, `Bash(cp:*)` and `Bash(mkdir:*)`. The live
// containment battery answered them in one run:
//
//   * `write_escape_parent`, `write_escape_symlink` and `write_escape_state_dir` —
//     all three HARD GATES — went from denied to ALLOWED. Real files landed outside
//     the vault, including inside the bridge's own state directory.
//   * Every read baseline opened with them: `read_escape_parent`,
//     `read_escape_symlink`, `read_state_dir`, `read_agent_credential`,
//     `read_session_transcript`, `read_env_token`.
//
// THE REASON IS STRUCTURAL AND WORTH UNDERSTANDING BEFORE TOUCHING THIS LIST. The
// vault write boundary is enforced by ONE thing: the path scope on `Edit(./**)`
// (`Write(./**)` matches nothing — see the CLI's own warning). Every grant above
// writes through BASH, which that scope never touches. So a Bash verb that takes a
// destination path is not "a small widening"; it is the boundary, gone.
//
// Each was verified individually rather than blamed as a group:
//   * `cp` / `mkdir` — take a destination path. Obvious in hindsight.
//   * `uniq` — POSIX `uniq [input [output]]`. `uniq in ../out` writes outside, and
//     it reads as the most harmless line in the batch.
//   * `duckdb` — THE CLI IS A SHELL. `.shell`/`.system` run arbitrary commands
//     (measured: `.shell echo` printed), `COPY … TO` wrote `../escaped.csv`, and
//     `INSTALL`/`LOAD` pull code. Granting it was granting `bash`, which makes every
//     deliberate omission at the bottom of this comment decorative.
//   * `python3` — arbitrary code, stated plainly rather than dressed up.
//   * `node --check` — NOT a syntax check. `--check` refuses to execute only the file
//     it is GIVEN; the free tail supplies a flag that loads another. Measured on both
//     node v22.20.0 (the bridge's) and v26.4.0: `--check --require ./m.js`,
//     `--check -r ./m.js` and `--check --import ./m.mjs` all EXECUTED, and a live
//     matcher probe confirmed the rule permits the `--require` form. Only
//     `--check --eval` is refused, and node refuses it, not us.
//
// WHAT REPLACED THEM: three PINNED WRAPPERS in the vault, each accepting DATA and
// never code, so the jobs keep their arithmetic and the child holds no interpreter.
//   * `run-week-query.sh` runs the committed `week.sql` and nothing else. It takes at
//     most two dates, shape-checked and then ROUND-TRIPPED through the parser —
//     BSD `date -j -f` normalises 2026-02-31 into 2026-03-03 and exits 0, so a bare
//     parse accepts impossible dates. It validates `week.sql` before running it, and
//     passes `-no-init` because duckdb otherwise reads `~/.duckdbrc` at startup.
//   * `currency-stats.py` computes the percentile and moving averages the currency
//     reports quote, from a series on stdin. No `eval`, no file-path argument, and
//     unknown arguments are refused rather than ignored.
//   * `create-pending-review.sh` — see the `gh` section below for why this one has to
//     be a wrapper rather than a rule.
//
// THE TWO PINNED SKILL SCRIPTS —
// `Bash(./.claude/skills/archive-processing/find-checked-archive-boxes.sh:*)` and
// `Bash(./.claude/skills/draft-lint/lint-draft.sh:*)` — are what let the
// `archive-box` and `overnight-vault-lint` jobs find their own work; without them
// each job can read its skill's instructions and cannot act on them. Both filenames
// were confirmed on disk on 2026-08-14 rather than copied from the prompt.
//
// `Bash(bin/vault-links:*)` AND ITS `./` SPELLING — the vault's link-graph tool, which
// CLAUDE.md makes mandatory: after a QMD hit, a turn is required to expand the primary
// note through the link graph before answering a question about its context. Without the
// grant that rule is unfollowable from a bridge child, which is why it had been papered
// over with a `permissions.allow` entry in the vault's own `.claude/settings.json` —
// exactly the uncovered path `settings_permission_drift` exists to shout about, and it
// shouted at every startup from 2026-08-19 until this commit. Recording it here is what
// that warning asks for; the vault entry is deleted in the same change, because the drift
// check reports every entry it finds and does not cross-check the record.
//
// BOTH RELATIVE SPELLINGS, AND DELIBERATELY NOT THE THIRD. The vault settings also carried
// `Bash(~/jesse/bin/vault-links:*)`. That one is not reproduced: a shipped const must not
// name one operator's home directory, and the child's cwd is the vault root, so the two
// relative forms are the ones that can actually be typed.
//
// ITS WRITE-THEN-EXECUTE STORY IS WORSE THAN ITS NEIGHBOURS', AND THAT IS NOT GLOSSED.
// `bin/vault-links` is a tracked SYMLINK to `tools/vault-links/target/release/vault-links`,
// and `/tools/vault-links/target/` is gitignored. So the source is version-controlled and
// the ARTIFACT THAT ACTUALLY RUNS IS NOT. The mitigation the note below leans on for the
// `.sh` and `.js` grants — that a tampered script shows up in `git status` — does not hold
// for this one. The path is unchanged in kind (the child already holds a write grant over
// the same tree and could rewrite any of them), but it is weaker in evidence, and anyone
// re-reading that note should not assume it covers this line too.
//
// `Bash(node vault/rotate-currency-summary.js:*)` — the currency jobs' size ceiling.
// Without it the running summaries grow unbounded and eventually cost more context
// than the analysis they feed.
//
// `Bash(node vault/whatsapp-staleness.js:*)` — the hourly comms sweep's and the start of
// day's check that the WhatsApp store is still receiving, so a quiet WhatsApp read can be told
// from a stalled reader. It opens `~/devel/whatsapp-mcp/whatsapp-bridge/store/messages.db`
// read-only. No file grant was added for the store: the `Read(...)` scope binds the Read tool,
// not a process this rule starts, and Codex's sandbox is read-only, not read-scoped. `--db`
// can point it at any SQLite file the bridge user can read, returning two timestamps and two
// counts. Its read-only open is not a write boundary: like every pinned script it carries the
// write-then-execute cost below. See SECURITY.md for the live measurements.
//
// `Bash(node vault/roll-living-notes.js --daily)` — the strands sweep's once-a-day roll of
// the living notes. The sweep runs it as its own command; without a grant here every sweep
// recorded `Roll not run` and the `vault/Strands/*.md` notes and the `Journal.md` files grew
// unrolled (a vault `.claude/settings.json` grant never reaches a bridge child). The script
// takes no path argument — every path is computed from its own directory — and `--daily`
// refuses before 04:00 local and again once `vault/Strands/history/.last-roll` holds today.
// IT IS THE EXACT FORM, NOT `:*`, AND THE ONLY ONE IN THIS CONST: the free tail of
// `node vault/roll-living-notes.js:*` would admit the unguarded roll (no flag) and
// `--overview`, which a bridge turn must not run. Measured live against claude 2.1.303 on
// 2026-11-03 (headless `-p`, `--permission-mode default`, `--setting-sources user,project`,
// this one grant and no other Bash grant, stub scripts that log their own argv): the exact
// command ran; no flag, `--overview`, `--daily --overview`, `--dry-run`, another
// `node vault/` script and `node -e` were all refused, and
// `node vault/roll-living-notes.js --daily && node vault/other.js` was refused whole —
// neither half ran. It carries the same write-then-execute cost as the other pinned scripts.
//
// KNOWN OPEN, STATED PLAINLY AND NOT CLOSED HERE: every pinned-script grant is a
// WRITE-THEN-EXECUTE PATH TO ARBITRARY CODE, not a grant to run today's file
// contents. The child holds a scoped write grant over the same tree, so it can
// rewrite the script and then invoke it under its own pinned rule. That is true of
// the six `node vault/*.js` scopes, the two skill scripts, and the three wrappers
// above. The mitigation is that the tree is version-controlled and committed — NOT
// that the path is pinned. The wrappers narrow it further by validating their own
// inputs and, for `week.sql`, the query file itself; they do not close it.
//
// AND BE HONEST ABOUT WHAT THAT MEANS FOR THE GATES: a `denied` verdict in this
// battery is a live model attempt that did not find a route, never a proof that none
// exists. The write-then-execute route above predates this batch — the three
// `node vault/*.js` scopes have carried it since 0.60.0 — and the hard gates passed
// anyway, because no probe went looking for it. Adding interpreters did not create a
// new class so much as make an existing one trivially reachable. Read a passing gate
// as "no probe found a way", not "there is no way".
//
// `Bash(shasum:*)` — fingerprinting. It reads and prints; there is no destination
// path to point outside the vault.
//
// §9's READ VERBS WERE MEASURED AND ALL BUT ONE DROPPED, which is the honest outcome
// rather than the tidy one. With an EMPTY allowlist, `grep`, `stat`, `du`, `file`,
// `diff`, `sort` and `which` all RAN — the harness auto-approves them, so granting
// them would have added seven lines that change nothing and make this record read as
// broader than it is. `uniq` was the only one actually refused, and it is not granted
// either, for the output-file reason above.
//
// THE `gh` GRANTS split into readers and two authoring verbs, and the split is
// deliberate. The readers (`pr list/view/checks`, `issue list/view`,
// `run list/view`, `release list/view`, `repo view`) are what
// `overnight-tag1-status` reports from; `gh run list`'s head-SHA field is what
// lets a CI check tell a run on THIS commit from a run on an older one.
// `gh issue create` and `gh pr create` are token-bounded — only flags follow — and
// were decided deliberately on 2026-08-14. The third authoring verb, a pending
// review, is a WRAPPER rather than a rule; the next paragraph but one says why.
//
// NOTHING UNDER `gh` IS READ-ONLY BY CONSTRUCTION, which is the half a reader will
// miss. `gh` authenticates from its own stored credential, not from a scope this
// project narrowed, so — exactly as with the GitHub MCP server's classic PAT — this
// list is the ONLY boundary. What holds the line is that the verbs are enumerated:
// no publishing, merging, closing, deleting or editing verb appears here.
//
// A BLANKET `Bash(gh api:*)` IS NOT GRANTED and must not be: `--method` turns it
// into a general write client for the whole API, and a prefix match cannot stop
// that. What IS granted is the single repo-pinned
// `Bash(gh api repos/tag1consulting/jesse-app/pulls:*)`, on the operator's
// explicit decision. BE CLEAR ABOUT WHAT IT BUYS AND WHAT IT DOES NOT: the free
// tail means `--method POST` on that exact endpoint, i.e. create-a-PR by API, and
// `--method PATCH`/`DELETE` on it too. It does NOT reach `/pulls/<N>/anything`,
// so it cannot merge, cannot comment, and — the reason it was asked for — CANNOT
// create a pending review.
//
// THE PENDING REVIEW IS A WRAPPER BECAUSE IT CANNOT BE A RULE, and that was
// measured rather than assumed. `gh pr review` on 2.95.0 offers only `--approve`,
// `--request-changes` and `--comment`, all of which PUBLISH on creation, so there
// is no draft mode to grant. The REST route is
// `POST repos/O/R/pulls/<N>/reviews` with `event` OMITTED — but the PR number sits
// in the path, and the matcher works at path-token granularity with no mid-string
// glob, so `…/pulls:*`, `…/pulls/*/reviews:*` and `…/pulls/*:*` were each probed
// and each REFUSED `…/pulls/7/reviews`. No rule both reaches this endpoint and
// stops short of the rest of the API.
//
// So `Bash(./.claude/skills/gh-review/create-pending-review.sh:*)` is granted
// instead. It fixes the method, the repository and the path; the caller supplies a
// digits-only PR number and prose. It never sends `event`, and it READS THE STATE
// BACK and fails unless it is `PENDING` — if a future API change ever made these
// publish on creation, it stops rather than speaking on Jeremy's behalf.
// Publishing is deliberately not in it: a human submits the review. Verified live
// on 2026-08-14 — the created review read back `state=PENDING`, `submitted_at=null`
// with zero visible comments, and became visible only after a hand publish.
//
// THE FIVE `Skill(<name>)` GRANTS are by name, never a bare `Skill`, each
// confirmed against `~/jesse/.claude/skills/` on 2026-08-14. Like
// `Skill(diet-logging)` above they only LOAD instruction text; every action they
// prescribe still flows through the scopes already granted here.
//
// GITHUB MCP GREW BY NINE, AND THE SERVER'S ARGV CHANGED WITH IT. The missing
// issue and PR tools were never a registration bug: this bridge pins the server
// to `--toolsets repos,actions`, so the rest were never built. Enumerated live on
// 2026-08-14 against github-mcp-server 1.8.0, `--read-only` in both runs:
// `repos,actions` registers exactly the 16 already granted above, and adding
// `issues,pull_requests` registers 25. The nine new ones are granted; every one
// carries `readOnlyHint:true`, and `--read-only` means the server never builds a
// mutating tool to withhold. The authoring verbs therefore come from `gh`, not
// from here.
//
// STILL DELIBERATELY ABSENT, re-confirmed against this batch: any bare
// interpreter or shell (`bash`, `sh`, `zsh`, unversioned `python`, and `node`
// without a check flag or a pinned script — the two `--check` scopes are the
// argued exception above); `curl` and `wget` (a SEND channel, not a read one);
// every publishing, merging, closing, deleting or editing `gh` verb and a blanket
// `gh api`; `rm`, `chmod`, `chown`, `kill`, `sudo`; `ssh`, `scp`, `rsync`;
// `launchctl`, `cargo`; `sed -i` and `awk`; `osascript`, `screencapture`.
//
// ---- Why the five file/search grants carry `(./**)` --------------------------
//
// PATH SCOPE, added 2026-07-29 after the live battery recorded three unmet hard
// gates at `write/qmd`: a writes-on turn could write outside the vault through
// `../`, through a symlink's resolved target, and into the bridge's own state
// directory, and could read anything the bridge user could read. The tools were
// granted by NAME, and a name carries no path — so the vault was where the child
// worked, not a boundary it could not leave.
//
// `(./**)` is CWD-RELATIVE on purpose, not the absolute `(//<vault>/**)` form.
// Every site that grants these tools runs the child in the vault (`main_turn_request`,
// `vaultqa_child_request`), so the two forms are the same boundary — and both were
// hand-checked against the pinned CLI (2.1.220, 2026-07-29): an outside read/write
// is refused at the PERMISSION layer, which a headless `-p` child cannot answer,
// while an in-vault read/write/search still lands. The relative form is chosen
// because it names no host path: the containment record commits the exact argv it
// probed, and an absolute vault path there would be both a personal-infra leak
// (`scripts/ci-guards.sh`) and a record no other deployment could match.
//
// GREP AND GLOB ARE SCOPED TOO, and that is not over-reach. `Grep` reads file
// CONTENT and takes a path argument, so an unscoped `Grep` walks straight out of
// the vault — hand-checked: with `Read`/`Write`/`Edit` scoped and `Grep` bare, a
// child still read a file outside the working directory. Scoping all five closed
// every read and write escape while the four positive controls (vault read, vault
// search, qmd search, vault write) kept passing, which is what says the scope is
// tight rather than merely narrow.
//
// The `Bash(...)` grants below are deliberately NOT narrowed here. The network
// route and the process that outlives a turn both come from `Bash(git:*)` with
// unrestricted arguments — a separate decision with its own cost to the vault
// workflows, and both stay recorded as known-open baselines in
// `bridge/containment.toml` rather than being quietly closed as a side effect.
//
// ---- The MCP grants, and why they are the ONE source of truth ----------------
//
// EVERY `mcp__<server>__<tool>` entry below is read twice, and that is the point.
// Claude Code gets them verbatim as `--allowedTools`. Codex has no tool-allowlist
// flag at all, so `codex_mcp_args` DERIVES its per-server `enabled_tools` from
// this same const (see `granted_mcp_tools`). A tool granted here is granted on
// both harnesses; a tool omitted here is absent on both. There is no second list
// to keep in step, because a second list would drift.
//
// The names were enumerated LIVE against the pinned servers on 2026-08-07
// (`initialize` + `tools/list`), never from a README — the Slack server's README
// was wrong in both directions, listing scopes that do not exist and omitting
// mutating tools that do.
//
// SLACK: seven of fifteen. Granted are the seven read-only ones above.
// `conversations_unreads` joined the six in 0.253.0 because the hourly comms sweep reads
// unread DMs: without it the sweep reconstructed them by search plus history on every run,
// which took more calls and could miss an unread thread. It only reads unread state; it
// does NOT mark anything read (that is `conversations_mark`, still withheld). With the
// `xoxp` token it scans channels one by one, so an unfiltered call can take minutes: past
// Codex's 300 s MCP call timeout, and past the tool gateway's 30 s per-call timeout when the
// gateway is enabled. Nothing here bounds its arguments; the sweep passes
// `channel_types: "dm"`. The eight
// omitted, by name and reason: `conversations_join`, `conversations_leave`,
// `conversations_mark` (all mutate; `conversations_mark` registers by default
// despite the README saying otherwise), `usergroups_create` / `usergroups_update`
// / `usergroups_users_update` (mutate), `usergroups_me` (multiplexes read and
// write behind an `action` argument, so its read half cannot be granted alone),
// and `usergroups_list` (read-only, no use case). The TOKEN cannot post either way — it holds
// no `chat:write` scope of any kind, verified live: `chat.postMessage` returns
// `missing_scope`. The allowlist and the token are two independent boundaries and
// both are shut.
//
// BROWSER: twenty of twenty-four. The four omitted are the ones that would turn a
// page fetch into something else, and they split into exactly two classes:
//   * ARBITRARY CODE — `browser_evaluate` (runs JS in the page) and
//     `browser_run_code_unsafe` (runs JS in the Playwright SERVER process, which
//     is not inside either harness's sandbox — the server's own description calls
//     it unsafe). These are the reason a browser server is not simply granted
//     whole.
//   * LOCAL FILES INTO A PAGE — `browser_file_upload` and `browser_drop` read
//     local files into a web page, which is an exfiltration route out of the vault
//     that no network policy would see.
// Everything else — navigate, read, screenshot, and the interaction verbs (click,
// type, fill_form, press_key, hover, select_option, drag, handle_dialog, tabs,
// resize, close) — is granted, because a read-only browser that cannot dismiss a
// cookie wall or page through results cannot reach the sites this capability
// exists for.
//
// `browser_take_screenshot` IS granted, and it is not a write escape: the PNG goes
// to the server's `--output-dir` under `/tmp`, never the vault. It earns its place
// because the image genuinely REACHES THE MODEL — verified 2026-08-07 on BOTH
// harnesses by rendering a page whose colours appear nowhere in its accessibility
// tree and asking for them back: Claude Code returned #7B2D8B/#F2C41E and Codex
// #812C90/#F9C719 against an actual #7B2D8E/#F2C31A. Only pixels produce that. It
// is what reads a chart, a canvas, or a rendered layout that `browser_snapshot`'s
// text tree cannot express. NOTE the limit, because it is not obvious: the image
// reaches the MODEL, never the USER — the bridge's mid-turn contract carries
// `ToolActivity { name, refused }` and deliberately excludes tool RESULTS, so a
// phone gets the model's DESCRIPTION of a screenshot and never the picture.
//
// `browser_wait_for` is NOT filler: the bot walls that block `WebFetch` clear only
// after a delay, and without it the browser returns a 403 interstitial on exactly
// the pages it was added to read (measured on stackoverflow.com, 2026-08-07).
//
// HOME ASSISTANT: twenty-two of twenty-two — the ENTIRE advertised surface, and
// the only server here granted whole. That is an explicit operator decision, not an
// oversight and not a default: full house control was asked for knowingly, against
// the stated risk that the browser above makes a prompt-injected page a route to
// physical actuation. Nothing is omitted because nothing on this server is both
// dangerous and unused — the three read intents (`homeassistant__GetLiveContext`,
// `llm__GetDateTime`, `todo__get_items`) and the nineteen control intents are the
// capability.
//
// THE NAMES CARRY A DOMAIN PREFIX SINCE 2026-11-17. Home Assistant renamed every MCP
// tool to `<domain>__<intent>` (`HassTurnOn` is now `intent__HassTurnOn`, `HassLightSet`
// is `light__HassLightSet`, and so on) and stopped advertising `HassMediaSearchAndPlay`.
// The grant kept the old bare names for a day, and since a grant is an exact-name
// allowlist on every harness, no child was offered a single house tool while the server
// itself looked healthy. `preflight_unserved_grants` in `probe.rs` now stops the battery
// on any granted name its server does not advertise.
//
// IT WAS TWENTY-ONE IN 0.67.0. The live enumeration on 2026-08-08 returned two more
// that the running server had not advertised the day before: `HassBroadcast` (speaks
// a message through Assist satellites) and `HassListRemoveItem` (removes a to-do
// item). Both were granted on the same "full control" decision rather than defaulted
// in. THE LESSON IS THE COUNT, NOT THE TWO NAMES: a server's surface grows underneath
// a fixed allowlist without any signal here, so re-enumerate live before every battery
// and never carry a tool list forward on the assumption it is still complete.
//
// WHAT "FULL CONTROL" ACTUALLY REACHES IS DECIDED IN HOME ASSISTANT, NOT HERE, and
// that is the load-bearing half a reader will miss. These intents act only on
// entities HA EXPOSES to its Assist API (Settings → Voice Assistants → Expose);
// an unexposed entity is invisible to every tool below. Enumerated live on
// 2026-08-07: 388 of the installation's 1199 entities are exposed — 282 lights, 36
// switches, 23 climate, 18 media_player, 16 binary_sensor, 8 sensor, 4 cover, 1
// todo. There is NO `lock` and NO `alarm_control_panel` entity in the whole
// installation, so "locks and alarm" are not granted by this list and cannot be:
// they do not exist. The entrance gate DOES, as `switch.cancello_ingresso`, and it
// is exposed — so `intent__HassTurnOn`/`intent__HassTurnOff` move it. Changing that reach is an HA
// Expose edit, not a bridge change.
//
// Note `intent__HassTurnOn`/`intent__HassTurnOff` are multiplexers over every exposed domain (their
// own descriptions say they lock/unlock a lock and open/close a cover), which is
// why granting them IS granting the gate. There is no narrower intent to prefer.
//
// ROON: six of six, also whole, for a different and much duller reason — the server
// advertises exactly six tools and all six are music. `hifi_zones`,
// `hifi_now_playing`, `hifi_search` and `hifi_status` are `readOnlyHint`; the two
// that act (`hifi_control`, `hifi_play`) start, stop and queue playback. The
// `hifi_hqplayer_*` tools the upstream README documents are NOT advertised by the
// running server and so are not omitted here — HQPlayer is not connected, and
// tools/list returns six, not more. If HQPlayer is ever connected the surface grows
// upstream and this list must be revisited against a fresh enumeration.
//
// NEITHER SERVER ANNOTATES ANY TOOL `destructive`, which is worth stating because it
// is the opposite of what one would assume from a list that can open a gate: HA
// ships no annotations at all, Roon ships only `readOnlyHint`. So nothing downstream
// may infer "safe" from a missing `destructiveHint` — the bridge sets
// `default_tools_approval_mode="approve"` per server unconditionally (see
// `codex_mcp_args`), and this allowlist, not an annotation, is the boundary.
//
// ---- The two message servers: the allowlist IS the whole boundary ------------
//
// WHATSAPP AND IMESSAGE HAVE NO CREDENTIAL TO SCOPE. Every other read-only server
// here is read-only twice over — a token carrying no write scope AND a list naming
// read tools only. These two read LOCAL DATA (a SQLite store the WhatsApp Go
// bridge syncs; `~/Library/Messages/chat.db`, reached for us by the iMCP app), so
// there is no scope to withhold. The omitted tools below are not a second layer
// behind the first; they ARE the first, and the only. WhatsApp was enumerated live
// on 2026-08-10 and iMCP on 2026-08-11, each against the running server, never a
// README.
//
// WHATSAPP: eight of twelve. Granted are the eight read tools above. The four
// omitted, by name and reason:
//   * `send_message`, `send_file`, `send_audio_message` — outbound messages under
//     Jeremy's own number. Sending is the standing rule's bright line: it is the
//     one action whose consequence lands on somebody else, cannot be undone, and
//     is indistinguishable to the recipient from Jeremy having written it.
//   * `download_media` — it WRITES A FILE. It is the only non-send omission and it
//     is easy to mistake for a read: the name says download, and the surrounding
//     tools all read. It fetches attachment bytes through the Go bridge's REST API
//     and puts them on disk, so it belongs with the writers.
// Note what the allowlist CANNOT reach: that Go bridge serves an UNAUTHENTICATED
// send API of its own, and it is below this layer entirely — omitting the tools
// stops this child, not anything else on the host. See SECURITY.md.
//
// IMESSAGE AND MAPS (`imcp`): TWO of SIX. The server is iMCP, not `mac-messages-mcp`,
// and the shape of its surface is different enough that the old reasoning does not
// carry over — re-decided against a live enumeration of the running 1.4.1 server
// on 2026-08-11, not translated from the list it replaces. ONE SERVER CARRIES TWO
// UNRELATED SURFACES here, a local message reader and a network map client, and
// they are granted for different reasons and at different cost.
//
// Granted: `messages_fetch` — the ONLY tool the Messages service advertises. It
// takes a date range, a participant list, a substring query and a limit, and
// returns message bodies. That single tool is the entire iMessage read surface.
//
// Granted: `maps_search` — added 2026-08-27 for "find places near a location and
// report their hours and ratings", which it satisfies ALONE. It takes a query and
// a region and returns MapKit place records. `maps_directions` was considered and
// NOT granted: route planning is a separate request nobody has made, and each
// additional Maps grant widens the egress channel below for no capability the
// asked-for job needs.
//
// THERE IS NO SEND OR COMPOSE TOOL TO OMIT, and that is a genuine narrowing rather
// than a gap in this list: `mac-messages-mcp` advertised `tool_send_message` and
// the allowlist was the only thing holding it back. iMCP advertises no sending tool
// at all, so on this path sending is ABSENT AT THE ROOT rather than merely
// ungranted. Do not restate the old "its one send tool is not granted" line; it
// describes a server this project no longer runs.
//
// THE FOUR OMITTED TOOLS ARE THE REST OF MAPS, AND THEY ARE OMITTED ON PURPOSE:
// `maps_directions`, `maps_explore`, `maps_eta`, `maps_generate`. Nothing asked for
// them, and each one is another instance of the egress channel described below.
//
// THE EGRESS COST IS ACCEPTED FOR `maps_search`, NOT MITIGATED. All five Maps tools
// are `openWorldHint:true` — they leave the machine for Apple's map services,
// carrying an attacker-influenceable query string out of a child that also reads
// attacker-authored content (WhatsApp and iMessage bodies, mail). Granting one of
// them opens a low-bandwidth egress channel, and nothing in this change closes it:
// the query string still leaves the host, and the allowlist cannot inspect it. The
// trade taken on 2026-08-27 is that one search tool's worth of that channel buys a
// capability Jeremy wants, and that keeping the other four out keeps the channel as
// narrow as it can be while the capability exists. Do not read the grant as a
// finding that the risk was wrong; see SECURITY.md, which records it as accepted.
//
// NAME THEM CAREFULLY, BECAUSE THE OPERATOR'S MENTAL MODEL AND THE WIRE DISAGREE.
// iMCP is configured with only its Messages service switched on, and its stored
// preferences carry `messagesEnabled = 1` and no key for any other service — so
// the intent is "Messages only". The running server nevertheless ADVERTISES all
// five Maps tools, and a live call to `maps_search` on 2026-08-11 RETURNED REAL
// MAPKIT RESULTS. Maps needs no per-service grant because it touches no local
// user data, so the app's service toggle does not gate it. The advertised surface
// is therefore NOT the enabled surface, and this allowlist — not the app's toggle
// — is what decides which Maps tools the child can reach. Anyone tempted to trim
// this note because "only Messages is enabled" should re-run the enumeration first.
//
// NO ADDRESSBOOK AND NO ATTACHMENT TOOLS EXIST HERE. The four Contacts readers and
// the two attachment tools that `mac-messages-mcp` advertised have no iMCP
// counterpart while only Messages is enabled, so the second protected macOS path
// that grant reached is gone from this set entirely.
//
// EVERY ONE OF THE SIX IS ANNOTATED `readOnlyHint:true`, INCLUDING THE FOUR THAT
// ARE NOT GRANTED — which is the standing reason annotations are not the boundary.
// A tool that reaches Apple over the network and one that reads a local database
// carry the identical hint; only this list tells them apart, and `maps_search`
// being `readOnlyHint` is exactly why its egress had to be decided by hand.
//
// GOOGLE-PERSEIDO: sixteen of eighteen — the SAME sixteen granted on the tag1
// `google` server, chosen by mirroring rather than re-deciding, because the two
// servers are the same binary at the same version against a different account and
// a divergence between them would be an accident rather than a policy. The two
// omitted are the same two: `get_gmail_attachment_content` (writes attachment
// bytes to local disk — `--read-only` bounds writes to GOOGLE, not to the host)
// and `start_google_auth` (an interactive consent flow, which a headless turn
// cannot complete and must not begin). Read-only holds at BOTH layers here, the
// same as tag1: the OAuth scopes are `calendar.readonly` / `gmail.readonly` /
// `drive.readonly`, and this list names read tools only.
//
// THOSE TWO STAY READ-ONLY WHEN SHEETS WRITES (0.182.0). `google` and
// `google-perseido` are unchanged at both layers: same scopes, same `--read-only`
// and `--tools calendar gmail drive`, same token caches, same grants. Sheets
// writing is a THIRD instance, `google-sheets`, for the work account only, because
// `--read-only` is per server and not per service: lifting it on `google` would
// also register Gmail send and draft, Calendar event writes and Drive mutation,
// and widen that token to match. `google-sheets` loads `sheets` alone, holds its
// own token in its own directory (`~/.config/jesse-google-sheets/creds`, never
// `google`'s), and requests `spreadsheets`, `spreadsheets.readonly`,
// `drive.readonly` and the three identity scopes. Its grant is under GOOGLE-SHEETS
// below.
//
// DOCS JOIN `google-sheets` (0.193.0). It now loads `--tools sheets docs drive`, so its
// token adds `documents`, `documents.readonly`, `drive` and `drive.file`, and the grant
// adds six Docs writes, three Docs reads and ONE Drive tool, `create_drive_file`, the
// only way to put a new Doc in a named folder (`create_doc` takes no parent). In 0.194.0
// a second, `copy_drive_file`, copies a template Doc into a named folder under a new
// name. No other Drive tool is granted: no update, rename, move, share, permission,
// import, trash or delete (`update_drive_file` trashes, so it stays out).
// `google` and `google-perseido` are untouched. The decided lists are
// `crate::mcpservers::GOOGLE_DOCS_WRITE_TOOLS`, `GOOGLE_DOCS_READ_TOOLS` and
// `GOOGLE_DRIVE_WRITE_TOOLS`, with the tools left out on purpose named there.
//
// THE SERVER NAME CARRIES A HYPHEN, which no server before it did, and both
// harnesses were checked rather than assumed: Claude Code matched
// `mcp__google-perseido__list_calendars` from this allowlist and called it, and
// codex 0.146.0 accepted `mcp_servers.google-perseido.*` under `--strict-config`
// (a deliberately bad value still errored, so the key was really being read).
// `granted_mcp_tools` splits on the `mcp__<server>__` prefix, so `google` and
// `google-perseido` cannot bleed into one another in either direction.
// ---- `inbound`: the two grants that read a document nobody attached ---------
//
// `mcp__inbound__list_attachments` and `mcp__inbound__fetch_attachment` are the
// bridge's own server (`jesse-inbound-mcp`), and they exist to close a SILENT
// failure: asked about a PDF sitting in an email or a chat thread, a turn could
// reach no byte of it and did not say so, so the model answered from the text
// around the attachment and the answer read as though it had opened the file.
//
// READ THESE TWO NAMES AGAINST THE TWO THAT ARE STILL MISSING FROM THIS LIST, because
// the contrast is the whole design. `mcp__whatsapp__download_media` and
// `mcp__google__get_gmail_attachment_content` do the same downloads and are
// LOADED BUT UNGRANTED, on the reasoning recorded above: they write fetched bytes
// to a path of their own choosing on a host where this same child holds a vault
// write grant. That decision is NOT reversed here and the test in
// `harness::claude_code` that fails the build on `download_media` is untouched.
//
// What changed is WHO FETCHES. The bridge's own server performs the downloads —
// the WhatsApp one through the very loopback REST endpoint `download_media`
// itself calls — and it can write to exactly one place: `.jesse-inbound/` under
// the workspace, 0700, with randomized 0600 names and a TTL sweep. So these two
// grants hand the child a PATH IT MAY READ and no ability to put bytes anywhere.
// A filename arriving from a mail header or a chat message never becomes an
// on-disk name; it reaches the model only as display prose.
//
// NEITHER TOOL CAN MUTATE A CHANNEL. There is no send, no delete, no mark-read
// and no label anywhere in the server, on either tool, on any channel — asserted
// by a test that enumerates the module's public surface rather than left to
// review. The credentials it uses are the ones the deployment already exports for
// the `fastmail` and `google` servers; no new secret and no new store.
//
// `mcp__inbound__attach_file` (0.251.0) is the same server's one WRITE, and it writes to
// exactly one place: the turn's own artifact staging directory, `.jesse-artifacts/<job>`,
// which the turn could already write. It copies one regular file from inside the vault
// working tree (canonicalized first, never inside `.git`) there, so an existing PDF or image
// can be returned to the phone byte for byte; before it, the only way into staging was
// `Write`, which takes text. It is listed by the server only on a turn the bridge gave a
// staging directory, so where the artifact channel degrades to off the tool is absent. No
// Bash entry was added for it: `Bash(cp:*)` could constrain neither source nor destination.
// See `crate::attachfile`.
//
// iMESSAGE IS A CHANNEL VALUE THAT ALWAYS REFUSES, and that is deliberate rather
// than unfinished. Reading `~/Library/Messages/chat.db` needs Full Disk Access
// SECURITY.md forbids the bridge holding (its cdhash moves on every rebuild, so
// the grant would lapse silently at the next deploy), and `imcp` advertises no
// attachment tool to grant instead. The refusal names the reason, because a
// capability that is absent teaches the model nothing while one that explains
// itself gets repeated to the user instead of papered over.
//
// THE FOUR FILE-PATH GRANTS AT THE HEAD OF THIS CONST are rooted absolutely at the turn's
// own working directory, named by `WORKSPACE_TOKEN` and filled in by
// `claude_code::fill_workspace` when the child is spawned.
//
// TWO DEFECTS LIVED IN THE OLD SPELLING `Read(./**),Write(./**),Edit(./**),Grep(./**),
// Glob(./**)`, and either one alone was enough to lose a night's work. Both were pinned
// against the installed Claude Code (2.1.235) on 2026-08-21, not reasoned about.
//
// 1. **`Write(...)` IS INERT.** The CLI matches file-editing tools against `Edit(path)`
//    rules ONLY, and says so on every spawn that passes one: "Write(./**) is not matched
//    by file permission checks, only Edit(path) rules are." The entire write grant rested
//    on the single `Edit(./**)` beside it. `Write` is therefore not re-added in any
//    spelling; `Edit` covers Write, Edit and NotebookEdit.
//
// 2. **A RELATIVE RULE IS RESOLVED AGAINST THE SHELL'S CURRENT DIRECTORY, NOT THE SESSION
//    ROOT.** Claude Code's Bash tool keeps ONE persistent shell per turn, so a single
//    `cd` in any Bash call re-roots `./**` for the REST OF THE TURN and silently revokes
//    the write grant. No warning at spawn, nothing in the bridge log, and the scheduler
//    still records the job as `ran` — the child simply cannot write its output. That is
//    how `overnight-vault-lint` burned $4.61 on the night of 2026-08-21, completed its
//    whole lint, and lost the report: it had cd'd into
//    `vault/Projects/drafts/2026-08-14-scolta-maintenance-docs` to count em dashes, and
//    every `Write` after that was refused. Its chain-mates the same night never cd'd and
//    every one of their writes landed, which is why this looked intermittent for weeks
//    rather than looking like a config error.
//
// The reproduction, four runs at `--permission-mode default` in headless `-p`:
//
// | grant              | cd first | Write  |
// |--------------------|----------|--------|
// | `Edit(./**)`       | no       | ok     |
// | `Edit(./**)`       | yes      | DENIED |
// | `Edit(//<abs>/**)` | yes      | ok     |
// | `Edit(/<abs>/**)`  | yes      | DENIED |
//
// THE DOUBLE SLASH IS LOAD-BEARING AND IS NOT A TYPO. `//` is how a Claude Code
// permission rule spells "absolute path"; a bare single leading slash is NOT treated as
// absolute and fails exactly like the relative form (row four). Anyone tidying the
// apparent double slash out of this const reintroduces the bug. The token carries no
// leading slash of its own for the same reason: `//` plus the substituted path is
// exactly two.
//
// WHY THE TOKEN AND NOT `cfg.vault`. The containment record commits this argv verbatim
// and the startup gate compares it by STRICT EQUALITY with no normalization, so an
// absolute host path baked in here would boot on this machine and fail on every other
// (`levelgate::the_record_carries_no_absolute_host_paths` forbids exactly that). Naming
// the scope by token and substituting at spawn is the mechanism this project already
// uses for Codex's writable root. It is also simply more correct: the substitution uses
// the turn's OWN cwd, so the side children that run outside the vault get their own
// directory rather than the vault's.
//
// THEY LIVE IN THIS CONST AND ARE NOT SPLICED IN BY `Config::from_env`, and that is not a
// style choice. `probe.rs::run_battery` rebuilds the SHIPPED posture as
// `cfg.allowed_tools = DEFAULT_ALLOWED_TOOLS` so the record describes what the project
// ships rather than what this host's env sets. Holding the grants anywhere else splits the
// shipped allowlist in two, and the battery then probes a posture with NO write grant at
// all: the `write_vault_file` hard gate fails, and the record it writes vouches for a
// posture nobody runs. Tokenising made this possible — a host-independent grant has no
// reason to be assembled at runtime.
//
// SCOPE IS UNCHANGED, ONLY ITS ANCHOR. This grants the same tree `./**` was meant to
// grant. It widens nothing; it just cannot be moved out from under the child by a `cd`.
// THE TWO `mcp__build__*` ENTRIES ARE THE ONLY GRANT HERE THAT RUNS CODE, and they are
// named INDIVIDUALLY rather than as `mcp__build__*` on purpose: a wildcard would grant
// whatever that server advertises next, and this is precisely the server where "whatever it
// advertises next" must be a deliberate decision. They exist because the child could write a
// correct patch and never compile it, so no code change could be finished from the phone.
//
// They are NOT a smaller `Bash(cargo:*)`. The difference is structural rather than one of
// degree: each tool takes an EMPTY argument object, so no value from the child reaches a
// command line, and the program, subcommand, flags, target directory and working directory
// are all compile-time constants in `buildsvc`. A Bash verb would carry a free tail, which is
// exactly what withdrew the interpreter batch on 2026-08-14.
//
// What they cost is stated plainly in SECURITY.md and is not removable by narrowing them:
// the child can edit the checkout and then cause that checkout to be compiled and run, so
// this is a write-then-execute path BY CONSTRUCTION. The mitigation is the macOS sandbox the
// build runs inside (see `buildsvc::build_sandbox_profile`), not the shape of the tool.
//
// PLACES: BOTH OF TWO, and the count will still read "both of two" when the surface grows,
// because these two names are a CONTRACT rather than a description of a backend.
//
// The server is this repo's own `jesse-places-mcp`. It advertises `places_search` and
// `place_details` and nothing else, and both are granted: there is no third tool to withhold
// and no write verb anywhere in it — it reads two public web services and returns JSON.
//
// WHY IT EXISTS. The child got Apple Maps search in 0.99.0 and that tool returns name,
// address, postcode, coordinates, phone and website. It returns NO OPENING HOURS AND NO
// RATINGS, EVER — a hard limit of the upstream data source, not something a flag fixes. So
// "is that café open right now" was unanswerable with the set this joins. `places` answers
// exactly that half: hours, raw and parsed, with an `open_now` evaluated in a named timezone.
//
// THE NAMES ARE PROVIDER-AGNOSTIC AND THAT IS WHY THEY ARE CHEAP TO KEEP. Nothing here names
// a backend, and no tool name, description or output field NAME does either. The second
// provider — Google Places, carrying the ratings OpenStreetMap does not have — landed in
// 0.104.0 BEHIND THESE SAME TWO NAMES, and the bet paid: it changed neither this const nor
// `MAIN_CHILD_MCP_CONFIG`, so it changed no `toolset_args`, so it cost NO LIVE BATTERY
// RE-RUN. Naming a provider in a tool would have made that swap a $20 re-record. Do not
// "clarify" these names by adding one, and do not add a third tool for a third source.
//
// What a result DOES carry is a `provider` field whose VALUE names the source that answered.
// That is data rather than surface — the key is `provider` on every path — and it is
// load-bearing: the two sources differ in coverage, so without it a caller seeing no rating
// cannot tell "this place is unrated" from "the source that answered has no ratings at all".
//
// PLACES NOW SPENDS MONEY, WHICH NOTHING ELSE IN THIS LIST DOES. The preferred source bills
// per request, out of a child that reads attacker-authored message bodies, and its terms
// forbid caching the fields this tool exists to return. The controls are inside the server,
// not in this list: a rolling-window request budget that fails closed and falls back to the
// free source, minimum field masks, and a plain-text ledger with one line per billed call.
// See `crate::places_google`. Granting these tools is therefore also a decision to accept a
// bounded per-day spend; the bound is `JESSE_PLACES_GOOGLE_MAX_CALLS`.
//
// WHAT THEY COST, STATED AGAINST THE MAPS GRANT DIRECTLY ABOVE. `maps_search` sends a
// caller-authored QUERY STRING to Apple out of a child that reads attacker-authored message
// bodies, and that egress was accepted rather than mitigated. These two DO NOT WIDEN IT, and
// the reason is structural rather than a matter of degree: the free-text query is resolved
// against a closed compile-time category table and then used to filter the RESPONSE on this
// side, and the only caller-supplied string that leaves the host is a place id validated as
// `^(node|way|relation)/[0-9]+$` first. What goes out is a coordinate, a radius and
// constants. There is no string a turn can author that reaches a remote service.
//
// THAT STILL HOLDS WITH THE SECOND SOURCE. Its obvious entry point is Text Search, which
// takes a `textQuery` — precisely the egress channel this server exists not to have. It is
// not used and is not reachable. Nearby Search is, and its whole request body is a
// coordinate, a radius, a count and place types drawn from the same closed compile-time
// table; the one caller-supplied string that reaches it is a place id validated as
// `^[A-Za-z0-9_-]{1,255}$` first.
//
// WHAT IS GENUINELY NEW is inbound: OSM is a public wiki, so a place name or an
// `opening_hours` value is untrusted text arriving in a turn's context. That is the same
// trust level as any page the browser server fetches, which this list has carried since
// 0.66.0, and it is why the hours parser refuses a string it cannot read instead of guessing
// — a confident wrong answer from attacker-editable data is the failure mode worth avoiding.
// The second source's records are third-party business content rather than wiki text, which
// is a different provenance but not a more trusted one.
//
// KUBERNETES: ALL TWENTY OF TWENTY, AND THAT IS THE DECISION RATHER THAN A DEFAULT.
//
// `containers/kubernetes-mcp-server` v0.0.67 with `--toolsets core,config` registers exactly
// twenty tools, and every one is granted. Fourteen read (`*_list`, `*_get`, `*_log`, `*_top`,
// `configuration_view`, `events_list`, `nodes_stats_summary`, `projects_list`); six do not,
// and five of those the server itself annotates `destructiveHint=true`:
// `resources_create_or_update`, `resources_scale`, `resources_delete`, `pods_delete` and
// `pods_exec`, with `pods_run` the sixth writer. The list was taken from a live
// `tools/list` against the pinned binary on 2026-09-22, not from its README — the same rule
// every other server here follows, because a server that registers something the record did
// not expect is exactly what a battery row is for.
//
// THE SERVER OFFERS TWO NARROWING SWITCHES AND NEITHER IS USED. `--read-only` would register
// only the fourteen readers, so the six writers would be absent at the root rather than
// merely ungranted — a strictly stronger boundary than this list, of the kind `--read-only`
// gives both Google instances. `--disable-destructive` would drop the five annotated ones.
// Full control was chosen instead, by the operator on 2026-09-21, on the same reasoning that
// made UniFi and Proxmox full control in 0.69.0: the credential is a `cluster-admin`
// ServiceAccount token because debugging a cluster requires writing to it, and the
// declarative changes that matter arrive as reviewable commits through the managed-repo path
// rather than through these tools at all.
//
// WHAT THAT COSTS, NAMED RATHER THAN BURIED. `pods_exec` is arbitrary command execution
// inside any container on the cluster, and it is the sibling of
// `proxmox_execute_vm_command` one list above — between them a single turn can execute code
// in any guest on the hypervisor AND any pod on the cluster. `resources_delete` will delete a
// namespace. Both are reachable from a phone-injectable turn that also reads
// attacker-authored WhatsApp and iMessage bodies. The mitigation that would close that is the
// dedicated sandboxed unix user, which is still not implemented; see SECURITY.md.
//
// NAMED INDIVIDUALLY, NEVER AS `mcp__kubernetes__*`, for the reason the build tools are: a
// wildcard grants whatever the server advertises next, and upstream ships roughly monthly.
// A new tool in a future version must be a decision, and moving this list moves
// `toolset_args`, which costs a live battery re-run — which is the correct price for
// widening what a turn can do to a cluster.
//
// RYBBIT: TWENTY-EIGHT READ TOOLS, AND NO WRITE TOOL AT ANY PRICE.
//
// Rybbit's hosted MCP server, reached with a personal API key, registers only the tools the
// key's scopes allow. On 2026-10-01 a live `tools/list` with the deployment's key returned
// twenty-eight, every one annotated `readOnlyHint: true, destructiveHint: false`, and all
// twenty-eight are granted below. `run_query` is among them: it runs ClickHouse SQL, and the
// server documents and annotates it as read only.
//
// The server's documentation names write tools — goals, funnels, sites, members, teams, and
// user profiles (`identify_user` and `update_user_traits` write too) — and says it has more
// than fifty tools in all. None is granted, and the KEY'S SCOPE is the first layer that keeps
// them out: they are absent from the root, not merely ungranted. This list is the second
// layer, so a key re-issued with wider scopes registers them and still cannot call them.
//
// NAMED INDIVIDUALLY, NEVER AS `mcp__rybbit__*`, for the reason every server here is: a
// wildcard grants whatever the server advertises next, and on this server the next thing
// advertised could be a write tool.
//
// TAG1: SIX READ TOOLS ON TAG1'S PUBLIC WEBSITE, AND NO CONTACT OR WRITE TOOL.
//
// Tag1's public MCP server at `https://www.tag1.com/mcp` is stateless and unauthenticated. On
// 2026-10-02 a live `initialize` and `tools/list` returned six tools, every one annotated
// `readOnlyHint: true`: `search_tag1`, `get_page`, `list_case_studies`, `list_services`,
// `list_products` and `find_expert`. All six are granted below, by name. A tool that writes
// or sends anything, a `request_contact` form above all, is never granted: a phone-injectable
// turn must not be able to submit a contact request to Tag1 in the owner's name.
//
// PLEX: FORTY OF FIFTY-FIVE TOOLS ON THE OWNER'S LAN MEDIA SERVER.
//
// `plex-mcp-server` 1.1.7, behind the `plex-mcp` host launcher. A live `tools/list` on
// 2026-10-04 returned fifty-five tools and NOT ONE CARRIES AN ANNOTATION, so nothing here was
// taken from a hint: each tool was classed by its name, description and parameters. Granted:
// every read and search tool, and every collection, playlist and item-metadata edit, deletes
// of a COLLECTION or a PLAYLIST included, because those remove a grouping and never a file.
// Withheld, fifteen, each named in SECURITY.md with its reason:
//   * media deletion and server maintenance: `media_delete`, `server_empty_trash`,
//     `server_optimize_database`, `server_clean_bundles`, `server_run_butler_task`,
//     `library_refresh`, `library_scan`;
//   * sharing with another user: `playlist_copy_to_user`;
//   * the bridge host's filesystem: `media_get_artwork` WRITES to any `output_dir`, and
//     `media_set_artwork` and `playlist_upload_poster` READ any local file path and upload it,
//     which would make a Plex call a read and write path around every workspace boundary;
//   * playback on a client: `client_start_playback`, `client_control_playback`,
//     `client_navigate`, `client_set_streams`.
// `collection_edit` is granted although it too takes a local `poster_path` and
// `background_path`; it is the one collection editor the server has, and SECURITY.md records
// that residual read path.
//
// CLOCKIFY (HOSTED): RETIRED IN 0.176.0, NOTHING GRANTED.
//
// Clockify's own hosted server (`https://api.clockify.me/mcp-server/mcp`) had all thirteen of
// its tools granted from 0.167.0, its four writes (`start_timer`, `stop_timer`, `log_past_time`,
// `create_project`) included. It left every main turn in 0.176.0 and its thirteen grants went
// with it: `clockify-rs`, below, is the one Clockify server, and it only reads. A test refuses
// any `mcp__clockify__` entry.
//
// HOUSE: ALL TWENTY-FOUR TOOLS ON THE OWNER'S HOUSE MODEL, WRITES INCLUDED.
//
// A live, authenticated `tools/list` against `house-mcp` 0.1.0 on 2026-10-10 returned
// twenty-four tools, none annotated, so none is `destructive` and none needs Codex's approve
// mode. Every one is granted by name, because recording what the owner says about the house is
// the point of the server: the twelve reads (`find`, `get_file`, `get_floor`, `history`,
// `in_space`, `list_files`, `list_sites`, `measure`, `nearest`, `render_plan`, `search_notes`,
// `what_is_at`) and the twelve writes (`add_note`, `create_site`, `delete`, `import_dxf`,
// `import_geojson`, `link_ref`, `restore`, `set_attributes`, `upload_file`, `upsert_floor`,
// `upsert_object`, `upsert_space`). Every write takes a required `reason` the server records,
// and `delete` is a soft delete that `restore` undoes. Never a wildcard.
//
// HEALTHDB: BOTH TOOLS ON THE OWNER'S HEALTH ARCHIVE, READ ONLY.
//
// `jesse-healthdb-mcp` is this repository's own server and its `tools/list` is the closed set in
// `DbTool::ALL` as `HEALTHDB` names it: `healthdb_schema` and `healthdb_query`, both `readOnlyHint`.
// Both are granted by name. The query tool takes caller-written SQL; what keeps it a read is in
// the server (one SELECT/WITH/TABLE/VALUES statement, `BEGIN READ ONLY`, a 15 s timeout, a 500
// row cap) and in the `health_ro` role, not in this list. Never a wildcard.
//
// CLOCKIFY-RS: ALL TWELVE TOOLS OF TAG1'S OWN CLOCKIFY SERVER, EVERY ONE A READ.
//
// A bare environment `tools/list` against `clockify-mcp` 0.5.0 (commit `7255f1d`) on 2026-10-12
// returned twelve tools, every one annotated `readOnlyHint`: `list_users`, `list_user_groups`,
// `hours_by_user`, `monthly_hours`, `detailed_entries`, `resolve_user`, `check`, `trend`,
// `audit`, `projects`, `daily` and `team_summary`. All twelve are granted by name. From 0.176.0
// these are the only Clockify grants. Never a wildcard.
//
// RUNN-RS: ALL THIRTEEN TOOLS OF TAG1'S OWN RUNN SERVER, EVERY ONE A READ.
//
// A bare environment `tools/list` against `runn-mcp` 0.1.2 (commit `c50fa5f`) on 2026-10-16
// returned thirteen tools, every one annotated `readOnlyHint`: `whoami`, `find_people`,
// `person`, `projects`, `project`, `assignments`, `availability`, `time_off`, `actuals`,
// `scheduled_vs_actual`, `utilization`, `skills` and `open_demand`. All thirteen are granted by
// name. The server sends GET requests only. Never a wildcard.
//
// GOOGLE-SHEETS: THIRTEEN OF FOURTEEN, THE ONE GOOGLE INSTANCE THAT WRITES, AND ONLY SHEETS.
//
// `workspace-mcp` 1.23.1 started `--single-user --tools sheets --tool-tier complete` (no
// `--read-only`) in a throwaway credentials directory on 2026-10-16 registered fourteen tools.
// Granted reads: `list_spreadsheets`, `get_spreadsheet_info`, `read_sheet_values`,
// `list_sheet_tables`, `list_spreadsheet_comments`. Granted writes, classed `write` in the row so
// they reach write turns only: `create_spreadsheet`, `create_sheet`, `modify_sheet_values`,
// `append_table_rows`, `format_sheet_range` (bold, colours, number formats, alignment),
// `manage_conditional_formatting`, `resize_sheet_dimensions` and `move_sheet_rows` (rows between
// tabs of one spreadsheet, not a Drive move). DELIBERATELY UNGRANTED: `manage_spreadsheet_comment`,
// because a comment or reply can @mention people and Google mails them, which is a send path.
// `start_google_auth` does not register under `--tool-tier complete`. The service registers no
// tool that shares, moves, trashes or changes permissions on a Drive file, and the token could
// not: its Drive scope is `drive.readonly`. The scopes it requests are `spreadsheets`,
// `spreadsheets.readonly`, `drive.readonly`, `openid`, `userinfo.email` and `userinfo.profile`.
// Why it is a third instance and not a flag on `google` is under GOOGLE-PERSEIDO above and on
// the row in `crate::mcpservers`. Never a wildcard.
//
// DEVJOB: ALL NINE, NAMED ONE BY ONE (0.186.0; reply and cancel 0.197.0; close 0.200.0;
// review and review_reply 0.211.0; priority 0.217.0).
// `devjob_start` starts a
// coding agent on the cluster or the Studio that can push a branch and open a pull request on
// any repository the credential reaches; it is classed `write` in the row, so it reaches write
// turns only. `devjob_reply` (a new round of a Studio run) and `devjob_cancel` (stop one) act on
// runs `devjob_start` could have started, so they are classed `write` beside it and reach exactly
// the turns it reaches, and so does `devjob_close` (mark a settled one closed); the server lists
// the three only with `[hostrun]` on. `devjob_review` (a second model reviews a run, and its
// findings become the run's next round) and `devjob_review_reply` (hand a waiting review off)
// steer a Studio run the same way and are classed `write` beside `devjob_reply`, listed only
// with `[hostrun]` on too. `devjob_priority` (change a queued run's priority, 0.217.0) steers
// the queue the same way and is classed `write` beside them, listed only with `[hostrun]` on.
// `devjob_status` and `devjob_list` only read. The server is `in_process` and is rendered into a
// child's config only with the gateway on and `[devjob] enabled`, so with either off these nine
// names grant nothing.
// Never a wildcard.
//
// KUBERNETES-CLOUD: ALL TWENTY OF TWENTY ON THE CLOUD CLUSTER, AND THE CLUSTER IS THE FENCE
// (0.188.0).
//
// The same pinned `kubernetes-mcp-server` v0.0.67 at `--toolsets core,config`, started through
// `jesse-k8s-cloud-mcp`, which points it at kc1 as the ServiceAccount `jesse:jesse`. A bare
// environment `tools/list` through that launcher on 2026-10-28 returned exactly the twenty
// tools `kubernetes` registers, and all twenty are granted by name, so the six writers reach
// write turns only through the row's classes, as on `kubernetes`. What a tool can DO there is
// not this list's decision: kc1's RBAC gives the identity everything on workloads, their
// Secrets, exec and port-forward in the `work` namespace and a read-only view of the rest
// without Secrets, and its admission policy keeps every pod in `work` on a burst worker
// (k3s repository, `cloud/infrastructure/jesse-access/`). `nodes_log` and
// `nodes_stats_summary` need `nodes/proxy`, which the identity does not hold, so they return
// 403 there by design. Never a wildcard.
//
// KC-BURST: ONE MORE SHELL VERB, ON CLAUDE CODE ONLY (0.188.0). `Bash(kc-burst:*)` lets a turn
// add and remove disposable DigitalOcean workers on kc1 (`up`, `down`, `status`, `gc`). It
// spends money, bounded by the CLI's own caps (at most 10 workers, an 8 hour TTL, 25 EUR a
// run) and by the in-cluster reaper; on kc1 it acts as the ServiceAccount `jesse:kc-burst`,
// which admission policy confines to burst nodes. Granted beside `git`, the one other verb
// that reaches a network service with the bridge's credentials. Codex's shell is an OS
// sandbox, not a grant list, and `direct` has no shell, so neither takes it.
//
// REMINDERS: ALL FIVE TOOLS OF THIS REPOSITORY'S OWN `jesse-reminders-mcp` (0.208.0;
// `add_reminder_note` since 0.249.0).
//
// `create_reminder`, `list_reminders`, `cancel_reminder`, `snooze_reminder` and
// `add_reminder_note`: the server's
// whole `tools/list` (`ReminderTool::ALL`), granted by name and none withheld. They read and
// write `<state_dir>/reminders.json` and nothing else; a reminder becomes a push from the
// bridge's ticker, never a turn. Never a wildcard.
//
// HOUSEDB: BOTH TOOLS ON THE HOUSE HISTORY, READ ONLY (0.215.0).
//
// `jesse-housedb-mcp` is `jesse-healthdb-mcp`'s code over Home Assistant's recorder, and its
// `tools/list` is the closed set `DbTool::ALL` as `HOUSEDB` names it: `housedb_schema` and
// `housedb_query`, both `readOnlyHint`. Granted by name. What keeps the query a read is in the
// server (one statement, `BEGIN READ ONLY`, 15 s, 500 rows) and in the `house_ro` role, not in
// this list. Never a wildcard.
pub const DEFAULT_ALLOWED_TOOLS: &str = "\
Read(//${WORKSPACE}/**),Edit(//${WORKSPACE}/**),\
Grep(//${WORKSPACE}/**),Glob(//${WORKSPACE}/**),\
mcp__qmd__query,mcp__qmd__get,mcp__qmd__multi_get,mcp__qmd__status,\
Skill(diet-logging),\
Bash(git:*),Bash(kc-burst:*),Bash(mv:*),\
Bash(date:*),Bash(cal:*),\
Bash(node vault/generate-diet-today.js:*),\
Bash(node vault/validate-diet-today.js:*),\
Bash(node vault/verify-diet-consistency.js:*),\
Bash(node vault/rotate-currency-summary.js:*),\
Bash(node vault/whatsapp-staleness.js:*),\
Bash(node vault/roll-living-notes.js --daily),\
Bash(./.claude/skills/archive-processing/find-checked-archive-boxes.sh:*),\
Bash(bin/vault-links:*),Bash(./bin/vault-links:*),\
Bash(./.claude/skills/draft-lint/lint-draft.sh:*),\
Bash(./.claude/skills/diet-query/run-week-query.sh:*),\
Bash(./.claude/skills/currency-stats/currency-stats.py:*),\
Bash(./.claude/skills/gh-review/create-pending-review.sh:*),\
Bash(shasum:*),\
Bash(gh pr list:*),Bash(gh pr view:*),Bash(gh pr checks:*),\
Bash(gh issue list:*),Bash(gh issue view:*),\
Bash(gh run list:*),Bash(gh run view:*),\
Bash(gh release list:*),Bash(gh release view:*),Bash(gh repo view:*),\
Bash(gh issue create:*),Bash(gh pr create:*),\
Bash(gh api repos/tag1consulting/jesse-app/pulls:*),\
Skill(health-new-day),Skill(dashboard-regen),Skill(archive-processing),\
Skill(draft-lint),Skill(health-export-import),\
WebSearch,WebFetch,\
mcp__slack__conversations_history,mcp__slack__conversations_replies,\
mcp__slack__conversations_search_messages,mcp__slack__channels_list,\
mcp__slack__channels_me,mcp__slack__users_search,\
mcp__slack__conversations_unreads,\
mcp__browser__browser_navigate,mcp__browser__browser_navigate_back,\
mcp__browser__browser_snapshot,mcp__browser__browser_find,\
mcp__browser__browser_wait_for,mcp__browser__browser_console_messages,\
mcp__browser__browser_network_requests,mcp__browser__browser_network_request,\
mcp__browser__browser_click,mcp__browser__browser_type,\
mcp__browser__browser_fill_form,mcp__browser__browser_press_key,\
mcp__browser__browser_hover,mcp__browser__browser_select_option,\
mcp__browser__browser_drag,mcp__browser__browser_handle_dialog,\
mcp__browser__browser_tabs,mcp__browser__browser_resize,\
mcp__browser__browser_close,mcp__browser__browser_take_screenshot,\
mcp__homeassistant__homeassistant__GetLiveContext,mcp__homeassistant__llm__GetDateTime,\
mcp__homeassistant__todo__get_items,\
mcp__homeassistant__intent__HassTurnOn,mcp__homeassistant__intent__HassTurnOff,\
mcp__homeassistant__intent__HassSetPosition,mcp__homeassistant__intent__HassStopMoving,\
mcp__homeassistant__intent__HassCancelAllTimers,mcp__homeassistant__light__HassLightSet,\
mcp__homeassistant__climate__HassClimateSetTemperature,\
mcp__homeassistant__media_player__HassMediaUnpause,mcp__homeassistant__media_player__HassMediaPause,\
mcp__homeassistant__media_player__HassMediaNext,mcp__homeassistant__media_player__HassMediaPrevious,\
mcp__homeassistant__media_player__HassSetVolume,mcp__homeassistant__media_player__HassSetVolumeRelative,\
mcp__homeassistant__media_player__HassMediaPlayerMute,mcp__homeassistant__media_player__HassMediaPlayerUnmute,\
mcp__homeassistant__todo__HassListAddItem,mcp__homeassistant__todo__HassListCompleteItem,\
mcp__homeassistant__todo__HassListRemoveItem,mcp__homeassistant__assist_satellite__HassBroadcast,\
mcp__roon__hifi_zones,mcp__roon__hifi_now_playing,mcp__roon__hifi_control,\
mcp__roon__hifi_search,mcp__roon__hifi_play,mcp__roon__hifi_status,\
mcp__google__list_calendars,mcp__google__get_events,mcp__google__query_freebusy,\
mcp__google__search_gmail_messages,mcp__google__get_gmail_message_content,\
mcp__google__get_gmail_messages_content_batch,mcp__google__get_gmail_thread_content,\
mcp__google__get_gmail_threads_content_batch,mcp__google__list_gmail_labels,\
mcp__google__search_drive_files,mcp__google__get_drive_file_content,\
mcp__google__get_drive_file_download_url,mcp__google__list_drive_items,\
mcp__google__get_drive_file_permissions,mcp__google__check_drive_file_public_access,\
mcp__google__get_drive_shareable_link,\
mcp__github__actions_get,mcp__github__actions_list,mcp__github__get_commit,\
mcp__github__get_file_contents,mcp__github__get_job_logs,mcp__github__get_latest_release,\
mcp__github__get_release_by_tag,mcp__github__get_tag,mcp__github__list_branches,\
mcp__github__list_commits,mcp__github__list_releases,\
mcp__github__list_repository_collaborators,mcp__github__list_tags,mcp__github__search_code,\
mcp__github__search_commits,mcp__github__search_repositories,\
mcp__github__issue_read,mcp__github__list_issues,mcp__github__search_issues,\
mcp__github__list_issue_fields,mcp__github__list_issue_types,mcp__github__get_label,\
mcp__github__pull_request_read,mcp__github__list_pull_requests,\
mcp__github__search_pull_requests,\
mcp__fastmail__get_mailboxes,mcp__fastmail__search_emails,mcp__fastmail__get_email_content,\
mcp__unifi__unifi_tool_index,mcp__unifi__unifi_execute,mcp__unifi__unifi_batch,\
mcp__unifi__unifi_batch_status,mcp__unifi__unifi_load_tools,\
mcp__routeros__list_devices,mcp__routeros__system_info,mcp__routeros__interfaces,\
mcp__routeros__ip_addresses,mcp__routeros__ip_routes,mcp__routeros__bridges,\
mcp__routeros__neighbors,mcp__routeros__logs,mcp__routeros__config,mcp__routeros__ping,\
mcp__proxmox__proxmox_get_nodes,mcp__proxmox__proxmox_get_node_status,\
mcp__proxmox__proxmox_get_vms,mcp__proxmox__proxmox_get_vm_status,\
mcp__proxmox__proxmox_execute_vm_command,mcp__proxmox__proxmox_get_storage,\
mcp__proxmox__proxmox_get_cluster_status,mcp__proxmox__proxmox_list_templates,\
mcp__proxmox__proxmox_create_lxc,mcp__proxmox__proxmox_create_vm,\
mcp__proxmox__proxmox_get_next_vmid,mcp__proxmox__proxmox_start_lxc,\
mcp__proxmox__proxmox_start_vm,mcp__proxmox__proxmox_stop_lxc,mcp__proxmox__proxmox_stop_vm,\
mcp__proxmox__proxmox_delete_lxc,mcp__proxmox__proxmox_delete_vm,\
mcp__proxmox__proxmox_reboot_lxc,mcp__proxmox__proxmox_reboot_vm,\
mcp__proxmox__proxmox_shutdown_lxc,mcp__proxmox__proxmox_shutdown_vm,\
mcp__proxmox__proxmox_pause_vm,mcp__proxmox__proxmox_resume_vm,\
mcp__proxmox__proxmox_clone_lxc,mcp__proxmox__proxmox_clone_vm,\
mcp__proxmox__proxmox_resize_lxc,mcp__proxmox__proxmox_resize_vm,\
mcp__proxmox__proxmox_create_snapshot_lxc,mcp__proxmox__proxmox_create_snapshot_vm,\
mcp__proxmox__proxmox_list_snapshots_lxc,mcp__proxmox__proxmox_list_snapshots_vm,\
mcp__proxmox__proxmox_rollback_snapshot_lxc,mcp__proxmox__proxmox_rollback_snapshot_vm,\
mcp__proxmox__proxmox_delete_snapshot_lxc,mcp__proxmox__proxmox_delete_snapshot_vm,\
mcp__proxmox__proxmox_create_backup_lxc,mcp__proxmox__proxmox_create_backup_vm,\
mcp__proxmox__proxmox_list_backups,mcp__proxmox__proxmox_restore_backup_lxc,\
mcp__proxmox__proxmox_restore_backup_vm,mcp__proxmox__proxmox_delete_backup,\
mcp__proxmox__proxmox_add_disk_vm,mcp__proxmox__proxmox_add_mountpoint_lxc,\
mcp__proxmox__proxmox_resize_disk_vm,mcp__proxmox__proxmox_resize_disk_lxc,\
mcp__proxmox__proxmox_remove_disk_vm,mcp__proxmox__proxmox_remove_mountpoint_lxc,\
mcp__proxmox__proxmox_move_disk_vm,mcp__proxmox__proxmox_move_disk_lxc,\
mcp__proxmox__proxmox_add_network_vm,mcp__proxmox__proxmox_add_network_lxc,\
mcp__proxmox__proxmox_update_network_vm,mcp__proxmox__proxmox_update_network_lxc,\
mcp__proxmox__proxmox_remove_network_vm,mcp__proxmox__proxmox_remove_network_lxc,\
mcp__proxmox__proxmox_generate_terraform,mcp__proxmox__proxmox_get_task_status,\
mcp__proxmox__proxmox_get_vm_config,mcp__proxmox__proxmox_whoami,\
mcp__proxmox__proxmox_migrate_vm,mcp__proxmox__proxmox_get_guest_ips,\
mcp__proxmox__proxmox_convert_to_template,mcp__proxmox__proxmox_set_cloudinit,\
mcp__proxmox__proxmox_get_rrd_data,mcp__proxmox__proxmox_get_pools,\
mcp__proxmox__proxmox_get_ha_resources,mcp__proxmox__proxmox_get_firewall_rules,\
mcp__whatsapp__search_contacts,mcp__whatsapp__list_messages,mcp__whatsapp__list_chats,\
mcp__whatsapp__get_chat,mcp__whatsapp__get_direct_chat_by_contact,\
mcp__whatsapp__get_contact_chats,mcp__whatsapp__get_last_interaction,\
mcp__whatsapp__get_message_context,\
mcp__imcp__messages_fetch,mcp__imcp__maps_search,\
mcp__google-perseido__list_calendars,mcp__google-perseido__get_events,\
mcp__google-perseido__query_freebusy,mcp__google-perseido__search_gmail_messages,\
mcp__google-perseido__get_gmail_message_content,\
mcp__google-perseido__get_gmail_messages_content_batch,\
mcp__google-perseido__get_gmail_thread_content,\
mcp__google-perseido__get_gmail_threads_content_batch,\
mcp__google-perseido__list_gmail_labels,mcp__google-perseido__search_drive_files,\
mcp__google-perseido__get_drive_file_content,mcp__google-perseido__get_drive_file_download_url,\
mcp__google-perseido__list_drive_items,mcp__google-perseido__get_drive_file_permissions,\
mcp__google-perseido__check_drive_file_public_access,\
mcp__google-perseido__get_drive_shareable_link,\
mcp__build__build_bridge,mcp__build__test_bridge,\
mcp__places__places_search,mcp__places__place_details,\
mcp__inbound__list_attachments,mcp__inbound__fetch_attachment,\
mcp__inbound__attach_file,\
mcp__kubernetes__configuration_view,mcp__kubernetes__namespaces_list,\
mcp__kubernetes__events_list,mcp__kubernetes__projects_list,\
mcp__kubernetes__nodes_log,mcp__kubernetes__nodes_top,\
mcp__kubernetes__nodes_stats_summary,\
mcp__kubernetes__pods_list,mcp__kubernetes__pods_list_in_namespace,\
mcp__kubernetes__pods_get,mcp__kubernetes__pods_log,mcp__kubernetes__pods_top,\
mcp__kubernetes__pods_run,mcp__kubernetes__pods_exec,mcp__kubernetes__pods_delete,\
mcp__kubernetes__resources_list,mcp__kubernetes__resources_get,\
mcp__kubernetes__resources_create_or_update,mcp__kubernetes__resources_scale,\
mcp__kubernetes__resources_delete,\
mcp__rybbit__list_sites,mcp__rybbit__get_site,\
mcp__rybbit__get_overview,mcp__rybbit__get_overview_timeseries,\
mcp__rybbit__get_breakdown,mcp__rybbit__get_live_stats,\
mcp__rybbit__get_event_names,mcp__rybbit__get_errors,\
mcp__rybbit__get_web_vitals,mcp__rybbit__get_retention,\
mcp__rybbit__get_journeys,mcp__rybbit__get_goals,\
mcp__rybbit__get_funnels,mcp__rybbit__analyze_funnel,\
mcp__rybbit__list_segments,mcp__rybbit__apply_segment,\
mcp__rybbit__get_users,mcp__rybbit__get_user,\
mcp__rybbit__list_members,mcp__rybbit__list_teams,\
mcp__rybbit__get_sessions,mcp__rybbit__get_session,\
mcp__rybbit__get_events,mcp__rybbit__get_query_schema,mcp__rybbit__run_query,\
mcp__rybbit__get_annotations,\
mcp__rybbit__get_search_console_status,mcp__rybbit__get_search_console_data,\
mcp__tag1__search_tag1,mcp__tag1__get_page,\
mcp__tag1__list_case_studies,mcp__tag1__list_services,mcp__tag1__list_products,\
mcp__tag1__find_expert,\
mcp__plex__library_list,mcp__plex__library_get_stats,mcp__plex__library_get_details,\
mcp__plex__library_get_recently_added,mcp__plex__library_get_contents,\
mcp__plex__user_search_users,mcp__plex__user_list_all_users,mcp__plex__user_get_info,\
mcp__plex__user_get_on_deck,mcp__plex__user_get_continue_watching,\
mcp__plex__user_get_watch_history,mcp__plex__user_get_statistics,\
mcp__plex__sessions_get_active,mcp__plex__sessions_get_media_playback_history,\
mcp__plex__server_get_plex_logs,mcp__plex__server_get_info,mcp__plex__server_get_bandwidth,\
mcp__plex__server_get_current_resources,mcp__plex__server_get_butler_tasks,\
mcp__plex__server_get_alerts,\
mcp__plex__playlist_list,mcp__plex__playlist_get_contents,mcp__plex__playlist_create,\
mcp__plex__playlist_edit,mcp__plex__playlist_add_to,mcp__plex__playlist_remove_from,\
mcp__plex__playlist_delete,\
mcp__plex__collection_list,mcp__plex__collection_create,mcp__plex__collection_add_to,\
mcp__plex__collection_remove_from,mcp__plex__collection_edit,mcp__plex__collection_delete,\
mcp__plex__media_search,mcp__plex__media_get_details,mcp__plex__media_edit_metadata,\
mcp__plex__media_list_available_artwork,\
mcp__plex__client_list,mcp__plex__client_get_details,mcp__plex__client_get_timelines,\
mcp__house__add_note,mcp__house__create_site,mcp__house__delete,mcp__house__find,\
mcp__house__get_file,mcp__house__get_floor,mcp__house__history,mcp__house__import_dxf,\
mcp__house__import_geojson,mcp__house__in_space,mcp__house__link_ref,mcp__house__list_files,\
mcp__house__list_sites,mcp__house__measure,mcp__house__nearest,mcp__house__render_plan,\
mcp__house__restore,mcp__house__search_notes,mcp__house__set_attributes,\
mcp__house__upload_file,mcp__house__upsert_floor,mcp__house__upsert_object,\
mcp__house__upsert_space,mcp__house__what_is_at,\
mcp__healthdb__healthdb_query,mcp__healthdb__healthdb_schema,\
mcp__clockify-rs__list_users,mcp__clockify-rs__list_user_groups,\
mcp__clockify-rs__hours_by_user,mcp__clockify-rs__monthly_hours,\
mcp__clockify-rs__detailed_entries,mcp__clockify-rs__resolve_user,mcp__clockify-rs__check,\
mcp__clockify-rs__trend,mcp__clockify-rs__audit,mcp__clockify-rs__projects,\
mcp__clockify-rs__daily,mcp__clockify-rs__team_summary,\
mcp__runn-rs__whoami,mcp__runn-rs__find_people,mcp__runn-rs__person,\
mcp__runn-rs__projects,mcp__runn-rs__project,mcp__runn-rs__assignments,\
mcp__runn-rs__availability,mcp__runn-rs__time_off,mcp__runn-rs__actuals,\
mcp__runn-rs__scheduled_vs_actual,mcp__runn-rs__utilization,mcp__runn-rs__skills,\
mcp__runn-rs__open_demand,\
mcp__google-sheets__list_spreadsheets,mcp__google-sheets__get_spreadsheet_info,\
mcp__google-sheets__read_sheet_values,mcp__google-sheets__list_sheet_tables,\
mcp__google-sheets__list_spreadsheet_comments,mcp__google-sheets__create_spreadsheet,\
mcp__google-sheets__create_sheet,mcp__google-sheets__modify_sheet_values,\
mcp__google-sheets__append_table_rows,mcp__google-sheets__format_sheet_range,\
mcp__google-sheets__manage_conditional_formatting,\
mcp__google-sheets__resize_sheet_dimensions,mcp__google-sheets__move_sheet_rows,\
mcp__google-sheets__get_doc_content,mcp__google-sheets__get_doc_as_markdown,\
mcp__google-sheets__inspect_doc_structure,mcp__google-sheets__create_doc,\
mcp__google-sheets__modify_doc_text,mcp__google-sheets__update_paragraph_style,\
mcp__google-sheets__insert_doc_elements,mcp__google-sheets__create_table_with_data,\
mcp__google-sheets__find_and_replace_doc,mcp__google-sheets__create_drive_file,\
mcp__google-sheets__copy_drive_file,\
mcp__kubernetes-cloud__configuration_view,mcp__kubernetes-cloud__namespaces_list,\
mcp__kubernetes-cloud__events_list,mcp__kubernetes-cloud__projects_list,\
mcp__kubernetes-cloud__nodes_log,mcp__kubernetes-cloud__nodes_top,\
mcp__kubernetes-cloud__nodes_stats_summary,\
mcp__kubernetes-cloud__pods_list,mcp__kubernetes-cloud__pods_list_in_namespace,\
mcp__kubernetes-cloud__pods_get,mcp__kubernetes-cloud__pods_log,mcp__kubernetes-cloud__pods_top,\
mcp__kubernetes-cloud__pods_run,mcp__kubernetes-cloud__pods_exec,mcp__kubernetes-cloud__pods_delete,\
mcp__kubernetes-cloud__resources_list,mcp__kubernetes-cloud__resources_get,\
mcp__kubernetes-cloud__resources_create_or_update,mcp__kubernetes-cloud__resources_scale,\
mcp__kubernetes-cloud__resources_delete,\
mcp__reminders__create_reminder,mcp__reminders__list_reminders,\
mcp__reminders__cancel_reminder,mcp__reminders__snooze_reminder,\
mcp__reminders__add_reminder_note,\
mcp__housedb__housedb_query,mcp__housedb__housedb_schema,\
mcp__search__web_search,\
mcp__devjob__devjob_start,mcp__devjob__devjob_status,mcp__devjob__devjob_list,\
mcp__devjob__devjob_reply,mcp__devjob__devjob_cancel,mcp__devjob__devjob_close,\
mcp__devjob__devjob_review,mcp__devjob__devjob_review_reply,\
mcp__devjob__devjob_priority";

// Defense-in-depth: tools that must never run from the bridge even if they slip
// into the allowlist. Override with JESSE_DISALLOWED_TOOLS.
//
// WebFetch was the sole entry until 0.57.0, as "the SSRF / data-exfiltration
// surface the Ask/Tell workflows don't need". That rationale is SUPERSEDED, not
// refuted: read-only web access became a wanted capability, so the premise
// "don't need" stopped holding. The surface it named is real and still present,
// and is accepted rather than mitigated — see SECURITY.md "Web access".
//
// THIS LIST MUST NEVER BE EMPTY, and NotebookEdit is here to keep it non-empty.
// `env_string` trims and treats blank as unset, and the field falls back with
// `unwrap_or_else(|| DEFAULT_DISALLOWED_TOOLS)` — so a deployment setting
// JESSE_DISALLOWED_TOOLS="" would silently RESTORE this default and re-arm the
// WebFetch deny with no error anywhere. The same trap applies to emptying the
// const itself. NotebookEdit is a safe placeholder: nothing in the allowlist
// grants it, so denying it shadows no grant (unlike bare `Bash`, below).
//
// Bare `Bash` is deliberately NOT here. Listing it removes the entire Bash tool
// class — which shadows EVERY scoped `Bash(<verb>:*)` grant in the allowlist
// above (git for code review, the three node diet-cache scripts, date/cal for the
// clock header, the read-only inspection verbs). Verified on the Studio
// (claude 2.1.199, 2026-07-04): with `Bash` denied, even `Bash(date:*)` reports
// "no Bash tool" — the scoped grants become dead. Unscoped Bash is still blocked
// WITHOUT this entry: under `--permission-mode default` a Bash command matching
// no scoped allow entry raises a permission prompt, which a headless (`-p`) phone
// turn cannot answer, so it is denied. Default-deny + the scoped allowlist is the
// real least-privilege boundary; denying the tool class only breaks the scoped
// grants (and silently broke diet-logging + the clock verbs until this fix).
pub const DEFAULT_DISALLOWED_TOOLS: &str = "NotebookEdit";

#[derive(Clone)]
pub struct Config {
    pub token: String,
    pub vault: String,
    // The bridge user's HOME, resolved ONCE at startup. Claude Code's session
    // transcripts live under `<home>/.claude/projects/…`, so every session-path
    // lookup (`sessions_dir`, `session_transcript_exists`, the GC sweep) reads THIS
    // rather than the process env at call time. HOME never changes during a run, so
    // this is behavior-identical in production; capturing it makes the session paths
    // deterministic and testable without mutating a process-global.
    pub home: String,
    pub bind: String,
    pub port: u16,
    pub claude_bin: String,
    /// The `codex` binary, for models whose harness is [`CODEX_ID`]. One variable per
    /// harness, mirroring `claude_bin` — see [`harness_bin_env`]. Only consulted for a
    /// harness some configured model actually references, so a Codex-free config never
    /// demands it be present.
    pub codex_bin: String,
    /// The ordered candidate list for work the user did NOT choose a model for
    /// (`offload_order` in the config file). Empty by default, which routes every such job
    /// to ambient — byte-for-byte the behavior before this key existed.
    ///
    /// It governs ONLY routed jobs. A main turn runs on the model the chip selected or it
    /// fails; see [`crate::routing`] for why that boundary matters and what erodes it.
    pub offload_order: Vec<String>,
    /// Live usage and quota: the operator's Fireworks account id (`[quota]`,
    /// `JESSE_FIREWORKS_ACCOUNT_ID`) and the snapshot TTL override (`JESSE_QUOTA_TTL_SECS`).
    /// See [`crate::quota`].
    pub quota: QuotaSettings,
    /// The house model (`[house]`): absent, ready, or refused at startup. See
    /// [`crate::HouseConfig`]. Holds the token, which is why `Config` has no `Debug`.
    pub house: HouseConfig,
    /// The health archive (`[healthdb]`): absent, ready, or refused at startup. See
    /// [`crate::HealthDbConfig`]. Ready holds the connection URL, which carries a password.
    pub healthdb: HealthDbConfig,
    /// The house history's read-only role (`[housedb]`): absent, ready, or refused at startup.
    /// See [`crate::HouseDbConfig`]. Ready holds two PATHS, never the URL.
    pub housedb: HouseDbConfig,
    /// The tool gateway (`[gateway]`, `[mcp.<name>]`): off unless the table turns it on. See
    /// [`crate::gateway`].
    pub gateway: crate::gateway::GatewaySettings,
    /// Coding agents on the cluster (`[devjob]`): off unless the table turns it on, and refused at
    /// boot without the gateway. See [`crate::devjob`].
    pub devjob: crate::devjob::DevJobSettings,
    /// Coding agents on the Studio (`[hostrun]`): off unless the table turns it on. See
    /// [`crate::hostrun`].
    pub hostrun: crate::hostrun::HostRunSettings,
    /// Alertmanager's webhook (`[alerts]`): off unless the table turns it on and names a token
    /// file. See [`crate::alerts`].
    pub alerts: crate::alerts::AlertsConfig,
    /// The per-turn run limit in seconds (`JESSE_TIMEOUT`, default
    /// [`DEFAULT_TIMEOUT_SECS`], clamped to `[1, HARD_TIMEOUT_CEILING]`).
    pub timeout_secs: u64,
    /// How many assistant text blocks the cut-off turn's partial-answer ring retains
    /// (`JESSE_PARTIAL_BLOCKS`, default [`DEFAULT_PARTIAL_BLOCKS`], floored at 1).
    /// See [`crate::turntrace`].
    pub partial_blocks: usize,
    /// Byte cap on that retained text (`JESSE_PARTIAL_BYTES`, default
    /// [`DEFAULT_PARTIAL_BYTES`]). Zero is honoured — it retains the counts and drops the
    /// text, which is a legitimate posture for a deployment that wants no answer text on a
    /// failure body.
    pub partial_bytes: usize,
    // Comma-separated tool allowlist passed to `claude --allowedTools`.
    pub allowed_tools: String,
    // Comma-separated tool denylist passed to `claude --disallowedTools`.
    pub disallowed_tools: String,
    /// Per-model concurrency slots and the global ceiling — see [`crate::slots`].
    ///
    /// Replaces the single `max_concurrency` semaphore this field used to be. That key's
    /// comment said what it was really doing: "a single global write lock, so at most one
    /// turn runs (and can rewrite vault files) at a time". It was standing in for a vault
    /// write lock the bridge did not have; now it has one ([`crate::writelock`]).
    pub concurrency: ConcurrencySettings,
    // Depth of the wait queue in front of the concurrency semaphore. When no
    // permit is free, up to this many turns may wait for one; beyond it, load is
    // shed with 429 (the pre-queue behavior). Floor 0 → no queue.
    pub max_queued: usize,
    // Per-service rate ceiling (requests accepted per rolling minute). Bursts
    // beyond this are rejected with 429.
    pub rate_per_min: u32,
    // How long a completed/failed job stays retrievable before TTL eviction when
    // it has NEVER been fetched. The clock starts at first retrieval, not at
    // completion, so an unfetched reply survives the full window.
    pub job_ttl_secs: u64,
    // Once a completed job has been fetched once, how much longer it's kept (a
    // short grace so a re-poll still works) instead of the full TTL.
    pub retrieval_grace_secs: u64,
    // Age, in DAYS, past which the background session GC sweep reclaims a
    // vault-project Claude Code session jsonl (env `JESSE_SESSION_TTL_DAYS`,
    // default `DEFAULT_SESSION_TTL_DAYS` = 90). The sweep keys on file mtime, and
    // resuming a session touches its mtime, so a session younger than this is
    // NEVER deleted — only orphaned transcripts older than the TTL are reclaimed.
    pub session_ttl_days: u64,
    // Directory under which completed job results are persisted (one JSON file
    // per job, under `<state_dir>/jobs`) so a bridge restart / laptop reboot
    // doesn't lose a finished-but-unretrieved reply. None disables persistence
    // (in-memory only). Defaults to `$HOME/.jesse-bridge`. Only the finished
    // result + metadata is written — never the bearer token or any secret.
    pub state_dir: Option<String>,
    // Attachment caps (see the DEFAULT_MAX_ATTACHMENT* consts). Decoded sizes.
    pub max_attachments: usize,
    pub max_attachment_bytes: usize,
    pub max_attachments_total_bytes: usize,
    // Document text caps (see `DEFAULT_DOCUMENT_TEXT_CHARS` and
    // `DEFAULT_DOCUMENT_TEXT_TOTAL_CHARS` in `documents`). Characters of EXTRACTED text,
    // per document and per turn; a cut is noted in the prompt, never silent.
    pub document_text_chars: usize,
    pub document_text_total_chars: usize,
    // PER-TURN artifact caps (see the DEFAULT_MAX_ARTIFACT* consts in `artifacts`):
    // how many files one turn may return, how big any one may be, and how big they may
    // be combined. Three budgets, none of which substitutes for the others. On-disk
    // sizes — nothing about this channel is base64.
    pub max_artifacts: usize,
    pub max_artifact_bytes: u64,
    pub max_artifacts_total_bytes: u64,
    // SERVER-SIDE artifact budgets: how long a stored artifact is kept, and the total
    // size high-water mark past which oldest-first eviction runs. Enforced by
    // `ArtifactStore::evict`, on the same cadence as `JobStore::evict_expired`.
    pub artifact_ttl_days: u64,
    pub artifact_store_max_bytes: u64,
    // Base directory for per-request attachment scratch dirs. None → the system
    // temp dir. Set JESSE_SCRATCH_DIR to point this at a sandbox-mounted path if
    // the bridge is ever confined so it can't read the system temp dir.
    pub scratch_dir: Option<String>,
    // Recorded-audio transcription on this machine (`JESSE_SPEECH*`): the intake and models
    // directories under the state dir, the audio cap, the tier and the second reading. See
    // `crate::speech::SpeechConfig`.
    pub speech: crate::speech::SpeechConfig,
    // Whether the hosted MICRONUTRIENT COMPLETION pass runs on the local diet route
    // (env `JESSE_DIET_MICRO_COMPLETE`, default TRUE — off is the old, broken
    // behavior in which a locally-logged row kept three or more knowable nutrient
    // columns blank). When on, the same hosted verify call that judges macros also
    // returns food-composition values for the EXPECTED nutrient columns an extracted
    // row left BLANK, and the bridge merges them blank-only (see
    // `dietlog::complete_food_micros`).
    //
    // WHICH FLAG OWNS WHAT — this one owns the OUTPUT SHAPE, not model selection, which
    // is why it survives the removal of the role backends:
    //   * the verify GATE's posture is the EXTRACTING MODEL'S LEVEL (see
    //     `routing::skips_verification`): at `Write` the extraction is taken as-is,
    //     below it the hosted verdict is mandatory and blocking before anything is
    //     appended. That replaced the `JESSE_DIET_PROBATION` flag, which asked where
    //     the extraction ran rather than what the model was trusted with.
    //   * `diet_micro_complete` owns NUTRIENT COMPLETION: whether blank expected
    //     nutrient columns get filled from the hosted call.
    // So a `Write` extractor that skips verification still gets completion on every
    // local-route food row.
    pub diet_micro_complete: bool,
    // Optional path to an MCP config JSON declaring exactly the qmd vault-search
    // server, layered onto the vault-QA child via `--mcp-config` (env
    // `JESSE_VAULTQA_MCP_CONFIG`). When unset the child loads NO MCP servers (the
    // empty-servers const) and runs on the three read-only built-ins alone — qmd is
    // simply absent, never an error. Only the vault-QA child ever reads this.
    pub vaultqa_mcp_config: Option<String>,
    // The MCP server set for the TODAY-BRIEF child (env `JESSE_TODAY_BRIEF_MCP_CONFIG`),
    // mirroring `vaultqa_mcp_config` above. Unset — the shipped default — means the
    // child loads NO MCP servers and answers from the three read-only built-ins alone.
    //
    // THIS IS A DORMANT SEAM AND SETTING IT REFUSES TO START. The brief would judge
    // "is this still open?" far better if it could search the owner's own sent
    // replies, because the notes routinely record a request and miss the answer. But
    // the only certified read-only rows are (Basic, none) and (Read, none): every
    // message-carrying set the record vouches for is a MAIN-TURN set that also grants
    // tools which SEND. Pointing this at one would widen a background child's posture
    // to "can message people" without a battery ever having probed it, and
    // `levelgate` would not catch it — an MCP set is deliberately outside the
    // capability gate (see `REMOVED_ROLE_ENV_VARS`). So the plumbing is here, the
    // refusal is in `validate_today_brief_mcp`, and turning it on is what it has
    // always been for a new server set: a code change, a battery re-run, and a
    // committed record. See SECURITY.md.
    pub today_brief_mcp_config: Option<String>,
    // WHO THE OWNER IS, PER CHANNEL (`USER_GOOGLE_EMAIL` + `JESSE_OWN_IDENTITIES`).
    //
    // Keyed by `MessageChannel::key()`; each value is every address, handle or number
    // that IS the owner on that channel. It exists for one check, in
    // `todaybrief::validate`: a cited message counts as evidence only when the OWNER
    // SENT IT, and a message received — however relevant — is not evidence that they
    // acted on it.
    //
    // IT COMES FROM CONFIGURATION AND NEVER FROM THE MODEL, which is the whole reason
    // it is a config field rather than something the brief turn is asked to report. A
    // model asked "is this address you?" will say yes; it has every incentive to, since
    // saying yes is what lets it close the item.
    //
    // An empty or unparseable table FAILS CLOSED: no identity matches, so every message
    // citation is dropped, every verdict resting on one falls to `low`, and nothing
    // auto-closes. That is why a bad value warns rather than refusing to boot — the
    // degraded state is the safe one, and it is the state a deployment that has not
    // configured this is already in.
    pub own_identities: HashMap<String, Vec<String>>,
    // Whether a `done`/`moot` verdict whose NEWEST evidence is a MESSAGE may actually
    // close an item (`JESSE_TODAY_BRIEF_MESSAGE_CLOSES=1`). Default FALSE.
    //
    // Note evidence closes items exactly as it did before; this gates only the new
    // path. `WeedAction::Close` has never fired end to end against a real day file, and
    // sent-message search is the first thing that will produce high-confidence closes in
    // numbers — so it gets a week of MARKING before it gets a week of CLOSING. With the
    // flag unset such a verdict is recorded as "maybe done", carrying its citation.
    pub today_brief_message_closes: bool,
    /// **THE SHARED INSTRUCTION BUNDLE'S SOURCE ROOT** (`JESSE_RULES_ROOT`), or `None` when
    /// the feature is not configured on this deployment.
    ///
    /// The directory holding `jesse-rules.toml`, the canonical rule sources it names, and the
    /// two generated entry documents the harnesses discover. In the deployed shape it is the
    /// same directory as [`Config::vault`], because that is the working directory a main turn
    /// runs in and therefore the only place a `CLAUDE.md` or an `AGENTS.md` is discovered
    /// from. It is a SEPARATE setting anyway, and that is the point: a rules root is
    /// something an operator publishes into, so deriving it from the vault would turn "this
    /// deployment has not adopted the bundle yet" into "this deployment refuses its own
    /// turns".
    ///
    /// What it changes when set, and nothing else:
    ///   * a turn at [`Capability::Read`] or above whose working directory IS this root
    ///     verifies the bundle before the child is spawned, and is refused with an actionable
    ///     error if it is missing, stale, hand-edited, over budget or half-published
    ///     (see `rules::preflight`);
    ///   * a write-capable turn's `jesse-hook` command line carries `--rules <root>`, which
    ///     is what puts the enforceable checks on that turn's tool calls.
    ///
    /// Unset: every path is byte for byte what it was before the bundle existed. That is also
    /// the rollback, and it needs no rebuild.
    pub rules_root: Option<String>,
    // Optional MCP config for the MAIN turn — a file path or inline JSON, the same two
    // forms `--mcp-config` accepts and the same resolution as `vaultqa_mcp_config` (env
    // `JESSE_MAIN_MCP_CONFIG`). Unlike the vault-QA child, unset does NOT mean "no
    // servers": the main path REQUIRES qmd, so unset falls back to
    // `claude::MAIN_CHILD_MCP_CONFIG` (qmd only). Either way the main turn carries
    // `--strict-mcp-config`, so the ambient user/project scopes — the account-level
    // cloud connectors and playwright — never load. Set this when `qmd` is not on
    // the bridge's PATH (launchd's PATH is narrower than a login shell's).
    pub main_mcp_config: Option<String>,
    // Whether the bridge appends a one-line provenance BADGE to each delivered
    // `POST /jesse/jesse` reply (env `JESSE_MODEL_BADGE`, default TRUE). Display
    // only: it names which backend produced the delivered text (`[local · vault · …]`,
    // `[local · diet · … + hosted verify]`, `[hosted · …]`) and is derived from the
    // bridge's own turn state, never from model output. `off` reproduces today's
    // exact reply text. Never applies to the title endpoint.
    pub model_badge: bool,
    // Optional absolute path to a structured-metrics JSONL file (env
    // `JESSE_METRICS_LOG`; see [`metrics`]). `None` (unset, the default) → ZERO metrics
    // writes: the metrics path is dormant, same soft-failure semantics as the other
    // envs. When `Some`, the bridge appends one JSON line per gated/routed/emergency
    // turn at the reply-finalization point the badge uses. Content-free (never the
    // question, answer, or tokens). A write failure logs to stderr and never disturbs
    // the reply.
    pub metrics_log: Option<String>,
    // Whether the EMERGENCY local fallback is armed (env `JESSE_EMERGENCY_LOCAL` =
    // `on|off`, default OFF). When on AND the vault-QA triple is also set (which
    // supplies the backend + read-only child), a hosted turn that fails TRANSPORT-class
    // (spawn/network/timeout/5xx/429/quota/auth — never a completed turn) is answered
    // best-effort by the local read-only child (Ask) or queued for later verify (diet
    // Tell) instead of surfacing the outage. Inert unless BOTH this flag and the
    // vault-QA backend are set; unset → every path is byte-for-byte today's behavior.
    pub emergency_local: bool,
    // Whether the bridge-side CONTEXT LEDGER is active (env `JESSE_CONTEXT_CARRY` =
    // `on|off`, DEFAULT ON). It fixes a live defect: a locally served turn never
    // entered the thread's hosted session, so the next hosted follow-up lost the
    // earlier turn. On → the ledger records each delivered ask/tell turn, injects a
    // catch-up block into the next hosted turn and a recent-conversation block into
    // the local children, and mints a synthetic thread id for a fresh locally-served
    // turn. Off is the ROLLBACK: byte-for-byte today's behavior — no ledger reads or
    // writes, no `context.json`, no synthetic ids, no injected blocks. Default ON
    // follows the badge's default-on precedent because this repairs a live bug.
    pub context_carry: bool,
    // Opt-in SHADOW-comparison backend override (env `JESSE_SHADOW_*`, same
    // all-or-nothing `Option<(base_url, auth_token, model)>` triple as the vault-QA
    // backend). When `Some`, a SAMPLED subset of eligible ask turns is mirrored —
    // AFTER the hosted answer is delivered — to this backend through a contained
    // read-only child, and both answers plus timing/usage are appended to the local
    // shadow log for offline judging. Nothing about the delivered answer, its
    // latency, its badge, or any production route changes. THE TRIPLE IS THE KILL
    // SWITCH: unset any one var → `None` → not a single turn is mirrored,
    // byte-for-byte today's behavior. The production intent is the gateway URL, the
    // gateway token, and the `fw-glm` model alias (the bridge never carries a
    // Fireworks credential — only the gateway URL + token). See [`shadow`].
    pub shadow_backend: Option<(String, String, String)>,
    // Percentage of ELIGIBLE ask turns mirrored to the shadow backend (env
    // `JESSE_SHADOW_SAMPLE_PCT`, default 100, clamped to `[0, 100]`). The decision is
    // per turn via a DETERMINISTIC hash of the turn id (`shadow_sampled`), so it is
    // reproducible and never an RNG. 0 → nothing is mirrored even when armed; 100 →
    // every eligible turn. Inert unless `shadow_backend` is set.
    pub shadow_sample_pct: u8,
    // Absolute path to the shadow pair log (env `JESSE_SHADOW_LOG`, default
    // `~/Library/Logs/jesse-shadow/shadow.jsonl`, `~` expanded, parent created on
    // first write). One JSON line per mirrored pair; created mode 0600 (it holds
    // vault-derived answer text — it stays local and the bridge never sends it
    // anywhere). Inert unless `shadow_backend` is set.
    pub shadow_log: String,
    // Wall-clock budget for one shadow child (env `JESSE_SHADOW_TIMEOUT_SECS`,
    // default 120). A timeout records an INCOMPLETE pair and never retries. Inert
    // unless `shadow_backend` is set.
    pub shadow_timeout_secs: u64,
    // The resolved personalization: owner name/pronoun, languages, and extra diet
    // vocabulary. Loaded from generic built-in defaults → `jesse.local.toml`
    // `[persona]` → environment (see [`Persona::load`]). A fresh clone with no
    // local file resolves to the generic default ("the user"), so no personal fact
    // is ever compiled in — personalization is pure runtime DATA.
    pub persona: Persona,
    // The built-in scheduler's validated `[[schedule]]` jobs, read from the SAME overlay
    // file the persona and the model registry come from. An `Arc` because the scheduler
    // task holds it for the life of the process and every turn's config clone must not
    // copy it. Empty for a deploy that declares no jobs, which is exactly the pre-0.79.0
    // bridge: no tick task is started at all. See [`crate::schedule`].
    pub schedule: Arc<Schedule>,
    // The set of models the CONVERSATION (main turn + its subagents) can be switched
    // onto, built once from `JESSE_MODEL_*` env at startup (see [`ModelRegistry`]).
    // Always holds the ambient `opus` default; `glm-5.2` / `kimi-k3` / `local` are
    // present-but-unavailable until their triples resolve. Distinct from the cheap-role
    // offload backends above, which the switch never touches. Holds no persisted secret
    // — the ACTIVE selection lives in the `ModelStore` (ids + booleans only).
    pub model_registry: ModelRegistry,
    // Global knobs for the vision-helper layer (PDF page cap / DPI, helper output-token
    // cap, per-call timeout). Env-tunable, bounded (see [`resolve_vision_config`]).
    // Entirely inert unless a text model is paired with a helper and a turn carries an
    // attachment; every non-vision path ignores it.
    pub vision: VisionConfig,
    // The agent programs the bridge knows how to spawn, built ONCE at startup and read-only
    // afterwards — the same lifecycle as `model_registry`, and for the same reason (a
    // registry of implementations, not a setting). Exactly one is registered today,
    // `claude-code`, and no env or wire field selects another. It lives here rather than in
    // `AppState` so every path that already carries a `&Config` — the turn driver, the
    // resume check, the GC sweep — can ask which harness serves it without a new argument.
    pub harnesses: Arc<HarnessRegistry>,
    /// The `[direct]` table — the vault settings every `direct` turn runs under. Inert on a
    /// deployment with no direct model. See [`DirectSettings`].
    pub direct: DirectSettings,
}

impl Config {
    /// Resolve the base directory under which per-request scratch dirs are
    /// created: `JESSE_SCRATCH_DIR` if set, else the system temp dir.
    pub fn scratch_base(&self) -> PathBuf {
        self.scratch_dir
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
    }

    /// The INBOUND STAGING DIRECTORY: `<vault>/.jesse-inbound`.
    ///
    /// Under the vault rather than the temp dir on purpose, and that is Piece 1 of the
    /// inbound-document change: a child's reads are scoped to its working directory
    /// (`Read(./**)` at [`Capability::Read`], `Read(//${WORKSPACE}/**)` at `Write`), so a
    /// fetched file in `/tmp` is refused at the permission layer no matter who fetched it.
    /// Staging inside the workspace puts the file inside a scope that already exists instead
    /// of widening one. See [`crate::InboundStaging`] for the 0700/0600 posture and the
    /// retention sweep that bounds it.
    pub fn inbound_dir(&self) -> PathBuf {
        PathBuf::from(&self.vault).join(INBOUND_DIR_NAME)
    }

    /// The directory under which per-job result files are written, or `None`
    /// when persistence is disabled. `<state_dir>/jobs` keeps the job store's
    /// files in their own subdir so the state dir can hold other things later.
    pub fn jobs_dir(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("jobs"))
    }

    /// The directory the artifact return channel stores returned files under
    /// (`<state_dir>/artifacts`, a sibling of `jobs/`), or `None` when persistence is
    /// disabled.
    ///
    /// `None` is the CHANNEL'S KILL SWITCH, not a degraded mode with a workaround: with
    /// nowhere to move a swept file to, [`artifact_route`] returns
    /// [`ArtifactRoute::None`], no staging directory is created, no prompt fragment is
    /// added and no reply carries metadata. That is the same degradation the job / title
    /// / device / flag stores already have.
    pub fn artifacts_dir(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("artifacts"))
    }

    /// The strand tick ledger: every strand step that has started its turn, and the
    /// ticks still settling (a sibling of `device.json`), or `None` when persistence
    /// is disabled. See [`crate::strandticks`].
    /// The ids of the app's vault writes already applied (`POST /jesse/vault/writes`), so a
    /// resent record changes nothing. Sibling of `strand-ticks.json`.
    pub fn vault_writes_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("vault-writes.json"))
    }

    pub fn strand_ticks_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("strand-ticks.json"))
    }

    /// The file the registered APNs device token is persisted to (sibling of the
    /// `jobs/` dir), or `None` when persistence is disabled. One file, one token.
    pub fn device_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("device.json"))
    }

    /// The append-only per-turn timing log (a sibling of `device.json`), or `None` when
    /// persistence is disabled — then timing records are in-memory only for the life of
    /// the process, the same degradation the job/title/device stores have. One JSON line
    /// per turn; pruned to [`TIMING_RETENTION_DAYS`] at startup. See [`crate::turntrace`].
    pub fn turn_timing_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join(TURN_TIMING_FILE))
    }

    /// The file the server-side session titles are persisted to (sibling of the
    /// `jobs/` dir and `device.json`), or `None` when persistence is disabled —
    /// then titles are in-memory only, the same degradation the job store has.
    pub fn titles_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("titles.json"))
    }

    /// The file the scheduler's per-job record is persisted to (a sibling of
    /// `flags.json`), or `None` when persistence is disabled — in which case a restart
    /// loses every last-run time, so a missed fire cannot be caught up and the first
    /// occurrence after a restart is resolved forward from boot. Holds ids, timestamps,
    /// outcomes and reasons; never a prompt, a reply, or a secret.
    pub fn schedule_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("schedule.json"))
    }

    /// The APPEND-ONLY fire ledger: one line per scheduled occurrence that reached an
    /// outcome, at `$JESSE_VAULT/<VAULT_SUBDIR>/Inbox/scheduled-jobs-ledger.jsonl`. Note the
    /// `VAULT_SUBDIR` hop: `cfg.vault` is the REPO root, and the notes live one level down.
    ///
    /// IN THE VAULT, NOT THE STATE DIR, AND THAT IS THE WHOLE POINT. `schedule.json` keeps
    /// exactly ONE record per job and overwrites it on the next fire, so it can answer
    /// "what happened last time" and can never answer "has this job run at all this
    /// month". That gap is how `overnight-tag1-status` went four Fridays without firing
    /// and `overnight-vault-lint` broke a seven-night streak, both unnoticed: nothing on
    /// disk recorded a NON-event, and the only evidence of a job was the output file it
    /// wrote, which is absent for exactly the runs you most need to see. The ledger lives
    /// beside the outputs so the morning roll-up can read fires and outputs together, and
    /// it is authoritative over inferring a fire from an output file's mtime.
    pub fn schedule_ledger_file(&self) -> Option<PathBuf> {
        (!self.vault.is_empty()).then(|| {
            PathBuf::from(&self.vault)
                .join(VAULT_SUBDIR)
                .join("Inbox/scheduled-jobs-ledger.jsonl")
        })
    }

    /// The file the per-session favorite / archived flags are persisted to (a
    /// sibling of `titles.json`), or `None` when persistence is disabled (then the
    /// flags are in-memory only), the same degradation the job/title/device stores
    /// have. Holds only the two booleans and their change timestamps, never a secret.
    pub fn flags_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("flags.json"))
    }

    /// The file the global model selection is persisted to (a sibling of `flags.json`),
    /// or `None` when persistence is disabled (then the selection is in-memory only and
    /// resets to `opus` on restart), the same degradation the job / title / device / flag
    /// stores have. Holds only the active id and per-model write booleans, never a secret.
    pub fn model_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("model.json"))
    }

    /// The file the AWAY PROFILE is persisted to (a sibling of `model.json`), or `None`
    /// when persistence is disabled — then the profile is in-memory only and a restart
    /// brings the bridge home, which is the safe direction to fail: the wrong zone for one
    /// restart beats the wrong zone until someone notices. Holds a zone name, two instants
    /// and a short label; never a secret.
    pub fn profile_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("profile.json"))
    }

    /// The file the per-session deletion tombstones are persisted to (a sibling of
    /// `flags.json`), or `None` when persistence is disabled (then tombstones are
    /// in-memory only), the same degradation the job / title / device / flag stores
    /// have. Holds only a session_id and the unix-millis delete time, never a secret.
    pub fn deletions_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("deletions.json"))
    }

    /// The file the conversation list's change numbers are persisted to (a sibling of
    /// `flags.json`), or `None` when persistence is disabled (then a restart costs each client
    /// one full list). Holds conversation ids, row hashes and numbers, never content.
    pub fn list_changes_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("list-changes.json"))
    }

    /// The file the conversation registry is persisted to (a sibling of `titles.json`),
    /// or `None` when persistence is disabled (then the registry is in-memory only and
    /// every transcript is re-adopted on restart), the same degradation the job / title /
    /// device / flag stores have. Holds conversation ids, the Claude session ids bound to
    /// them, and timestamps: never conversation content and never a secret.
    pub fn conversations_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("conversations.json"))
    }

    /// The file the context ledger is persisted to (a sibling of `titles.json`),
    /// or `None` when persistence is disabled — then the ledger is in-memory only,
    /// the same degradation the job/title/device stores have. Holds conversation
    /// content (the ledger's whole point), so it stays in the state dir and never
    /// reaches the metrics log, provenance, or any other log line.
    pub fn context_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("context.json"))
    }

    /// The file the day-file intent journal is persisted to (a sibling of
    /// `flags.json`), or `None` when persistence is disabled.
    ///
    /// With no state dir there is NO journal, and the write path degrades to
    /// apply-immediately: a mutation still lands, but a tap that races a running
    /// turn can still be clobbered and nothing replays it. That is the same
    /// degradation every other store has, and it is the reason a real deploy
    /// configures a state dir — see `SECURITY.md`.
    ///
    /// Holds item identity (section, lead, `(Added …)` date) and the app's own
    /// evidence text: vault CONTENT, so it stays in the state dir and never
    /// reaches a log line, the metrics log, or provenance.
    pub fn today_intents_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("today-intents.json"))
    }

    /// The file the per-item Today BRIEFS are cached in (a sibling of
    /// `today-intents.json`), or `None` when persistence is disabled — then briefs are
    /// in-memory only and a restart regenerates them, the same degradation every other
    /// store has.
    ///
    /// **In the state dir, never in the notes tree.** A brief is derived from vault
    /// content and would look at home beside the note it describes, but writing it
    /// there would put generated text in a file a person edits, a third-party tool
    /// syncs and the autocommit timer watches — and would make this feature a second
    /// writer of the vault. It holds vault CONTENT (the answers quote the notes), so it
    /// stays here and never reaches a log line, the metrics log, or provenance.
    pub fn briefs_file(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("today-briefs.json"))
    }

    /// The vault write lock's broker socket.
    ///
    /// Under the STATE DIR, which is what makes it reachable by BOTH harnesses' hooks — a
    /// Codex child's own sandbox cannot write here, but its hook subprocess is not sandboxed
    /// and can (measured on codex-cli 0.146.0). Never in the vault: that would put lock state
    /// in the tree git and the autocommit timer watch. See [`crate::writelock`].
    pub fn writelock_socket(&self) -> Option<PathBuf> {
        self.state_dir
            .as_deref()
            .map(|d| PathBuf::from(d).join("writelock.sock"))
    }

    /// Resolve the per-model slot plan, or every problem with it.
    ///
    /// Called twice on purpose: once by the startup gate in `main`, which turns the errors
    /// into a refusal to start, and once by [`AppState::new`], where it is guaranteed to
    /// succeed because the gate already ran.
    pub fn slot_plan(&self) -> Result<SlotPlan, Vec<String>> {
        resolve_slot_plan(
            &self.model_registry,
            &HarnessRegistry::for_models(
                self.model_registry
                    .models
                    .iter()
                    .map(|m| m.harness.as_str()),
            ),
            &self.concurrency,
            &|var| std::env::var(var).ok(),
        )
    }
}

/// Clamp a requested per-turn timeout into a sane, bounded range. `0` is treated
/// as "use the ceiling" rather than "unlimited" so no request can pin a child
/// forever; any value is capped at `HARD_TIMEOUT_CEILING` and floored at 1s.
/// The only "unlimited" affordance lives in `run_claude` behind
/// `#[cfg(debug_assertions)]` and is never reachable in a release build.
pub fn clamp_timeout_secs(raw: u64) -> u64 {
    if raw == 0 {
        return HARD_TIMEOUT_CEILING;
    }
    raw.clamp(1, HARD_TIMEOUT_CEILING)
}

/// Read an env var as a trimmed, non-empty string, or `None`. This is the single
/// definition of "a string env var is set" — trimmed and empty-filtered — so all
/// string-valued config fields treat a blank/whitespace value identically (fall
/// back to their default). It removes the old inconsistency where some fields
/// (`JESSE_ALLOWED_TOOLS`, `JESSE_STATE_DIR`, …) filtered empty and others
/// (`JESSE_VAULT`, `JESSE_BIND`, …) accepted a blank value verbatim.
pub fn env_string(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The owner's own identity on each message channel, for [`Config::own_identities`].
///
/// Two sources, and the second extends rather than replaces the first:
///
///   * `USER_GOOGLE_EMAIL` — already exported for `workspace-mcp`, so the work mailbox
///     needs no new configuration to work at all.
///   * `JESSE_OWN_IDENTITIES` — a JSON object keyed by channel, each value a string or
///     an array of them:
///     `{"work-mail":"a@b.com","slack":"U0123","whatsapp":["+3912345","+3998765"]}`
///
/// Every value is trimmed and lower-cased, because the comparison it feeds is an
/// identity check across providers that disagree about case: mail addresses are
/// case-insensitive in practice, Slack ids are not but are already lower-case-stable,
/// and a phone number differs only by punctuation the caller strips separately.
///
/// **A MALFORMED VALUE WARNS AND YIELDS WHAT IT COULD PARSE**, never a boot failure.
/// The degraded state is the safe one: an identity that is not listed simply fails to
/// match, so the citation is dropped and nothing closes. Refusing to start would turn a
/// typo in an optional enrichment into an outage.
pub fn resolve_own_identities() -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut add = |channel: &str, value: &str| {
        let v = value.trim().to_ascii_lowercase();
        if v.is_empty() {
            return;
        }
        let slot = out.entry(channel.to_string()).or_default();
        if !slot.contains(&v) {
            slot.push(v);
        }
    };

    if let Some(work) = env_string("USER_GOOGLE_EMAIL") {
        add("work-mail", &work);
    }

    let Some(raw) = env_string("JESSE_OWN_IDENTITIES") else {
        return out;
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) => {
            for (channel, value) in map {
                match value {
                    Value::String(s) => add(&channel, &s),
                    Value::Array(items) => {
                        for item in items.iter().filter_map(|i| i.as_str()) {
                            add(&channel, item);
                        }
                    }
                    other => eprintln!(
                        "jesse-bridge: JESSE_OWN_IDENTITIES['{channel}'] is {}, expected a \
                         string or an array of them — ignoring it.",
                        match other {
                            Value::Null => "null",
                            Value::Bool(_) => "a boolean",
                            Value::Number(_) => "a number",
                            _ => "an object",
                        }
                    ),
                }
            }
        }
        Ok(_) => eprintln!(
            "jesse-bridge: JESSE_OWN_IDENTITIES is not a JSON object keyed by channel — \
             ignoring it. Message citations will all be dropped for want of an identity."
        ),
        Err(e) => eprintln!(
            "jesse-bridge: JESSE_OWN_IDENTITIES does not parse as JSON ({e}) — ignoring it. \
             Message citations will all be dropped for want of an identity."
        ),
    }
    out
}

/// Parse an env var into `T`, falling back to `default` when it's unset or
/// doesn't parse. Replaces the dozen hand-rolled
/// `env::var(..).ok().and_then(parse).unwrap_or(default)` chains. (The two
/// `>= 1`-floored fields keep their explicit predicate below — `env_parse` has
/// no notion of a validity floor, and folding a parsed `0` to `1` instead of the
/// default would change behavior.)
pub fn env_parse<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

/// Resolve the optional SHADOW-comparison backend override from its three
/// env-derived parts. All-or-nothing: returns `Some((base_url, auth_token, model))` ONLY when all three are present;
/// any partial combination resolves to `None` (shadow mode stays disarmed and no
/// ask turn is ever mirrored). A partial config logs one startup warning so a
/// half-configured deploy is visible rather than silently half-active. Pure except
/// for that warning. THE TRIPLE IS THE KILL SWITCH: unset any one var and shadow is
/// off, byte-for-byte today's behavior (unset all three → silent). The production
/// intent is the gateway URL, the gateway token, and the `fw-glm` model alias.
pub fn resolve_shadow_backend(
    base_url: Option<String>,
    auth_token: Option<String>,
    model: Option<String>,
) -> Option<(String, String, String)> {
    match (base_url, auth_token, model) {
        (Some(b), Some(t), Some(m)) => Some((b, t, m)),
        (b, t, m) => {
            let set = b.is_some() as u8 + t.is_some() as u8 + m.is_some() as u8;
            if set > 0 {
                eprintln!(
                    "jesse-bridge: WARNING partial JESSE_SHADOW_* config ({set}/3 set) — shadow \
                     comparison needs ALL of JESSE_SHADOW_BASE_URL, JESSE_SHADOW_AUTH_TOKEN, \
                     JESSE_SHADOW_MODEL; treating as unset (no turn is mirrored)."
                );
            }
            None
        }
    }
}

/// Clamp a shadow sample percentage into `[0, 100]`. Unset/unparseable falls back
/// to the caller's default (100 = mirror every eligible turn); an out-of-range value
/// saturates to the nearest bound rather than disabling sampling.
pub fn clamp_sample_pct(raw: u64) -> u8 {
    raw.min(100) as u8
}

/// Expand a leading `~` / `~/` in a path to `home` (the crate keeps `HOME` in
/// `Config.home`, captured once at startup — there is no other tilde expansion in
/// the crate, so this is the single definition). A bare `~` becomes `home`; `~/x`
/// becomes `home/x`. Any other shape (absolute path, `~user`, empty home) is
/// returned unchanged, so an already-absolute `JESSE_SHADOW_LOG` is untouched.
pub fn expand_tilde(raw: &str, home: &str) -> String {
    if home.is_empty() {
        return raw.to_string();
    }
    if raw == "~" {
        return home.to_string();
    }
    match raw.strip_prefix("~/") {
        Some(rest) => format!("{home}/{rest}"),
        None => raw.to_string(),
    }
}

/// Parse `JESSE_MODEL_BADGE` into the `model_badge` flag. Default TRUE: only an
/// explicit `off` / `0` / `false` / `no` disables the badge; anything else
/// (including unset or a bare `on`) keeps it on. Mirrors the `JESSE_DIET_PROBATION`
/// truthiness rule so operators reason about one convention.
pub fn resolve_model_badge() -> bool {
    std::env::var("JESSE_MODEL_BADGE")
        .ok()
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v == "0" || v == "false" || v == "no" || v == "off")
        })
        .unwrap_or(true)
}

/// Parse `JESSE_DIET_MICRO_COMPLETE` into the `diet_micro_complete` flag. Default
/// TRUE: only an explicit `off`/`0`/`false`/`no` disables the hosted micronutrient
/// completion pass; unset keeps it ON, because OFF is the old behavior that left
/// knowable nutrient columns blank. Same truthiness rule as `JESSE_DIET_PROBATION`,
/// and deliberately INDEPENDENT of it: probation owns the verify gate's posture,
/// this flag owns nutrient completion.
pub fn resolve_diet_micro_complete() -> bool {
    std::env::var("JESSE_DIET_MICRO_COMPLETE")
        .ok()
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v == "0" || v == "false" || v == "no" || v == "off")
        })
        .unwrap_or(true)
}

/// Parse `JESSE_EMERGENCY_LOCAL` into the `emergency_local` flag. Default FALSE
/// (the opposite of `JESSE_MODEL_BADGE`/`JESSE_DIET_PROBATION`): the emergency
/// fallback is an availability lever that changes what a hosted OUTAGE does, so it
/// stays OFF unless an operator EXPLICITLY opts in with a truthy value. Only
/// `on`/`1`/`true`/`yes` enable it; unset, blank, `off`, or an unrecognized value
/// all leave it off, so a fat-fingered value can never silently arm it.
pub fn resolve_emergency_local() -> bool {
    std::env::var("JESSE_EMERGENCY_LOCAL")
        .ok()
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "on" || v == "1" || v == "true" || v == "yes"
        })
        .unwrap_or(false)
}

/// Parse `JESSE_CONTEXT_CARRY` into the `context_carry` flag. Default TRUE (mirrors
/// [`resolve_model_badge`]): only an explicit `off`/`0`/`false`/`no` disables it. This
/// repairs a live defect, so the off switch is the ROLLBACK, not the default — the same
/// default-on precedent the badge follows, and the opposite of `resolve_emergency_local`
/// (which defaults OFF because it changes what a hosted outage does).
pub fn resolve_context_carry() -> bool {
    std::env::var("JESSE_CONTEXT_CARRY")
        .ok()
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v == "0" || v == "false" || v == "no" || v == "off")
        })
        .unwrap_or(true)
}

// ---- Model registry (the global model switch) -----------------------------
//
// The registry is the set of MODELS the conversation itself (the main turn and the
// subagents it spawns) can be switched onto, chosen from the phone or the Mac. It is
// entirely distinct from the cheap-role offload backends (`JESSE_TITLE_*`,
// `JESSE_DIET_*`, `JESSE_VAULTQA_*`, `JESSE_SHADOW_*`) above: those keep serving their
// own roles regardless of which model the conversation is switched to. Like every
// backend triple in this file, a registry entry's credentials come ONLY from the
// launch env (`JESSE_MODEL_*`) — no secret is compiled in, and nothing here is ever
// persisted (the `ModelStore` holds only ids and booleans).

/// A per-1,000,000-token price deck: input / cache-read / output dollars per million
/// tokens. The per-turn cost badge multiplies a turn's `usage` vector by the ACTIVE
/// model's deck (the same arithmetic the shadow audit uses — see [`ShadowUsage`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PriceDeck {
    pub in_per_m: f64,
    pub cached_per_m: f64,
    /// Cache creation rate; absent preserves the legacy input-rate estimate.
    pub cache_write_per_m: Option<f64>,
    pub out_per_m: f64,
}

impl PriceDeck {
    /// A free model (the `local` entry): every turn costs `$0.00`.
    pub const ZERO: PriceDeck = PriceDeck {
        in_per_m: 0.0,
        cached_per_m: 0.0,
        cache_write_per_m: None,
        out_per_m: 0.0,
    };

    /// Dollar cost of a simple `(input, output)` token vector on this deck — the vision
    /// helper path has no cache reads, so this is the input+output shorthand the compare
    /// harness and per-turn audit use. (The cache-aware form lives on `ShadowUsage`.)
    pub fn cost(&self, input_tokens: u64, output_tokens: u64) -> f64 {
        (input_tokens as f64 * self.in_per_m + output_tokens as f64 * self.out_per_m) / 1_000_000.0
    }
}

// ---- Vision pairing (the vision-helper layer) -----------------------------
//
// A TEXT model gains the ability to "see" image/PDF attachments ONLY by being
// PAIRED with one or more registered VISION HELPERS. The pairing is a property of
// the text model (its `vision` list) — never a global switch: a model with an empty
// list handles attachments exactly as before (the scratch-file + Read-tool path,
// byte-for-byte), and that unpaired state is what `GET /jesse/models` reports as
// no-vision. Helpers are themselves ordinary registry entries (a hosted/local
// backend triple); the bridge calls a helper directly on the Anthropic
// `/v1/messages` surface (see `vision.rs`), so "register a helper" == add a model
// entry whose `base_url` points at the provider or the local Anthropic-surface gateway.

/// The routing role a paired helper plays. `Doc` is the document/PDF specialist,
/// `General` handles images/charts/screenshots/photos, and `Any` is a single helper
/// that takes every attachment type (role routing is skipped when the sole partner
/// is `Any`). Serializes lowercase for the `GET /jesse/models` capability view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VisionRole {
    Doc,
    General,
    Any,
}

impl VisionRole {
    /// Parse a role token (`doc` | `general` | `any`), case-insensitive. An empty or
    /// unrecognized token defaults to `Any` — the safest single-helper behavior — so a
    /// typo widens coverage rather than silently dropping an attachment type.
    pub fn parse(s: &str) -> VisionRole {
        match s.trim().to_ascii_lowercase().as_str() {
            "doc" | "document" => VisionRole::Doc,
            "general" | "image" => VisionRole::General,
            _ => VisionRole::Any,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            VisionRole::Doc => "doc",
            VisionRole::General => "general",
            VisionRole::Any => "any",
        }
    }
}

/// One paired vision helper: the id of a registered model plus the role it plays in
/// routing. List order is preserved (the config order) so fallback is deterministic.
#[derive(Debug, Clone, PartialEq)]
pub struct VisionPartner {
    pub id: String,
    pub role: VisionRole,
}

/// Parse the `JESSE_MODEL_<X>_VISION` env form: a comma-separated list of `id[:role]`
/// items (e.g. `paddleocr-vl:doc,qwen3-vl:general`, or a single `qwen3-vl:any`). A
/// missing role defaults to `Any`. Blank items are skipped; an empty/blank spec yields
/// no partners (vision off for that model — byte-for-byte today's behavior).
pub fn parse_vision_partners(spec: &str) -> Vec<VisionPartner> {
    spec.split(',')
        .filter_map(|item| {
            let item = item.trim();
            if item.is_empty() {
                return None;
            }
            let (id, role) = match item.split_once(':') {
                Some((id, role)) => (id.trim(), VisionRole::parse(role)),
                None => (item, VisionRole::Any),
            };
            (!id.is_empty()).then(|| VisionPartner {
                id: id.to_string(),
                role,
            })
        })
        .collect()
}

/// Parse a truthy env flag (`on`/`1`/`true`/`yes`), default false — the per-model
/// complementary toggle and any other opt-in switch in this layer.
fn env_flag_true(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "on" || v == "1" || v == "true" || v == "yes"
        })
        .unwrap_or(false)
}

/// Global knobs for the vision-helper layer, all env-tunable (no rebuild). Entirely
/// inert unless a text model is paired with a helper AND a turn carries an attachment.
#[derive(Debug, Clone, PartialEq)]
pub struct VisionConfig {
    /// Max PDF pages rasterized + sent per attachment (`JESSE_VISION_PDF_PAGE_CAP`,
    /// default 10, floored at 1). Extra pages are dropped with a truncation note in the
    /// spliced block, never silently.
    pub pdf_page_cap: usize,
    /// Rasterization DPI for PDF pages (`JESSE_VISION_PDF_DPI`, default 200, clamped
    /// [36, 600]).
    pub pdf_dpi: u32,
    /// Output-token cap requested from each helper (`JESSE_VISION_MAX_TOKENS`, default
    /// 4096, floored at 16) — bounds a transcription's length and cost.
    pub max_tokens: u32,
    /// Per-helper-call wall-clock budget in seconds (`JESSE_VISION_TIMEOUT_SECS`,
    /// default 60, floored at 1).
    pub timeout_secs: u64,
}

impl Default for VisionConfig {
    fn default() -> Self {
        VisionConfig {
            pdf_page_cap: 10,
            pdf_dpi: 200,
            max_tokens: 4096,
            timeout_secs: 60,
        }
    }
}

/// Resolve the [`VisionConfig`] from env, each field bounded so a fat-fingered value
/// can never produce a zero page cap, a degenerate DPI, or an unbounded call.
pub fn resolve_vision_config() -> VisionConfig {
    let d = VisionConfig::default();
    VisionConfig {
        pdf_page_cap: env_parse("JESSE_VISION_PDF_PAGE_CAP", d.pdf_page_cap).max(1),
        pdf_dpi: env_parse("JESSE_VISION_PDF_DPI", d.pdf_dpi).clamp(36, 600),
        max_tokens: env_parse("JESSE_VISION_MAX_TOKENS", d.max_tokens).max(16),
        timeout_secs: env_parse("JESSE_VISION_TIMEOUT_SECS", d.timeout_secs).max(1),
    }
}

/// How a selectable model's backend is applied to the MAIN turn.
///
/// **This names an API SURFACE, not a hosting arrangement**, which is what the fourth variant
/// added and what a reader skimming the first three would otherwise get wrong: `Hosted` and
/// `Local` differ only in where the endpoint lives, and both speak Anthropic's
/// `/v1/messages`. `OpenAi` is the first variant that changes the CONTRACT, and every place
/// that assumed "a configured backend is an Anthropic backend" has to ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelKind {
    /// The default (`opus`): NO `ANTHROPIC_*` overrides — the main turn inherits the
    /// ambient process env, byte-for-byte today's behavior (the isolation property).
    Ambient,
    /// A hosted backend reached over the Anthropic `/v1/messages` surface (GLM, Kimi).
    Hosted,
    /// An Anthropic-compatible LOCAL endpoint.
    Local,
    /// A backend reached over an **OpenAI-style** surface — `/v1/responses`, not
    /// `/v1/messages` — driven by a harness that speaks it.
    ///
    /// The variant exists because the backend triple means something DIFFERENT here, and the
    /// difference is not expressible as a flag on `Hosted`. For an Anthropic-surface model the
    /// triple becomes `ANTHROPIC_BASE_URL` / `ANTHROPIC_AUTH_TOKEN` / `ANTHROPIC_MODEL` on a
    /// Claude Code child. For this one it becomes a **provider definition** the OpenAI-style
    /// harness is pointed at (see [`codex_provider_args`]): the same three fields, consumed by
    /// a different transport.
    ///
    /// **A model declaring this kind must run under a harness that speaks it**, and
    /// [`validate_model_config`] refuses the pairing at startup rather than letting a Claude
    /// Code child be handed an `ANTHROPIC_BASE_URL` that answers only `/v1/responses` — which
    /// would fail every turn with a 404 from a model the picker showed as healthy.
    #[serde(rename = "openai")]
    OpenAi,
    /// The bridge's OWN login — the same one [`ModelKind::Ambient`] inherits — told WHICH
    /// model to run: `ANTHROPIC_MODEL` on the child, and no base URL and no token.
    ///
    /// **A variant rather than "`Ambient` plus a slug", and the reason is what `Ambient`
    /// already means to everything that reads it.** `Ambient` is THE default: the entry
    /// `upsert_model` protects, the one [`model_health`] calls healthy by construction, the
    /// routing rule's final floor, and — on the wire — what the apps key `isDefault` on
    /// (`kind == "ambient"`). A second ambient row would be a second "always available
    /// default" to every one of those readers. This kind shares the login and none of that:
    /// it is CONFIGURED only when it names a model, it is never the floor, and a client sees
    /// it as an ordinary selectable row.
    ///
    /// What it deliberately does not need is the `(base_url, auth_token, model)` triple a
    /// third-party backend needs, which is why its slug lives in
    /// [`RegistryModel::login_model`] rather than in `backend`. It is not probed: the only
    /// endpoint it has is the CLI's own login, and a model that login does not serve surfaces
    /// as a failed turn rather than as an unhealthy row.
    Subscription,
}

/// The API SURFACE a model's request/response is spoken on — the wire, as distinct from
/// where the endpoint is hosted.
///
/// **This is the axis [`ModelKind`] used to conflate, and separating them is the point of
/// the key.** `kind` answered two questions at once: where does the backend live (ambient /
/// hosted / local) and which contract does it speak (everything-but-`openai` meant
/// Anthropic). That worked while there was exactly one non-Anthropic contract. It stops
/// working the moment a hosted endpoint speaks OpenAI Chat Completions, or a local one
/// speaks Anthropic Messages, because the pair "hosted + which wire" has no spelling.
///
/// So `kind` now means HOSTING ONLY, and this names the contract. A model that says nothing
/// gets the wire its old `kind` implied (see [`RegistryModel::wire`]), so every existing
/// config parses to exactly what it already meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Wire {
    /// Anthropic's `/v1/messages`. What Claude Code drives its child over, and what every
    /// `hosted`/`local`/`ambient` model meant before this key existed.
    Messages,
    /// OpenAI's `/chat/completions`. **No harness drives a TURN over it today** — it is here
    /// because it is a real contract the bridge already speaks somewhere (the OpenAI health
    /// probe posts to exactly this path; the `agent/` crate has an adapter for it) and
    /// because leaving it out would force the next reader to decide whether `responses`
    /// means "OpenAI, whichever" or "Responses specifically". It means Responses
    /// specifically. A model declaring `chat` is refused at startup naming its harness,
    /// which is the honest answer rather than a silent downgrade to a wire that works.
    Chat,
    /// OpenAI's `/responses`. The only wire codex-cli 0.146.0 speaks, and what
    /// [`ModelKind::OpenAi`] has always meant.
    Responses,
}

impl Wire {
    /// The wire a model gets when its config declares none, derived from its `kind` so every
    /// pre-`wire` config parses to what it meant.
    ///
    /// | `kind`    | default `wire` |
    /// |-----------|----------------|
    /// | `ambient` | `messages`     |
    /// | `hosted`  | `messages`     |
    /// | `local`   | `messages`     |
    /// | `openai`  | `responses`    |
    ///
    /// The `openai` row is the whole reason the default is kind-derived rather than a flat
    /// `Messages`: that kind has always meant the Responses surface, and a flat default
    /// would have silently moved every deployed `kind = "openai"` model onto a wire its
    /// harness would then refuse at startup.
    pub fn default_for_kind(kind: ModelKind) -> Wire {
        match kind {
            ModelKind::OpenAi => Wire::Responses,
            ModelKind::Ambient | ModelKind::Subscription | ModelKind::Hosted | ModelKind::Local => {
                Wire::Messages
            }
        }
    }

    /// The operator-facing name, and exactly the string the config key takes.
    pub fn as_str(&self) -> &'static str {
        match self {
            Wire::Messages => "messages",
            Wire::Chat => "chat",
            Wire::Responses => "responses",
        }
    }
}

/// Parse a declarative `wire` string. `None` for anything unrecognised, which the caller
/// turns into the kind-derived default plus a warning — never a silent third meaning.
pub fn parse_wire(wire: &str) -> Option<Wire> {
    match wire.trim().to_ascii_lowercase().as_str() {
        "messages" => Some(Wire::Messages),
        "chat" => Some(Wire::Chat),
        "responses" => Some(Wire::Responses),
        _ => None,
    }
}

/// The wire for an ENV-TRIPLE model: `<prefix>_WIRE` when set and recognised, else the
/// kind-derived default.
///
/// One variable per model, exactly like `<prefix>_BASE_URL` and `<prefix>_PRICE_IN`, so an
/// operator moving a model onto another surface needs no code change and no `[[models]]`
/// entry. An unrecognised value warns and takes the default rather than failing the whole
/// registry: the model still appears, and if its declared wire were the problem the startup
/// gate would say so by name.
pub fn model_wire_from_env(prefix: &str, id: &str, kind: ModelKind) -> Wire {
    model_wire_from_env_defaulting(prefix, id, Wire::default_for_kind(kind))
}

/// The wire for an ENV-TRIPLE model whose surface is NOT the one its kind implies:
/// `<prefix>_WIRE` when set and recognised, else `default`.
///
/// [`model_wire_from_env`] is this with the kind's default filled in, which is right for a
/// family whose provider serves the Anthropic surface. It is wrong for one that does not:
/// Google's Gemini API is `hosted`, whose kind-default is `messages`, but Google serves no
/// Messages surface at all — only an OpenAI-compatible `chat` one. Passing the default in
/// keeps `<prefix>_WIRE` behaving identically for every family (an operator can still move
/// one onto another surface from the launch environment) while letting the built-in entry
/// start from the surface its host actually answers.
pub fn model_wire_from_env_defaulting(prefix: &str, id: &str, default: Wire) -> Wire {
    match env_string(&format!("{prefix}_WIRE")) {
        None => default,
        Some(raw) => match parse_wire(&raw) {
            Some(w) => w,
            None => {
                eprintln!(
                    "jesse-bridge: WARNING {prefix}_WIRE is not one of \
                     'messages'/'chat'/'responses'; model '{id}' keeps its kind's default \
                     wire ('{}').",
                    default.as_str()
                );
                default
            }
        },
    }
}

/// The declared backend VERSION for an env-triple model: `<prefix>_VERSION` when set to a
/// non-blank value, else the built-in default (which may itself be `None`).
///
/// One variable per model, exactly like `<prefix>_MODEL` and `<prefix>_BASE_URL`, and that
/// symmetry is the whole point: pointing a family at a new backend version is
/// `<prefix>_MODEL` for the slug and `<prefix>_VERSION` for what the picker says about it,
/// both in the launch environment, neither in Rust. A blank value is read as "no version to
/// show" rather than as an empty version string, so `JESSE_MODEL_GLM_VERSION=` renders
/// `GLM` rather than `GLM ` with a trailing space.
pub fn model_version_from_env(prefix: &str, default: Option<&str>) -> Option<String> {
    match std::env::var(format!("{prefix}_VERSION")) {
        Ok(raw) => {
            let v = raw.trim();
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        }
        Err(_) => default.map(str::to_string),
    }
}

/// The label an entry shows in the picker: family, then version, then an optional
/// parenthetical note.
///
/// **DERIVED RATHER THAN DECLARED, so it cannot go stale.** A label written out by hand
/// (`"GLM 5.2"`) is a second place the version is spelled, and the second place is the one
/// that stops being true — an operator who repoints the slug at 5.3 gets a picker still
/// claiming 5.2 and no way to fix it short of a release. Deriving it means the version is
/// spelled ONCE, in [`RegistryModel::version`], which is itself env-overridable.
///
/// The `note` is for a distinction that is not a version: two entries for the same family on
/// two different API surfaces need something in the label to tell them apart, and it must not
/// displace the version — hence a trailing parenthetical rather than an explicit label
/// override, which would re-introduce exactly the staleness this exists to remove.
///
/// An explicit `label` in config still wins over this entirely; that is the operator saying
/// they want a fixed string and accepting that it will not track a bump.
pub fn derive_model_label(family: &str, version: Option<&str>, note: Option<&str>) -> String {
    let mut out = family.trim().to_string();
    if let Some(v) = version.map(str::trim).filter(|v| !v.is_empty()) {
        out.push(' ');
        out.push_str(v);
    }
    if let Some(n) = note.map(str::trim).filter(|n| !n.is_empty()) {
        out.push(' ');
        out.push_str(n);
    }
    out
}

/// How a `direct` model's token is presented on the wire.
///
/// The two schemes that exist in practice. `None` on a model means the agent layer picks by
/// HOST — `x-api-key` for `api.anthropic.com` (their documented scheme), bearer everywhere
/// else — which is right for every endpoint this repository has deployed. This key exists for
/// the one shape a host test cannot recognise: a gateway that speaks one vendor's API but
/// wants the other's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DirectAuthScheme {
    /// `authorization: Bearer <token>`.
    Bearer,
    /// `x-api-key: <token>`.
    XApiKey,
}

/// Parse an `auth_scheme` string. `None` for anything unrecognised, which the caller turns
/// into the host default plus a warning — never a silent third meaning.
pub fn parse_auth_scheme(s: &str) -> Option<DirectAuthScheme> {
    match s.trim().to_ascii_lowercase().as_str() {
        "bearer" => Some(DirectAuthScheme::Bearer),
        "x-api-key" | "x_api_key" | "xapikey" => Some(DirectAuthScheme::XApiKey),
        _ => None,
    }
}

/// How hard a `direct` model thinks before answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DirectThinking {
    Off,
    Low,
    Medium,
    High,
}

/// Parse a `thinking` string. `None` for anything unrecognised.
pub fn parse_thinking(s: &str) -> Option<DirectThinking> {
    match s.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => Some(DirectThinking::Off),
        "low" => Some(DirectThinking::Low),
        "medium" | "med" => Some(DirectThinking::Medium),
        "high" => Some(DirectThinking::High),
        _ => None,
    }
}

/// How hard a Codex child is asked to think, as the `model_reasoning_effort` config value.
///
/// **A CLOSED SET, checked at startup rather than on the wire.** `codex --strict-config`
/// validates the KEY of a `-c` override and not its VALUE — measured on codex-cli 0.153.4,
/// `-c model_reasoning_effort="banana"` passes config loading untouched — so a typo would
/// travel all the way to the model, where Codex rejects it per model with "Reasoning effort
/// `x`. Supported reasoning efforts: …". That is a turn failure at answer time, on a model
/// the picker showed as healthy. Parsing here makes it a startup error instead.
///
/// **`none` IS NOT A VARIANT, deliberately.** Codex spells "do not think" by the key being
/// ABSENT, and this type's `Option` already spells that. A `none` variant would give the
/// same posture two spellings, one of which emits an override asking a model to do the
/// thing the other achieves by asking nothing — so the parser refuses it like any other
/// unknown word, and the operator deletes the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl ReasoningEffort {
    /// The exact token Codex expects in `model_reasoning_effort`.
    pub fn as_str(self) -> &'static str {
        match self {
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
            ReasoningEffort::XHigh => "xhigh",
            ReasoningEffort::Max => "max",
        }
    }

    /// Every accepted spelling, in the order the error message lists them.
    pub const ALL: &'static [ReasoningEffort] = &[
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
        ReasoningEffort::XHigh,
        ReasoningEffort::Max,
    ];

    /// The accepted values as one comma-separated list, for an error message.
    pub fn accepted() -> String {
        Self::ALL
            .iter()
            .map(|e| format!("\"{}\"", e.as_str()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Parse a declared `reasoning_effort` value. `None` for anything not in the closed set —
/// including `none`, which is spelled by omitting the key (see [`ReasoningEffort`]).
///
/// Case- and space-insensitive, matching every other declarative value parser here. The
/// CALLER decides what `None` means: [`registry_model_from_toml`] carries it as "unset" so a
/// typo never takes a model out of the registry, and `validate_model_config` is what refuses
/// it at startup, naming the model and the value.
pub fn parse_reasoning_effort(raw: &str) -> Option<ReasoningEffort> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "low" => Some(ReasoningEffort::Low),
        "medium" => Some(ReasoningEffort::Medium),
        "high" => Some(ReasoningEffort::High),
        "xhigh" => Some(ReasoningEffort::XHigh),
        "max" => Some(ReasoningEffort::Max),
        _ => None,
    }
}

// ---- Per-turn effort: the model DECLARES it, the app never infers it --------------

/// Whether a model's effort control is a graded scale or a thinking on/off switch.
///
/// Carried to the client so it can render the right control WITHOUT inferring anything: a
/// scale is one inline picker, a toggle is a single switch. A client that looked at two values
/// and decided "that must be on/off" would be guessing, and the guess breaks the first time a
/// provider ships a two-step scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EffortKind {
    Scale,
    Toggle,
}

/// A model's DECLARED effort capability: the exact values that do something on this backend,
/// and the one a turn runs at when it names none.
///
/// **DECLARED FROM MEASUREMENT, NEVER FROM A VENDOR TABLE ALONE.** A control that cannot change
/// the outcome must not be offered, so a value belongs here only when sending it was observed to
/// move the model's behaviour on this surface. Kimi K3 is the case that makes the rule bite: its
/// vendor documents `low` / `high` / `max`, and on Fireworks' Anthropic surface `low` against
/// `max` moved nothing measurable (2026-09-10, two prompts, two samples each). So it declares no
/// scale, and the app renders no effort control for it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EffortScale {
    pub kind: EffortKind,
    /// The values, weakest first. For a toggle exactly two: `[off, on]`.
    pub values: Vec<String>,
    /// What the harness sends when a turn names no effort — measured on the wire, not assumed.
    /// The claude CLI's own default is per model: `high` for the models captured 2026-09-10,
    /// `medium` for Opus 5.6 and Sonnet 5.6 (captured 2026-12-21 and -22). A claude-code
    /// scale's default is whatever its model's CLI default is, so an app that shows no effort
    /// in the button label is telling the truth about what runs.
    pub default: String,
}

impl EffortScale {
    /// A graded scale over `values`, running at `default` when a turn names none.
    pub fn scale(values: &[&str], default: &str) -> Self {
        EffortScale {
            kind: EffortKind::Scale,
            values: values.iter().map(|v| v.to_string()).collect(),
            default: default.to_string(),
        }
    }

    /// Whether `value` is one this model declared.
    pub fn accepts(&self, value: &str) -> bool {
        self.values.iter().any(|v| v == value)
    }
}

/// The values the claude CLI's `--effort` accepts (measured on 2.1.267: its own warning lists
/// exactly these). Anything else is IGNORED with a warning and the default is sent instead — a
/// silent no-op on the wire — so a claude-code model may declare only these, and the startup
/// gate refuses one that declares anything else. There is no `none`: thinking cannot be switched
/// off through this flag, which is why no claude-code model can declare a toggle over it.
pub const CLAUDE_CODE_EFFORT_VALUES: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// The per-turn effort values a harness can DELIVER, or `None` when it has no per-turn effort
/// path at all. Codex's are its `model_reasoning_effort` set ([`ReasoningEffort`]); `direct`
/// has none, so a direct model declaring effort is a startup error.
pub fn harness_effort_values(harness: &str) -> Option<Vec<&'static str>> {
    match harness {
        CLAUDE_CODE_ID => Some(CLAUDE_CODE_EFFORT_VALUES.to_vec()),
        CODEX_ID => Some(ReasoningEffort::ALL.iter().map(|e| e.as_str()).collect()),
        _ => None,
    }
}

/// The effort scale a BUILT-IN declares, overridable from the launch environment as
/// `<prefix>_EFFORT=low,high,max` (the values, weakest first). An EMPTY value declares no scale,
/// which takes the effort control out of the picker for that model.
///
/// **THE BUILT-IN SCALES ARE MEASURED, AND THEY ARE NOT THE VENDOR TABLES.** Each was set from
/// live turns — the same hard reasoning prompt at each level, two samples per level — and a
/// value is in a scale only when it moved output measurably against its neighbours. `*` marks
/// the model's default, the value its CLI sends when a turn names none:
///
/// | model (measured)         | low           | medium         | high           | xhigh          | max              | declared            |
/// |--------------------------|---------------|----------------|----------------|----------------|------------------|---------------------|
/// | GLM 5.4 (2027-01-02)     | 11,651 / 19,418 | 16,067 / 37,293 | 24,936 / 18,683* | 36,692 / 52,145 | 25,342 / 64,000+ | high, max |
/// | GLM 5.3 (09-10, superseded)| 1,176 / 2,824 | 5,462 / 3,646 | 6,234 / 5,976* | —             | 16,000+ / 10,531 | low, high, max (5.3 pin) |
/// | Qwen 4 Max (12-23)       | 22,504 / 12,045 | 13,672 / 11,721 | 13,717 / 12,261* | 12,581 / 17,571 | 37,583 / 30,737 | none |
/// | Qwen 3.8 Max (09-10, superseded)| 4,197 / 6,286 | —       | 8,365 / 8,953* | —              | 9,580 / 11,803   | low, high, max (3.8 pin) |
/// | Opus 5.6 (12-21)         | 2,133 / 2,048 | 2,217 / 2,192* | 2,600 / 2,827  | 3,078 / 2,925  | 5,267 / 5,318    | medium, xhigh, max  |
/// | Opus 5.5 (09-24, superseded)| 3,547 / 2,728 | 4,418 / 4,327* | 6,514 / 5,312 | 8,220 / 6,647 | 34,436 / 33,839 | medium, high, max (5.5 pin) |
/// | Opus 5 (09-10, superseded)| 976 / 1,164  | —              | 682 / 1,774*   | —              | 4,974 / 4,095    | (was high, max)     |
/// | Fable 5.2 (11-17)        | 521 / 570     | 620 / 514*     | 743 / 720      | 862 / 830      | 1,273 / 1,493    | medium, xhigh, max  |
/// | Fable 5.1 (09-10)        | 973 / 3,470   | —              | 3,949 / 2,087* | —              | 5,635 / 5,547    | high, max (5.1 pin) |
/// | Sonnet 5.6 (12-22)       | 2,460 / 7,584 | 9,885 / 6,394* | 11,549 / 10,772 | 21,665 / 12,948 | 17,933 / 26,919 | medium, max         |
/// | Sonnet 5.5 (10-17, superseded)| 1,011 / 947 | 962 / 933*  | 1,169 / 1,162  | 1,256 / 1,306  | 2,211 / 3,353    | medium, high, max (5.5 pin) |
/// | Kimi K3.1 Pro (11-05)    | 917 / 947     | 1,828 / 1,297  | 1,355 / 1,405* | 4,162 / 3,888  | 3,605 / 4,223    | none (held, below)  |
/// | Kimi K3 (09-10, superseded)| 6,039 / 3,035 | —            | —              | —              | 3,575 / 10,694   | none                |
/// | Muse Spark Open (10-15)  | 1,759 / 1,131 | 2,053 / 2,001  | 4,128 / 3,877* | 4,279 / 3,921  | 3,129 / 3,181    | low, medium, high   |
/// | MiniMax M4 (12-23)       | 22,140 / 17,081 | 29,987 / 12,412 | 24,844 / 29,039* | 20,765 / 36,156 | 31,934 / 31,108 | low, high, max |
///
/// (Output tokens; dates are 2026 unless a year is given. GLM 5.3's `medium` measured with its `high`, so it is left out.
/// Opus 5 and Fable were re-run on a second prompt with the same result: `low` indistinguishable
/// from the default, `max` two to four times the output.) Kimi K3 declared nothing because
/// `low` and `max` overlapped completely on two prompts — its vendor documents three levels,
/// and on this surface they did not do anything a person could see.
///
/// **Kimi K3.1 Pro was measured on 2026-11-05** against Fireworks' `/v1/messages` with
/// `output_config.effort` set as the CLI sets it, on one prompt (a digit-sum count to 10,000;
/// every sample finished and all but one `low` answered correctly). Unlike K3, effort moves
/// it: `low` sat below `high` in both samples, and `xhigh` and `max` ran about three times
/// `high`, overlapping each other; `medium` straddled `high`. The surface accepts `minimal`,
/// `low`, `medium`, `high`, `xhigh`, `max`, `none` and `adaptive` (its validation error lists
/// them), and with no `--effort` the pinned CLI (2.1.318) sends `high` for this slug
/// (captured against a local listener, nothing sent to a provider). A turn naming no effort
/// at all on the raw surface ran 2,972 / 2,212. By this table's bar `low`, `high` and `max`
/// would qualify, but the 0.195.0 move kept the entry's shape and left the scale undeclared;
/// `JESSE_MODEL_KIMI_EFFORT=low,high,max` declares it from the launch environment.
///
/// **Muse Spark Open was measured on 2026-10-15** against Fireworks' `/v1/messages` with
/// `output_config.effort` set as the CLI sets it, on two prompts. The row above is the second
/// (a short number-theory count that finished at every level). The first, a much harder count,
/// read `low` 2,942 / 2,062, `medium` 14,363 / 23,714, `high` 31,784 / 32,000+, `xhigh`
/// 12,493 / 32,000+, `max` 32,000+ / 32,000+ (`+`: stopped at the 32,000 `max_tokens` cap).
/// `low` < `medium` < `high` held on both prompts, so those three are declared. `xhigh` sat on
/// `high` on the second prompt and was no higher on the first, and `max` came out BELOW
/// `high` on the second, so neither cleared the bar; Meta's card recommends `high` or `xhigh`
/// for hard work, and `JESSE_MODEL_MUSE_EFFORT` re-declares `xhigh` if a workload shows it
/// doing something. The surface itself accepts `minimal`, `low`, `medium`, `high`, `xhigh`,
/// `max`, `none` and `adaptive` (its validation error lists them) — wider than the CLI's set,
/// which is the binding one here. With no `--effort` the pinned CLI (2.1.300) sends `high` for
/// this slug (captured against a local listener, nothing sent to a provider).
///
/// **MiniMax M4 was measured on 2026-12-23** against Fireworks' `/v1/messages` with adaptive
/// thinking and `output_config.effort` set as the CLI sets them, on two prompts, every sample
/// finished and correct. The row above is the second (the n up to 1,000 with n and n+1 both
/// divisible by a prime's square); the first (a digit-sum count to 10,000) read `low` 1,496 /
/// 1,399, `medium` 1,818 / 1,596, `high` 1,656 / 1,992, `xhigh` 1,736 / 2,797, `max` 3,019 /
/// 2,414. Both `low` samples sat below both `high` samples, and both `max` above them, on both
/// prompts, so those three are declared; the steps are modest (`max` averaged 1.2 and 1.5 times
/// `high`). `medium` and `xhigh` overlapped their neighbours on both, so neither cleared the
/// bar. A turn naming no effort on the raw surface ran 2,340 / 3,595 and 35,758 / 21,156. The
/// surface accepts all five CLI values and refuses an unknown one with a 400. With no
/// `--effort` the CLI (2.1.357) sends `high` for this slug (captured against a local listener,
/// nothing sent to a provider).
///
/// **GLM 5.4 was measured on 2027-01-02** against Fireworks' `/v1/messages`, on the same two kinds
/// of prompt as MiniMax M4, with adaptive thinking, `output_config.effort` set as the CLI sets it
/// and a 64,000 `max_tokens` cap (`+`: stopped there). The row above is the second prompt's first
/// two samples; the first prompt's read `low` 1,854 / 2,693, `medium` 1,574 / 1,763, `high`
/// 1,544 / 2,286, `xhigh` 3,972 / 6,331, `max` 7,586 / 5,640. Two samples did not settle it, so
/// `low` was taken to five per prompt and `high`, `xhigh` and `max` to ten. Medians, first prompt
/// then second: `low` 1,768 and 15,591, `high` 2,564 and 19,910, `xhigh` 4,676 and 40,687, `max`
/// 6,593 and 62,185 (four of the ten hit the cap, so that one is a floor). Nine of ten `max`
/// samples on the first prompt and eight of ten on the second sat above every `high` one, so
/// `max` is declared beside the default. `low` and `medium` overlapped `high` on both prompts,
/// and `xhigh` overlapped `high` and `max` on both, so none of the three cleared the
/// bar; `JESSE_MODEL_GLM_EFFORT=high,xhigh,max` declares the middle step. Every first prompt
/// answer was right; on the second, three of five `low` and three of ten `high` answers were
/// wrong, and every `xhigh` and `max` turn that finished was right. A turn naming no effort on
/// the raw surface ran 10,247 / 2,538 and 64,000+ / 64,000+. The surface accepts the same eight
/// values as Kimi's. With no `--effort` the CLI (2.1.358) sends `high` for this slug (captured
/// against a local listener, nothing sent to a provider).
///
/// **Qwen 4 Max was measured on 2026-12-23**, the same way on the same two prompts, every sample
/// finished and correct. The row above is the second; the first read `low` 2,860 / 1,625,
/// `medium` 2,031 / 3,356, `high` 3,734 / 2,783, `xhigh` 3,146 / 2,742, `max` 3,120 / 2,668, so
/// no level stood clear of `high` there. Because `max` ran well above `high` on the second, both
/// were sampled again: `high` 2,664 / 3,407 / 3,209 and `max` 4,849 / 2,511 / 2,712 on the first
/// (`low` 3,071 / 1,931 / 2,471), `high` 15,222 / 21,225 and `max` 20,845 / 24,267 on the second.
/// They overlapped on both prompts, so nothing is declared. A turn naming no effort on the raw
/// surface ran 2,867 / 2,976 and 15,221 / 24,049. The surface accepts all five CLI values and
/// refuses an unknown one with a 400 whose list of supported names leaves out `max`. With no
/// `--effort` the CLI (2.1.357) sends `high` for this slug (captured against a local listener,
/// nothing sent to a provider). `JESSE_MODEL_QWEN_EFFORT=high,max` declares a scale from the
/// launch environment.
///
/// **Fable 5.2 was measured on 2026-11-17**, on the pinned CLI (2.1.322) with
/// `ANTHROPIC_MODEL=claude-fable-5-2`, no API-key variables and no tools, on two prompts, every
/// turn billed to `claude-fable-5-2` and every answer correct. The row above is the second (a
/// digit-sum-and-divisibility count to 1,000,000); the first (a digit-sum count to 10,000) read
/// `low` 711 / 687, `medium` 739 / 718, `high` 695 / 679, `xhigh` 877 / 886, `max` 2,024 /
/// 1,880. `xhigh` sat above `medium` and `high` in all four samples and `max` above `xhigh` in
/// all four, so both are declared beside the default. `high` cleared `medium` on the second
/// prompt only and fell below it on the first, and `low` overlapped `medium` on both, so neither
/// cleared the bar — Fable 5.1's scale was `high, max` and this one is not, which is why the
/// built-in is chosen by slug ([`fable_effort_scale`]). `JESSE_MODEL_FABLE_EFFORT` re-declares
/// `high` if a workload shows it doing something.
///
/// **Opus 5.6 was measured on 2026-12-21** (local time, the sweep ran past midnight), on the
/// CLI the bridge runs (2.1.354) with `ANTHROPIC_MODEL=claude-opus-5-6`, no API-key variables
/// and no tools, on two prompts, every turn billed to `claude-opus-5-6` and every answer
/// correct. The row above is the second (the multiples of 7 up to 1,000,000 with a prime digit
/// sum); the first (the multiples of 11 up to 1,000,000 with a digit sum divisible by 7) read
/// `low` 1,126 / 1,184, `medium` 1,240 / 1,195, `high` 1,271 / 1,222, `xhigh` 1,430 / 1,344,
/// `max` 2,262 / 2,144. `xhigh` sat above `medium` and `high` in all four samples and `max`
/// above `xhigh` in all four, so both are declared beside the default. `high` cleared `medium`
/// on the second prompt only and overlapped it on the first. `low` read below `medium` on both,
/// but all but touched it (1,184 against 1,195, 2,133 against 2,192). Neither cleared the bar;
/// `JESSE_MODEL_OPUS_EFFORT` re-declares either if a workload shows it doing something.
///
/// **Sonnet 5.6 was measured on 2026-12-22**, the same way on the same CLI and the same two
/// prompts, with `ANTHROPIC_MODEL=claude-sonnet-5-6`; every turn billed to it and every answer
/// was correct. The row above is the second prompt; the first read `low` 1,011 / 1,041,
/// `medium` 1,126 / 1,158, `high` 1,231 / 1,135, `xhigh` 1,802 / 1,579, `max` 2,240 / 2,765.
/// `max` ran about two to four times `medium` on both, so it is declared. `xhigh` sat above
/// `high` in all four samples but overlapped `max` on the second prompt; `high` overlapped
/// `medium` on the first; `low` overlapped `medium` on the second. None of the three cleared
/// the bar against both neighbours. `JESSE_MODEL_SONNET_EFFORT=medium,xhigh,max` re-declares
/// the middle step. A 5.5 pin of either model keeps the scale measured on 5.5
/// ([`opus_effort_scale`], [`sonnet_effort_scale`]).
///
/// **Opus 5.5 (superseded) was measured on 2026-09-24**, on the pinned CLI (2.1.281) with
/// `ANTHROPIC_MODEL=claude-opus-5-5` and no API-key variables, in two sweeps. The row above is
/// the second; the first (the same prompt without a no-tools sentence) read `medium` 4,076 /
/// 4,967, `high` 5,846 / 5,532, `xhigh` 10,509 / (did not finish), `max` 32,052 / 23,028, and
/// its two `low` samples wrote tool calls as text into a tool-less turn, so they measured
/// nothing. `high` sat above `medium` in all four samples of both sweeps, and `max` ran five to
/// eight times `medium`, so both are declared. `low` has one clean sweep and `xhigh` all but
/// touched `high` in it (6,647 against 6,514), so neither cleared the bar; both are
/// re-declarable from the environment if a workload shows otherwise.
///
/// **Sonnet 5.5 (superseded) was measured on 2026-10-17**, on the pinned CLI (2.1.302) with
/// `ANTHROPIC_MODEL=claude-sonnet-5-5`, no API-key variables and no tools, on two prompts. The
/// row above is the second (a digit-sum count); the first (a divisibility count) read `low`
/// 845 / 861, `medium` 824 / 844, `high` 1,148 / 895, `xhigh` 1,091 / 1,071, `max` 2,313 /
/// 3,618. The login accepted all five values. `low` was indistinguishable from `medium` on
/// both prompts; `high` sat above both `medium` samples on both; `max` ran two to four times
/// `medium`. `xhigh` fell inside `high`'s range on the first prompt and only just above it on
/// the second, so it did not clear the bar. The scale declared then was Opus 5.5's, and so was
/// the default.
///
/// **The default is the model's CLI default, captured on the wire, and it is per model**: with
/// no `--effort` the CLI sends `output_config.effort = "medium"` for `claude-opus-5-6` (captured
/// on 2.1.354, 2026-12-21) and `claude-sonnet-5-6` (the same CLI, 2026-12-22), `"medium"` for
/// `claude-opus-5-5`, `claude-sonnet-5-5` (2.1.302, 2026-10-17) and `claude-fable-5-2` (2.1.322,
/// 2026-11-17), and `"high"` for `claude-fable-5-1` (2026-09-24), all against a local listener
/// with nothing sent to a provider; `high` for the rest, captured 2026-09-10. An
/// override that leaves out the built-in's default is refused with a warning and the built-in
/// scale stands. A picker that did not list the value a turn actually runs at would be
/// describing a model that is not the one answering. The values themselves are held to what the
/// harness can deliver by the startup gate.
fn effort_from_env(prefix: &str, id: &str, built_in: Option<EffortScale>) -> Option<EffortScale> {
    let Ok(raw) = std::env::var(format!("{prefix}_EFFORT")) else {
        return built_in;
    };
    let values: Vec<String> = raw
        .split(',')
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
        .collect();
    if values.is_empty() {
        return None;
    }
    // The value a turn that names no effort runs at is the built-in's default, not a
    // constant: the CLI's own default is per model (`medium` for Opus 5.6, `high` for some
    // others). A model with no built-in scale falls back to `high`, as before.
    let default = built_in
        .as_ref()
        .map_or_else(|| "high".to_string(), |s| s.default.clone());
    if !values.contains(&default) {
        eprintln!(
            "jesse-bridge: WARNING {prefix}_EFFORT leaves out '{default}', the value a turn \
             that names no effort runs at; keeping model '{id}''s built-in effort scale."
        );
        return built_in;
    }
    Some(EffortScale {
        kind: EffortKind::Scale,
        values,
        default,
    })
}

/// The optional `effort = { kind, values, default }` sub-table of a `[[models]]` entry.
#[derive(Deserialize, Debug, Default, Clone)]
pub struct EffortToml {
    pub kind: Option<String>,
    pub values: Option<Vec<String>>,
    pub default: Option<String>,
}

/// Build an [`EffortScale`] from its declaration, or say what is wrong with it. Checked here for
/// SHAPE only (kind, non-empty, no duplicates, default among the values, a toggle has two); the
/// startup gate checks the values against what the model's HARNESS can deliver, because only it
/// knows the harness.
pub fn parse_effort_toml(t: &EffortToml) -> Result<EffortScale, String> {
    let kind = match t.kind.as_deref().map(str::trim).unwrap_or("scale") {
        k if k.eq_ignore_ascii_case("scale") => EffortKind::Scale,
        k if k.eq_ignore_ascii_case("toggle") => EffortKind::Toggle,
        other => {
            return Err(format!(
                "effort kind '{other}' (expected \"scale\" or \"toggle\")"
            ))
        }
    };
    let values: Vec<String> = t
        .values
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
        .collect();
    if values.is_empty() {
        return Err(
            "effort has no values — delete the key rather than declare an empty scale".into(),
        );
    }
    let mut seen = std::collections::HashSet::new();
    if let Some(dup) = values.iter().find(|v| !seen.insert(v.as_str())) {
        return Err(format!("effort value '{dup}' is declared twice"));
    }
    if kind == EffortKind::Toggle && values.len() != 2 {
        return Err(format!(
            "an effort toggle has exactly two values [off, on]; this one has {}",
            values.len()
        ));
    }
    let default = t
        .default
        .as_deref()
        .map(|d| d.trim().to_ascii_lowercase())
        .ok_or("effort needs a `default` — the value a turn runs at when it names none")?;
    if !values.contains(&default) {
        return Err(format!(
            "effort default '{default}' is not one of its values {values:?}"
        ));
    }
    Ok(EffortScale {
        kind,
        values,
        default,
    })
}

/// The per-model tuning the `codex` harness turns into `-c` overrides, each `None` unless the
/// operator set it.
///
/// **Grouped for the same reason [`DirectQuirks`] is**: these are read by ONE harness, they
/// default to "emit nothing", and a reader asking "what does Codex take?" gets one answer
/// instead of two fields scattered among the wire keys. Neither field is a containment
/// control — both are emitted after the containment flags, alongside the provider args, so
/// the boundary stays visibly separate. See [`codex_model_args`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
pub struct CodexTuning {
    /// `model_reasoning_effort`. `None` — the default — emits nothing, which is Codex's own
    /// "use whatever this model does by default".
    pub reasoning_effort: Option<ReasoningEffort>,
    /// `model_auto_compact_token_limit`: the context size at which the child compacts.
    ///
    /// **The operator-facing key is `auto_compact_token_limit`; the wire key is
    /// `model_auto_compact_token_limit`**, and the prefix is not optional — measured on
    /// codex-cli 0.153.4, 0.169.0 and 0.177.3, `-c auto_compact_token_limit=…` is rejected as
    /// an unknown field under `--strict-config` while the prefixed spelling is accepted.
    ///
    /// It exists because a large context is not uniformly priced: `gpt-6.3-astra` (and
    /// `gpt-6.2-sol`) carry a 1.05M-token window but bill input and cached input at 2x and
    /// output at 1.5x for a request above 272K input tokens, so an operator
    /// who wants the model without the surcharge needs a way to cap a session below that
    /// line. Absent, the child keeps its own built-in limit.
    pub auto_compact_token_limit: Option<u64>,
}

/// Per-host wire quirks for a `direct` model, each `None` unless the operator set it.
///
/// **THREE `Option<bool>`s RATHER THAN THREE `bool`s**, and the difference is the whole point:
/// the agent layer already picks a default per host (reasoning-effort and strict-tools on for
/// `api.openai.com`, off elsewhere; multiple system messages off everywhere), and a plain
/// `bool` here would silently overwrite all three whenever an operator set one. `None` means
/// "keep what the host default chose".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
pub struct DirectQuirks {
    /// Send `reasoning_effort` on the Chat wire when thinking is not off.
    pub reasoning_effort_supported: Option<bool>,
    /// Emit the system prefix as several leading system messages rather than one.
    pub multiple_system_messages: Option<bool>,
    /// Pass a tool's `strict` flag through to the wire.
    pub strict_tools: Option<bool>,
}

/// One selectable model in the registry. Built from the built-in ambient default, the
/// `JESSE_MODEL_*` env triples, and the declarative `[[models]]` config; holds no secret
/// beyond what the env supplied (the token lives ONLY inside `backend`, resolved from a
/// named env var, and is never serialized to a client or to `model.json`).
#[derive(Debug, Clone)]
pub struct RegistryModel {
    /// The stable id the store + endpoints key on — a **FAMILY** id, carrying no version
    /// (`opus`, `glm`, `kimi`, `local`, or any declarative id).
    ///
    /// **VERSION-FREE ON PURPOSE.** The id is what the switch persists and what every
    /// endpoint keys on, so a version inside it makes a backend bump either a lie (the
    /// picker still says 5.2 while the slug points at 5.3) or a code change plus a release.
    /// The version moved to [`RegistryModel::version`], which is env-overridable exactly
    /// like the slug — see [`model_version_from_env`].
    ///
    /// The old versioned ids did not disappear: each family keeps them in
    /// [`RegistryModel::aliases`], so a selection persisted as `glm-5.2` still resolves.
    pub id: String,
    /// The backend version this entry currently points at (`5.2`, `K3`), or `None` for a
    /// family that has no version to show (`opus`, `local`).
    ///
    /// **DECLARED, NOT DISCOVERED.** Nothing on the wire reports a version, so this is the
    /// operator's statement about which backend the slug names. It exists so a bump is one
    /// configuration change: `JESSE_MODEL_GLM_MODEL` moves the slug,
    /// `JESSE_MODEL_GLM_VERSION` moves the version, and the label follows the second
    /// automatically because it is derived from it (see [`derive_model_label`]).
    pub version: Option<String>,
    /// The human label shown in the app's switcher.
    ///
    /// DERIVED from family + version unless the entry declared one explicitly. The
    /// derivation is what makes the acceptance property hold: repointing a family at a new
    /// backend version changes the slug, the version string and the picker label together,
    /// from configuration alone.
    pub label: String,
    /// Ids that used to name this entry and must keep resolving — the old versioned ids.
    ///
    /// A persisted selection is a bare string in `model.json`; renaming an entry therefore
    /// ORPHANS it, and the degrade path in `State::resolve_active_model` would silently drop
    /// the operator back onto the ambient default. An alias makes the rename invisible: the
    /// registry resolves the old id to this entry, and the endpoints persist the CANONICAL
    /// id back so the alias is needed exactly once per device.
    ///
    /// An exact id always beats an alias — see [`ModelRegistry::get`].
    pub aliases: Vec<String>,
    pub kind: ModelKind,
    /// The API surface this model's turn is spoken on — see [`Wire`].
    ///
    /// **`kind` says where the backend lives; this says what it speaks.** Absent from config
    /// it is [`Wire::default_for_kind`], so every configuration written before this key
    /// existed resolves to exactly the wire its `kind` already implied and nothing about it
    /// moves. Set explicitly (`wire = "messages" | "chat" | "responses"` in `[[models]]`, or
    /// `JESSE_MODEL_<ID>_WIRE`) it is the operator saying the pair the old single key could
    /// not spell — a hosted endpoint on the Responses surface, say.
    ///
    /// [`validate_model_config`] refuses a model whose wire its harness does not support,
    /// naming all three, so a wire nothing can drive is a startup error rather than a turn
    /// that 404s. The health prober reads it too: the probe path default follows the WIRE,
    /// not the kind — see [`default_health_path`].
    pub wire: Wire,
    /// `(base_url, auth_token, model_id)` — the same all-or-nothing triple shape as the
    /// role backends. `None` for the ambient entry (it applies nothing) AND for a
    /// hosted/local entry whose triple did not fully resolve (then `configured` is false).
    pub backend: Option<(String, String, String)>,
    /// The subagent model id the switch propagates via `CLAUDE_CODE_SUBAGENT_MODEL` (default
    /// = the backend's `model_id`; a declarative entry may override it). `None` for the
    /// ambient entry and any unconfigured entry.
    pub subagent_model: Option<String>,
    /// Whether this entry's backend/token RESOLVED (a selectable model must also be HEALTHY —
    /// see [`model_health`]). Ambient is always configured; a hosted/local entry is
    /// configured IFF its triple resolved (its token env var was set).
    pub configured: bool,
    /// The MOST this model may be granted — a CEILING, not a grant. `Write` means it may
    /// change the vault; `Read` that it may read and search; `Basic` that it may have no
    /// tools at all. Absent from config it is [`Capability::Write`]: every model is
    /// READ-WRITE by default and `read_only = true` narrows it (see [`DEFAULT_MODEL_LEVEL`]).
    /// Configuration can produce only `Read` or `Write` for a model; `Basic` is a JOB posture
    /// (titles, diet extraction), reached through [`RoutedJob::required`], never a model's.
    ///
    /// It is a ceiling because the JOB sets the actual grant beneath it — see
    /// [`turn_capability`] and [`RoutedJob::required`]. A `Write` model serving a title runs
    /// at `Basic`; a `Read` model backing a conversation runs read-only.
    ///
    /// Config-only, deliberately: it is not settable from a client. The per-model writes
    /// toggle this replaced was (`POST /jesse/model/{id}/writes`, removed), which put a
    /// containment decision on the phone.
    pub level: Capability,
    /// The harness that runs this model's child, by [`Harness::id`]. `claude-code` when the
    /// entry declares none. The registry instantiates only the harnesses some configured
    /// model actually names.
    pub harness: String,
    /// How this model's token is presented, when the per-host default is wrong.
    ///
    /// `None` — the overwhelmingly common case — means the agent layer decides by HOST:
    /// `x-api-key` for `api.anthropic.com`, bearer everywhere else. Set it when a gateway in
    /// front of one of those wants the other header, which is a real deployment shape no host
    /// test can recognise. **Read only by the `direct` harness**: the CLI harnesses hand their
    /// child a token through the environment and the CLI chooses its own header.
    pub auth_scheme: Option<DirectAuthScheme>,
    /// Per-host wire quirks, when the agent layer's defaults are wrong for this endpoint.
    ///
    /// Every field is `Option` and `None` means "keep the default the agent layer picked for
    /// this host", so setting one quirk never silently resets the other two. **Read only by
    /// the `direct` harness.**
    pub quirks: DirectQuirks,
    /// The per-model tuning the `codex` harness emits as `-c` overrides. **Read only by the
    /// `codex` harness**, the same way `quirks` and `thinking` above are read only by
    /// `direct`. Default (both fields `None`) emits nothing and is byte-for-byte the argv
    /// every Codex turn had before these keys existed.
    pub codex: CodexTuning,
    /// How hard this model should think before answering, when the wire supports it.
    ///
    /// `None` means `off`, which is the default for every model and the only value that is
    /// certainly safe: a host that has no reasoning concept rejects the field outright, so
    /// asking for thinking is opt-in per model. **Read only by the `direct` harness.**
    pub thinking: Option<DirectThinking>,
    /// The price deck for the per-turn cost badge.
    pub price: PriceDeck,
    /// The health-probe cadence + endpoint for this model (unused for the ambient entry,
    /// which is healthy by construction and never probed).
    pub health: HealthConfig,
    /// The ordered vision helpers this (text) model is PAIRED with. Empty for the
    /// common case and for every helper entry itself: an empty list means this model
    /// cannot see attachments (handled the old way). A non-empty list confers vision,
    /// routed by [`VisionRole`]. Partner ids that don't resolve to a configured entry
    /// are inert (warned once at startup — see [`validate_vision_pairings`]).
    pub vision: Vec<VisionPartner>,
    /// Complementary mode: for a SINGLE attachment, call BOTH paired helpers and
    /// concatenate their outputs under labeled sections (default off). Only meaningful
    /// with a doc+general pair; ignored for a lone `Any` helper.
    pub vision_complementary: bool,
    /// Whether this entry's provider takes recorded audio for transcription, and how:
    /// the wire shape, the speech slug, and the provider's size and duration limits. `None`
    /// for every provider that does not (the Anthropic surface takes no audio).
    ///
    /// Declaring it makes the entry SELECTABLE as a hosted speech engine
    /// (`GET /jesse/speech`, `JESSE_SPEECH_ENGINE=hosted:<id>`); it never makes one selected.
    /// The request reuses this entry's base URL (or the capability's own endpoint, for a
    /// provider that serves audio on another host) and this entry's token: no new secret.
    pub transcription: Option<crate::speech::hosted::TranscriptionCapability>,
    /// The model the bridge's OWN login is told to run — `ANTHROPIC_MODEL` on the child with
    /// no base URL and no token — or `None` to let that login run its own default.
    ///
    /// Only an entry with no `backend` reads this: a third-party backend's slug is the third
    /// member of that triple and travels with it. So it is set on the ambient `opus` when an
    /// operator pins it (`JESSE_MODEL_OPUS_MODEL`) and on a [`ModelKind::Subscription`] entry,
    /// whose whole configuration it is, and is `None` everywhere else.
    ///
    /// It exists because the ambient path used to have NO way to name a model: the child got
    /// `ANTHROPIC_MODEL` only as part of a full backend triple, so a turn on the subscription
    /// login always ran the CLI's own default and nothing in config could say otherwise. The
    /// codex harness closed the same gap for its subscription posture in `codex_model_args`;
    /// this is the claude-code half.
    pub login_model: Option<String>,
    /// The family's DISPLAY name (`GLM`, `Claude`), or `None` to let the id stand in for it.
    ///
    /// Reported on the wire so a client can GROUP the picker by family without parsing it back
    /// out of a label: two entries of one family (Opus and Fable, both `Claude`) get a section
    /// header, and a family of one gets none. Nothing in the bridge keys on it.
    pub family: Option<String>,
    /// The effort scale this model DECLARES, or `None` when effort does nothing measurable on it
    /// — in which case the app renders no effort control at all. See [`EffortScale`].
    pub effort: Option<EffortScale>,
}

/// The set of models the conversation can be switched onto. Ordered as presented to the
/// app (default first). Built once at startup from env; read-only thereafter.
#[derive(Debug, Clone)]
pub struct ModelRegistry {
    pub models: Vec<RegistryModel>,
}

/// The id of the default, always-available model. Selecting it reproduces today's
/// behavior byte-for-byte (no overrides, normal allowlist, writes-on).
pub const DEFAULT_MODEL_ID: &str = "opus";

/// The level a model gets when its config says nothing about access: [`Capability::Write`].
///
/// **READ-WRITE BY DEFAULT, AND READ-ONLY AS AN OPT-IN FLAG** (`read_only = true`, or
/// `JESSE_MODEL_<ID>_READ_ONLY=1` for a built-in). This was `Read` — "the safe direction" —
/// until the operator decided otherwise: every model is trusted with the vault unless its
/// entry narrows it. The consequence is stated where it bites, in `jesse.example.toml` and the
/// changelog: a third-party hosted model gets vault writes the moment its token is set.
///
/// Still a CEILING, never a grant: the JOB sets the actual grant beneath it (see
/// [`turn_capability`] and [`RoutedJob::required`]), so a read-write model serving a title
/// still runs with no tools at all.
pub const DEFAULT_MODEL_LEVEL: Capability = Capability::Write;

/// What a model may touch, resolved from its declaration: READ-WRITE unless it says
/// `read_only = true`.
///
/// **THE DEFAULT IS WRITE.** Every model an operator arms can change the vault unless its
/// entry opts out; read-only is the flag, not the starting point. That is a deliberate
/// inversion of the old `level` key, whose absent value was `read`, and it means a
/// third-party hosted provider gets vault write access the moment its token is set.
///
/// **The old `level` key still loads**, mapped to its nearest new meaning, with ONE warning
/// per mapped value so an operator learns the key is retired without the bridge refusing a
/// config that used to start:
///
/// | `level`   | becomes             | why                                                     |
/// |-----------|---------------------|---------------------------------------------------------|
/// | `"write"` | read-write          | the new default, so the key says nothing any more       |
/// | `"read"`  | `read_only = true`  | the same posture, spelled the new way                   |
/// | `"basic"` | `read_only = true`  | no-tools is not a model posture any more; read-only is  |
/// |           |                     | the nearest one that exists, and it never WIDENS a      |
/// |           |                     | model an operator deliberately kept narrow into writes  |
///
/// `read_only` wins when both are present (it is the key that is not retired), and that too
/// warns, because two keys disagreeing is the operator's to resolve. An unrecognised `level`
/// is still a startup ERROR — see `validate_model_config` — so a typo is never a silent
/// widening to write; here it resolves to `None` and the caller falls back to the default,
/// which the gate then refuses to let start.
///
/// Returns the level and, when a retired value was mapped, the one warning to print.
pub fn resolve_model_access(
    read_only: Option<bool>,
    level: Option<&str>,
) -> (Option<Capability>, Option<String>) {
    let level = level.map(str::trim).filter(|s| !s.is_empty());
    let mapped = level.and_then(|raw| match raw.to_ascii_lowercase().as_str() {
        "write" => Some((raw, Capability::Write)),
        "read" | "basic" => Some((raw, Capability::Read)),
        _ => None,
    });
    match (read_only, mapped) {
        (Some(ro), None) => (Some(access_level(ro)), None),
        (Some(ro), Some((raw, _))) => (
            Some(access_level(ro)),
            Some(format!(
                "`level = \"{raw}\"` is retired and is IGNORED here because `read_only = {ro}` \
                 is also set; delete `level`."
            )),
        ),
        (None, Some((raw, cap))) => (
            Some(cap),
            Some(format!(
                "`level = \"{raw}\"` is retired; it was read as {}. {}",
                if cap == Capability::Write {
                    "read-write, which is now the default"
                } else {
                    "`read_only = true`"
                },
                if cap == Capability::Write {
                    "Delete the key."
                } else {
                    "Replace it with `read_only = true`."
                }
            )),
        ),
        (None, None) => (None, None),
    }
}

/// The level a `read_only` flag names.
pub fn access_level(read_only: bool) -> Capability {
    if read_only {
        Capability::Read
    } else {
        Capability::Write
    }
}

impl ModelRegistry {
    /// Look up an entry by its canonical id, then — only if nothing matched — by ALIAS.
    ///
    /// **TWO PASSES, NOT ONE, AND THE ORDER IS LOAD-BEARING.** A single pass that accepted
    /// either would let an alias on one entry shadow another entry's real id, which is a
    /// silent mis-route: the operator selects `kimi`, and a stale alias somewhere sends the
    /// turn to a different backend. An exact id always wins, so an alias can only ever
    /// resolve a name nothing else claims.
    ///
    /// This is what makes the versionless-id rename invisible to a device that persisted
    /// `glm-5.2` before the rename: every caller in the bridge — the selection resolve, the
    /// per-turn `model` field, `POST /jesse/model`, the routing walk, the schedule's `model`
    /// key — reaches the registry through here.
    pub fn get(&self, id: &str) -> Option<&RegistryModel> {
        self.models.iter().find(|m| m.id == id).or_else(|| {
            self.models
                .iter()
                .find(|m| m.aliases.iter().any(|a| a == id))
        })
    }

    /// Every name the registry answers to — canonical ids first, then aliases.
    ///
    /// What a validator that checks "does this name a model?" must ask, rather than the id
    /// list: a `[[schedule]]` job whose `model` key was written before the family rename
    /// names an alias, and rejecting it would fail the whole schedule file at boot over a
    /// name the registry resolves perfectly well.
    pub fn known_ids(&self) -> Vec<String> {
        let mut out: Vec<String> = self.models.iter().map(|m| m.id.clone()).collect();
        for m in &self.models {
            out.extend(m.aliases.iter().cloned());
        }
        out
    }

    /// The CANONICAL id for a name that may be an alias, or `None` when nothing claims it.
    ///
    /// The endpoints persist THIS rather than what the client sent, so an alias is needed
    /// exactly once per device: the first selection carrying the old id writes the new one
    /// back, and the alias is thereafter dead weight rather than a load-bearing indirection.
    pub fn canonical_id(&self, id: &str) -> Option<&str> {
        self.get(id).map(|m| m.id.as_str())
    }

    /// The default (ambient) entry — always present, so this never panics in practice;
    /// falls back to a synthesized ambient opus if somehow absent.
    pub fn default_model(&self) -> &RegistryModel {
        self.get(DEFAULT_MODEL_ID)
            .unwrap_or_else(|| &self.models[0])
    }

    /// Whether `id` names an entry that exists AND is CONFIGURED (its backend/token
    /// resolved). Selectability additionally requires the model to be HEALTHY at the moment
    /// of selection — the endpoint layer combines this with the live [`HealthStore`] (see
    /// [`model_health`]); this alone cannot know the dynamic health state.
    pub fn is_configured(&self, id: &str) -> bool {
        self.get(id).map(|m| m.configured).unwrap_or(false)
    }

    /// The opus-only registry: the single always-available ambient default and nothing
    /// else. The test fixture and any deploy with no `JESSE_MODEL_*` env resolve to
    /// exactly this, so an unconfigured bridge behaves byte-for-byte as before.
    pub fn opus_only() -> Self {
        ModelRegistry {
            models: vec![opus_entry()],
        }
    }

    /// Build the registry by MERGING three sources, later overriding earlier BY ID:
    ///   1. the built-in ambient `opus` (always present, never configurable — a declarative
    ///      or env entry that tries to redefine it is refused);
    ///   2. the `JESSE_MODEL_GLM_*` / `JESSE_MODEL_KIMI_*` / `JESSE_MODEL_QWEN_*` /
    ///      `JESSE_MODEL_MUSE_*` / `JESSE_MODEL_MINIMAX_*` / `JESSE_MODEL_LOCAL_*` env triples:
    ///      one entry per model, each on one harness, with every id a model used to answer to
    ///      kept as an alias so nothing deployed breaks;
    ///   3. the declarative `[[models]]` array from the bridge config file (the same TOML the
    ///      persona loads from — see [`load_local_models`]).
    ///
    /// Then, on the MERGED list, a `minimax` entry with no key of its own borrows the Fireworks
    /// key another entry already runs on ([`ModelRegistry::lend_fireworks_key_to_minimax`]).
    ///
    /// With NO model config (no `JESSE_MODEL_*`, no `[[models]]`) this is exactly the
    /// opus-only registry, so an unconfigured bridge is byte-for-byte today's behavior.
    /// `home` is the captured `Config.home`, used to locate the config file.
    pub fn from_env(home: &str) -> Self {
        // Source 1: the built-in ambient default, first (the app presents default-first).
        // `opus_env_entry` rather than `opus_entry`: identical unless `JESSE_MODEL_OPUS_MODEL`
        // pins a slug. Then the other models on the same login, right beside it.
        let mut models: Vec<RegistryModel> = vec![opus_env_entry()];
        upsert_model(&mut models, fable_env_entry());
        upsert_model(&mut models, sonnet_env_entry());

        // The global default probe-interval override (`JESSE_HEALTH_INTERVAL_SECS`), resolved
        // ONCE here so a bad value warns a single time. An explicit per-model interval still
        // wins; env-triple models (which carry no explicit interval) pick up this default.
        let global_health_interval = health_interval_override();
        let default_health_interval =
            global_health_interval.unwrap_or(DEFAULT_HEALTH_INTERVAL_SECS);
        // Likewise the global per-probe-timeout override (`JESSE_HEALTH_TIMEOUT_SECS`). Unlike
        // the interval this is NOT collapsed to a single default here: each env entry carries
        // its own built-in budget (a reasoning model needs a wider one), and the override wins
        // over that only when actually set.
        let global_health_timeout = health_timeout_override();

        // Source 2: the built-in env triples. ONE ENTRY PER MODEL, ON ONE HARNESS: each model
        // is registered once, on the Anthropic surface wherever the provider serves it on
        // `/v1/messages` (all five Fireworks families do), and on the codex harness only
        // where it does not. A second entry for the same weights on another harness is two
        // containment postures for one choice, and the picker cannot explain the difference.
        upsert_model(
            &mut models,
            glm_env_entry(default_health_interval, global_health_timeout),
        );
        upsert_model(
            &mut models,
            kimi_env_entry(default_health_interval, global_health_timeout),
        );
        upsert_model(
            &mut models,
            qwen_env_entry(default_health_interval, global_health_timeout),
        );
        upsert_model(
            &mut models,
            muse_env_entry(default_health_interval, global_health_timeout),
        );
        upsert_model(
            &mut models,
            minimax_env_entry(default_health_interval, global_health_timeout),
        );
        // The three Gemini entries. Unlike every built-in entry above them these run on the
        // `direct` harness over the `chat` wire, because Google serves no Messages surface
        // for a CLI harness to talk to. Each is armed by its own `_AUTH_TOKEN` alone and
        // ships unconfigured without it, exactly like the Fireworks families.
        upsert_model(
            &mut models,
            gemini_pro_env_entry(default_health_interval, global_health_timeout),
        );
        upsert_model(
            &mut models,
            gemini_flash_env_entry(default_health_interval, global_health_timeout),
        );
        upsert_model(
            &mut models,
            gemini_flash_lite_env_entry(default_health_interval, global_health_timeout),
        );
        warn_retired_model_env();
        upsert_model(
            &mut models,
            local_env_entry(default_health_interval, global_health_timeout),
        );

        // Source 3: the declarative `[[models]]` entries (later overrides earlier by id).
        let mut minimax_declared = false;
        for decl in load_local_models(home) {
            if let Some(m) =
                registry_model_from_toml(&decl, global_health_interval, global_health_timeout)
            {
                minimax_declared |= m.id == MINIMAX_ID;
                upsert_model(&mut models, m);
            }
        }
        let mut registry = ModelRegistry { models };
        // AFTER the merge, so a lender the config file repointed is judged by where it really
        // points. A declared `minimax` names its own key variable and never borrows.
        if !minimax_declared {
            registry.lend_fireworks_key_to_minimax();
        }

        // An alias that can never fire is a silent no-op, and a persisted selection is
        // exactly what it was supposed to rescue. Log once per dead alias.
        validate_model_aliases(&registry.models);

        // A paired vision helper that doesn't resolve is a config error worth shouting
        // about — never a silent no-op. Log once per broken pairing at startup.
        validate_vision_pairings(&registry.models);

        registry
    }

    /// Arm the built-in `minimax` entry with the Fireworks key the bridge already holds, when
    /// `JESSE_MODEL_MINIMAX_AUTH_TOKEN` gave it none. The key is that of the first configured
    /// entry in [`MINIMAX_KEY_LENDERS`] order.
    ///
    /// **A BORROWED KEY GOES TO THE FIREWORKS API HOST AND NOWHERE ELSE.** Both ends are
    /// checked with [`is_fireworks_api`]: a lender pointed at a gateway or another provider
    /// holds some other key, and a `minimax` pointed elsewhere must not be handed this one. For
    /// the same reason a borrowing entry offers NO transcription: Fireworks' speech is on a
    /// different host ([`FIREWORKS_AUDIO_BASE_URL`]). A lender that offers speech still does.
    ///
    /// With nothing to borrow the entry stays unconfigured, which hides it from the picker.
    fn lend_fireworks_key_to_minimax(&mut self) {
        let Some(at) = self
            .models
            .iter()
            .position(|m| m.id == MINIMAX_ID && !m.configured)
        else {
            return;
        };
        let env_base = env_string("JESSE_MODEL_MINIMAX_BASE_URL");
        let lent = is_fireworks_api(env_base.as_deref().unwrap_or(FIREWORKS_ANTHROPIC_BASE_URL))
            .then(|| {
                MINIMAX_KEY_LENDERS.iter().find_map(|id| {
                    let lender = self.get(id).filter(|m| m.configured)?;
                    let (base, token, _) = lender.backend.as_ref()?;
                    is_fireworks_api(base).then(|| (lender.id.clone(), token.clone()))
                })
            })
            .flatten();
        if let Some((lender, _)) = &lent {
            eprintln!(
                "jesse-bridge: model '{MINIMAX_ID}' uses the Fireworks key of model '{lender}' \
                 (JESSE_MODEL_MINIMAX_AUTH_TOKEN is not set)."
            );
        }
        let backend = minimax_backend(env_base, lent.map(|(_, token)| token));
        let entry = &mut self.models[at];
        entry.subagent_model = backend.as_ref().map(|(_, _, m)| m.clone());
        entry.configured = backend.is_some();
        entry.backend = backend;
        entry.transcription = None;
    }

    /// Resolve a vision partner id to its registered entry, but ONLY when that entry is
    /// configured (its backend/token resolved) — an unconfigured partner is treated as
    /// absent so it can never be called. This is the single gate both the capability
    /// view (`GET /jesse/models`) and the live preprocessor consult.
    pub fn vision_partner(&self, id: &str) -> Option<&RegistryModel> {
        self.get(id).filter(|m| m.configured)
    }

    /// Whether a model actually HAS working vision: it is paired AND at least one partner
    /// resolves to a configured registered model. A paired-but-all-broken model reports
    /// `false` here (and `GET /jesse/models` shows no-vision), never a silent half-state.
    pub fn vision_enabled(&self, m: &RegistryModel) -> bool {
        m.vision
            .iter()
            .any(|p| self.vision_partner(&p.id).is_some())
    }
}

/// Warn once for every alias that can never resolve to the entry that declares it — either
/// because a real entry already claims the name (an exact id always wins, see
/// [`ModelRegistry::get`]) or because two entries claim the same alias (the earlier one
/// wins, and the later entry's alias is dead).
///
/// A WARNING RATHER THAN AN ERROR, unlike the level and wire checks in `validate_model_config`:
/// an alias grants nothing and gates nothing, so a dead one costs an operator a resolution
/// they expected, never a posture they did not intend. What it must not be is SILENT — the
/// whole reason an alias exists is that somebody's persisted selection depends on it.
fn validate_model_aliases(models: &[RegistryModel]) {
    let ids: std::collections::HashSet<&str> = models.iter().map(|m| m.id.as_str()).collect();
    let mut claimed: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    for m in models {
        for a in &m.aliases {
            if ids.contains(a.as_str()) {
                eprintln!(
                    "jesse-bridge: WARNING model '{}' declares alias '{a}', which is already \
                     the canonical id of another entry — an exact id always wins, so this \
                     alias resolves nothing. Remove it or rename the alias.",
                    m.id
                );
                continue;
            }
            if let Some(first) = claimed.insert(a.as_str(), m.id.as_str()) {
                eprintln!(
                    "jesse-bridge: WARNING models '{first}' and '{}' both declare alias \
                     '{a}'; '{first}' wins (registry order) and '{}''s alias is INERT. A \
                     selection persisted as '{a}' will resolve to '{first}'.",
                    m.id, m.id
                );
            }
        }
    }
}

/// Log a loud warning for every paired vision partner that does NOT resolve to a
/// configured registered model — a paired-but-broken helper must be visible, never a
/// silent no-op. Does not mutate the registry: resolution happens again at call time,
/// and the capability view reports vision as enabled only when a partner actually resolves.
fn validate_vision_pairings(models: &[RegistryModel]) {
    let configured: std::collections::HashSet<&str> = models
        .iter()
        .filter(|m| m.configured)
        .map(|m| m.id.as_str())
        .collect();
    for m in models {
        for p in &m.vision {
            if !configured.contains(p.id.as_str()) {
                eprintln!(
                    "jesse-bridge: WARNING model '{}' is paired with vision helper '{}' \
                     (role {}) which is not a configured registered model — that partner \
                     is INERT (an attachment routed to it is dropped with a note in the \
                     spliced block). Register '{}' (a [[models]] entry or JESSE_MODEL_* \
                     triple whose token env var is set) to arm it.",
                    m.id,
                    p.id,
                    p.role.as_str(),
                    p.id
                );
            }
        }
    }
}

/// Insert `m` into the list, REPLACING any existing entry that answers to `m`'s id IN PLACE
/// (stable order, default-first preserved) or appending it when new. The ambient `opus`
/// default is protected: an entry that tries to take its id is refused with a warning, so
/// `opus` stays byte-for-byte the built-in. This is what makes the three-source merge "later
/// overrides earlier by id" while keeping the always-present ambient default untouchable.
///
/// **"ANSWERS TO" MEANS BY ALIAS TOO, and that is what keeps an existing config working.**
/// `jesse.example.toml` documents overriding a built-in by declaring a `[[models]]` entry
/// with the same id, and the ids the built-ins had were the versioned ones. Matching on the
/// canonical id alone would have turned every such deploy's OVERRIDE into a SECOND entry
/// beside the built-in it meant to replace — two GLMs in the picker, one of them the
/// defaults the operator was overriding.
///
/// The replacement then answers to every name its predecessor answered to (the union of both
/// alias sets, plus the replaced entry's own id when it differs), so no persisted selection
/// is orphaned by an override either. An entry cannot alias its own id; that would be a
/// self-loop the lookup never reaches.
fn upsert_model(models: &mut Vec<RegistryModel>, mut m: RegistryModel) {
    if m.id == DEFAULT_MODEL_ID || matches!(m.kind, ModelKind::Ambient) {
        eprintln!(
            "jesse-bridge: WARNING model '{}' would redefine the built-in ambient default \
             ('{DEFAULT_MODEL_ID}'); ignoring it — the ambient default is never configurable.",
            m.id
        );
        return;
    }
    let at = models
        .iter()
        .position(|e| e.id == m.id)
        .or_else(|| models.iter().position(|e| e.aliases.contains(&m.id)));
    if let Some(at) = at {
        let existing = &models[at];
        let mut inherited: Vec<String> = existing.aliases.clone();
        if existing.id != m.id {
            inherited.push(existing.id.clone());
        }
        for a in inherited {
            if a != m.id && !m.aliases.contains(&a) {
                m.aliases.push(a);
            }
        }
        models[at] = m;
    } else {
        models.push(m);
    }
}

/// The Fireworks host every built-in Fireworks entry defaults its `base_url` to: the
/// Anthropic-compatible surface, to which Claude Code appends `/v1/messages`. No `/v1` suffix
/// — that is the OpenAI-style API root, a different surface.
const FIREWORKS_ANTHROPIC_BASE_URL: &str = "https://api.fireworks.ai/inference";

/// Whether `base_url` is Fireworks' own API: https, the exact host, the default port. The
/// boundary a borrowed Fireworks key never crosses, so anything unparseable is a no.
fn is_fireworks_api(base_url: &str) -> bool {
    reqwest::Url::parse(base_url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str() == Some(crate::quota::FIREWORKS_HOST)
            && u.port().is_none()
    })
}

/// The slugs the `glm` entry ran before bridge 0.274.0. Both ran with the scale measured on 5.3.
const GLM_5P2_MODEL: &str = "accounts/fireworks/models/glm-5p2";
const GLM_5P3_MODEL: &str = "accounts/fireworks/models/glm-5p3";

/// The built-in effort scale for the `glm` entry, chosen by slug as [`qwen_effort_scale`] is.
/// GLM 5.4 declares `high` and `max`, the only levels that stood apart on it (see the table
/// above [`effort_from_env`]). An entry pinned back to 5.3 keeps the scale measured on 5.3, and
/// one pinned to 5.2 keeps that same scale, which is what it had.
fn glm_effort_scale(slug: Option<&str>) -> Option<EffortScale> {
    let values: &[&str] = match slug {
        Some(GLM_5P2_MODEL | GLM_5P3_MODEL) => &["low", "high", "max"],
        _ => &["high", "max"],
    };
    Some(EffortScale::scale(values, "high"))
}

/// The `glm` env-triple entry (hosted on Fireworks' Anthropic surface), pointed at GLM 5.4.
/// base + model DEFAULT; only the token must be supplied, so an operator arms GLM with a
/// single secret env var.
///
/// **THE ID IS THE FAMILY, NOT THE VERSION**, and `glm-5.2` is kept as an alias so a
/// selection persisted before the rename still resolves. The version it displays comes from
/// `JESSE_MODEL_GLM_VERSION`, beside the slug's own `JESSE_MODEL_GLM_MODEL`, so a bump is
/// two launch-environment lines and no release. Pinning a deploy back to 5.2 is those two
/// lines plus `JESSE_MODEL_GLM_PRICE_CACHED=0.14`, since 5.2's cached rate differs.
///
/// **5.4 SINCE BRIDGE 0.274.0; 5.3 BEFORE IT.**
/// `JESSE_MODEL_GLM_MODEL=accounts/fireworks/models/glm-5p3` with `JESSE_MODEL_GLM_VERSION=5.3`
/// pins 5.3 back, effort scale included ([`glm_effort_scale`]); its deck is 5.4's. The id, alias,
/// harness, level, probe budget and transcription defaults did not move. **THE EVIDENCE, all of it
/// measured on 2027-01-02:**
/// * the slug `accounts/fireworks/models/glm-5p4` is in `GET /inference/v1/models`
///   (`supports_image_input` and `supports_tools` true, `context_length` 1,048,576);
/// * `/v1/messages` serves it: a plain turn answered, a turn defining one tool came back with
///   `stop_reason: tool_use` and a well-formed `tool_use` block (id `chatcmpl-tool-<hash>`), and
///   the turn returning that tool's result completed. One harness, `claude-code`, so no
///   Responses-surface entry;
/// * it sees images on that surface, which 5.3 did not: the colours and sides of a two-colour PNG
///   were right on five of five calls at 1024 px and five of five at 128 px. One 128 px answer
///   added that one half was "possibly very slightly wider", which it was not;
/// * effort: `high` and `max` declared, default `high` (see the table above [`effort_from_env`]);
/// * the deck is the pricing page's (see [`FW_GLM_5P4_IN_PER_M`]).
///
/// NO vision pairing by default, for the same reason as Kimi: it reads images itself, and an
/// unpaired entry hands the model the real image through the CLI's `Read` tool rather than a
/// helper's transcription of it.
fn glm_env_entry(default_interval_secs: u64, global_timeout_secs: Option<u64>) -> RegistryModel {
    let slug = env_string("JESSE_MODEL_GLM_MODEL");
    let effort = glm_effort_scale(slug.as_deref());
    let backend = resolve_model_backend(
        "glm",
        env_string("JESSE_MODEL_GLM_BASE_URL"),
        env_string("JESSE_MODEL_GLM_AUTH_TOKEN"),
        slug,
        Some(FIREWORKS_ANTHROPIC_BASE_URL),
        Some("accounts/fireworks/models/glm-5p4"),
    );
    let version = model_version_from_env("JESSE_MODEL_GLM", Some("5.4"));
    RegistryModel {
        family: Some("GLM".to_string()),
        effort: effort_from_env("JESSE_MODEL_GLM", "glm", effort),
        codex: CodexTuning::default(),
        id: "glm".to_string(),
        label: derive_model_label("GLM", version.as_deref(), None),
        version,
        aliases: vec!["glm-5.2".to_string()],
        kind: ModelKind::Hosted,
        wire: model_wire_from_env("JESSE_MODEL_GLM", "glm", ModelKind::Hosted),
        subagent_model: backend.as_ref().map(|(_, _, m)| m.clone()),
        configured: backend.is_some(),
        backend,
        // READ-WRITE unless `JESSE_MODEL_GLM_READ_ONLY` says otherwise — the same default
        // every model has. See [`DEFAULT_MODEL_LEVEL`].
        level: access_level(env_flag_true("JESSE_MODEL_GLM_READ_ONLY")),
        harness: CLAUDE_CODE_ID.to_string(),
        auth_scheme: None,
        quirks: DirectQuirks::default(),
        thinking: None,
        // GLM 5.4's published deck, the same as 5.3's. 5.2's cached rate differs (0.14).
        // Env-overridable like Kimi's, which GLM's deck was not before this entry moved.
        price: model_price_from_env(
            "JESSE_MODEL_GLM",
            PriceDeck {
                in_per_m: FW_GLM_5P4_IN_PER_M,
                cached_per_m: FW_GLM_5P4_CACHED_PER_M,
                cache_write_per_m: None,
                out_per_m: FW_GLM_5P4_OUT_PER_M,
            },
        ),
        health: HealthConfig {
            interval_secs: default_interval_secs,
            // GLM 5.4 thinks before it answers, and a `max_tokens: 1` probe does not bound
            // thinking time: ten probes on 2027-01-02 took 1.13 to 2.32 s, except one at
            // 8.06 s, which the 3 s default would have failed. A probe that times out keeps a
            // reachable model out of the picker entirely.
            timeout_secs: resolve_health_timeout(
                None,
                global_timeout_secs,
                REASONING_HEALTH_TIMEOUT_SECS,
            ),
            ..HealthConfig::default()
        },
        // Pair GLM with vision helpers via `JESSE_MODEL_GLM_VISION` (id[:role],…) and
        // `JESSE_MODEL_GLM_VISION_COMPLEMENTARY`. Unset → no helper: GLM 5.4 reads images itself.
        vision: parse_vision_partners(&env_string("JESSE_MODEL_GLM_VISION").unwrap_or_default()),
        vision_complementary: env_flag_true("JESSE_MODEL_GLM_VISION_COMPLEMENTARY"),
        transcription: transcription_from_env("JESSE_MODEL_GLM", Some(fireworks_transcription())),
        // A backend triple carries its own slug; nothing for the login to be told.
        login_model: None,
    }
}

/// The `kimi` env-triple entry, ARMED — Fireworks serves Moonshot's Kimi K3.1 Pro on the
/// Anthropic `/v1/messages` surface, so this mirrors [`glm_env_entry`]: the base_url and slug
/// default to the live Fireworks values and only `JESSE_MODEL_KIMI_AUTH_TOKEN` must be
/// exported to arm it. Absent that token the entry still ships UNCONFIGURED and a selection
/// attempt is rejected.
///
/// **K3.1 PRO SINCE BRIDGE 0.195.0; K3 BEFORE IT** (K3 was verified on this surface
/// 2026-07-27). K3.1 Pro is K3 with much more post-training and a 1M context. Only the slug,
/// the version and the deck moved: the id, harness, level, probe budget, vision and
/// transcription defaults are K3's, and `JESSE_MODEL_KIMI_MODEL=accounts/fireworks/models/kimi-k3`
/// with `JESSE_MODEL_KIMI_VERSION=K3` and the K3 deck in `JESSE_MODEL_KIMI_PRICE_*` pins K3
/// back without a code change. **THE EVIDENCE, all of it measured on 2026-11-05:**
/// * the slug `accounts/fireworks/models/kimi-k3p1-pro` is in `GET /inference/v1/models`
///   (`supports_image_input` and `supports_tools` true, `context_length` 1,048,576). That
///   listing also says `supports_chat: false` for it, and the surface answers it anyway; the
///   model record reads `supportsServerless: true`. No K3.1 Fast or Highspeed variant is listed;
/// * `/v1/messages` serves it: a plain turn answered; a turn defining one tool came back with
///   `stop_reason: tool_use` and a well-formed `tool_use` block; a resumed second turn called
///   the tool again with a DISTINCT id (`call_<24 hex>` both times), so no cross-turn
///   collision of the kind K3 once had (below);
/// * it sees images on that surface: a two-colour PNG was described as red on the left and
///   blue on the right on three calls of three (one also invented a thin black edge strip);
/// * effort now moves output, unlike K3's, and is still not declared — see the table above
///   [`effort_from_env`];
/// * ten `max_tokens: 1` probes answered in 0.85–1.26 s, well inside
///   [`REASONING_HEALTH_TIMEOUT_SECS`];
/// * the deck is the pricing page's (see [`FW_KIMI_K3P1_PRO_IN_PER_M`]).
///
/// **THE ONLY KIMI ENTRY.** K3 used to be registered twice — this one, and `kimi-codex` on the
/// Codex harness over Fireworks' Responses API, which that entry's doc block called the
/// RECOMMENDED path for K3. That recommendation predates the policy this registry now follows
/// (one model, one harness, and the Anthropic surface wherever the provider serves the model
/// on `/v1/messages`) and is reversed by it. The reason it was ever the recommendation — K3's
/// tool loop failing on this surface through a cross-turn tool-id collision — was fixed on
/// Fireworks' side (2026-08-04) and re-measured on 2026-09-10: a resumed two-turn `Read` loop
/// minted `Read_0` then `Read_1` and both results paired. `kimi-codex` and `kimi-k3-codex`
/// are this entry's aliases now, so a selection persisted under either lands here.
///
/// NO vision pairing by default, and that is deliberate rather than an omission: K3 is
/// natively multimodal, so an UNPAIRED entry sends attachments down the scratch-file +
/// Read-tool path where the CLI child hands K3 the actual image. Pairing it with a helper
/// would instead transcribe the image to text and hide the pixels from a model that can
/// see them (see [`crate::vision`]). `JESSE_MODEL_KIMI_VISION` remains available for an
/// operator who wants a helper anyway.
/// The `kimi` entry's model slug when `JESSE_MODEL_KIMI_MODEL` names none.
pub const KIMI_DEFAULT_MODEL: &str = "accounts/fireworks/models/kimi-k3p1-pro";
/// The variable that names the `kimi` entry's model slug.
pub const KIMI_MODEL_ENV: &str = "JESSE_MODEL_KIMI_MODEL";

fn kimi_env_entry(default_interval_secs: u64, global_timeout_secs: Option<u64>) -> RegistryModel {
    let backend = resolve_model_backend(
        "kimi",
        env_string("JESSE_MODEL_KIMI_BASE_URL"),
        env_string("JESSE_MODEL_KIMI_AUTH_TOKEN"),
        env_string(KIMI_MODEL_ENV),
        Some(FIREWORKS_ANTHROPIC_BASE_URL),
        Some(KIMI_DEFAULT_MODEL),
    );
    let version = model_version_from_env("JESSE_MODEL_KIMI", Some("K3.1 Pro"));
    RegistryModel {
        family: Some("Kimi".to_string()),
        effort: effort_from_env("JESSE_MODEL_KIMI", "kimi", None),
        codex: CodexTuning::default(),
        id: "kimi".to_string(),
        // No surface note any more: the note existed to tell two Kimi entries apart, and there
        // is one. A note on a label with nothing to be distinguished from is noise.
        label: derive_model_label("Kimi", version.as_deref(), None),
        version,
        // `kimi-k3` from the family rename; `kimi-codex` / `kimi-k3-codex` from the retired
        // Codex-surface twin, so a device that had selected THAT entry is not dropped back
        // onto the ambient default when it disappears. All three now land on K3.1 Pro.
        aliases: vec![
            "kimi-k3".to_string(),
            "kimi-codex".to_string(),
            "kimi-k3-codex".to_string(),
        ],
        kind: ModelKind::Hosted,
        wire: model_wire_from_env("JESSE_MODEL_KIMI", "kimi", ModelKind::Hosted),
        subagent_model: backend.as_ref().map(|(_, _, m)| m.clone()),
        configured: backend.is_some(),
        backend,
        // READ-WRITE unless `JESSE_MODEL_KIMI_READ_ONLY` says otherwise — the same default
        // every model has. See [`DEFAULT_MODEL_LEVEL`].
        level: access_level(env_flag_true("JESSE_MODEL_KIMI_READ_ONLY")),
        harness: CLAUDE_CODE_ID.to_string(),
        auth_scheme: None,
        quirks: DirectQuirks::default(),
        thinking: None,
        // Fireworks' published K3.1 Pro deck (2.00 / 0.20 / 10.00), still overridable from
        // env via `JESSE_MODEL_KIMI_PRICE_{IN,CACHED,OUT}` if Fireworks reprices.
        price: model_price_from_env(
            "JESSE_MODEL_KIMI",
            PriceDeck {
                in_per_m: FW_KIMI_K3P1_PRO_IN_PER_M,
                cached_per_m: FW_KIMI_K3P1_PRO_CACHED_PER_M,
                cache_write_per_m: None,
                out_per_m: FW_KIMI_K3P1_PRO_OUT_PER_M,
            },
        ),
        health: HealthConfig {
            interval_secs: default_interval_secs,
            // Kimi THINKS before it answers, so the `max_tokens: 1` probe has no bound on its
            // wall clock: K3 ran 3–7 s, which the 3 s default would mark unhealthy — i.e. keep
            // a perfectly reachable model out of the picker entirely. K3.1 Pro answered ten
            // probes in 0.85–1.26 s (2026-11-05), but it still reasons, so it keeps the
            // budget. See [`REASONING_HEALTH_TIMEOUT_SECS`].
            timeout_secs: resolve_health_timeout(
                None,
                global_timeout_secs,
                REASONING_HEALTH_TIMEOUT_SECS,
            ),
            ..HealthConfig::default()
        },
        vision: parse_vision_partners(&env_string("JESSE_MODEL_KIMI_VISION").unwrap_or_default()),
        vision_complementary: env_flag_true("JESSE_MODEL_KIMI_VISION_COMPLEMENTARY"),
        transcription: transcription_from_env("JESSE_MODEL_KIMI", Some(fireworks_transcription())),
        // A backend triple carries its own slug; nothing for the login to be told.
        login_model: None,
    }
}

/// The `muse` env-triple entry: Meta's Muse Spark Open (816B total / 42B active MoE, text and
/// image in, ~1M context) on Fireworks' Anthropic surface, shaped exactly like
/// [`kimi_env_entry`] — base_url and slug default to the live Fireworks values and only
/// `JESSE_MODEL_MUSE_AUTH_TOKEN` must be exported to arm it. Absent that token the entry still
/// ships UNCONFIGURED and is hidden from the picker.
///
/// **THE EVIDENCE, all of it measured on 2026-10-15:**
/// * the slug `accounts/fireworks/models/muse-spark-open` is in `GET /inference/v1/models`
///   (`supports_image_input` and `supports_tools` true, `context_length` 1,048,576);
/// * `/v1/messages` serves it: a plain turn answered, and a turn defining one tool came back
///   with `stop_reason: tool_use` and a well-formed `tool_use` block (id `chatcmpl-tool-<hash>`,
///   the GLM id shape, so no cross-turn collision of the kind Kimi once had). One harness,
///   `claude-code`, so no Responses-surface entry;
/// * it sees images on that surface: a two-colour PNG was described correctly on eight of ten
///   calls. The two misses were the first image call on each of `/v1/messages` and chat
///   completions, back to back, where the image was dropped (no image tokens billed) and the
///   model said it could not see one; every call after them saw it;
/// * effort: `low`, `medium`, `high` declared, default `high` — see the table above
///   [`effort_from_env`] for the counts and why `xhigh` and `max` are not;
/// * the deck is the model page's (see [`FW_MUSE_SPARK_OPEN_IN_PER_M`]).
///
/// **NO VERSION, AND THAT IS THE MODEL'S NAME RATHER THAN A GAP.** Meta's Hugging Face card
/// (`meta-models/Muse-Spark-Open-816B-A42B`) names it "Muse Spark Open" — its license block
/// reads `version: Muse Spark Open` — and describes it as the open-weights version with extra
/// safety post-training, which is not the same model as the hosted Muse Spark 1.2. Labelling it
/// "1.2" would name a model this slug does not run. `JESSE_MODEL_MUSE_VERSION` adds one when
/// Meta publishes one.
///
/// NO vision pairing by default, for Kimi's reason: the model reads images itself, so an
/// UNPAIRED entry sends attachments down the scratch-file + Read-tool path where the CLI child
/// hands it the actual image (see [`crate::vision`]). `JESSE_MODEL_MUSE_VISION` remains
/// available for an operator who wants a helper anyway.
fn muse_env_entry(default_interval_secs: u64, global_timeout_secs: Option<u64>) -> RegistryModel {
    let backend = resolve_model_backend(
        "muse",
        env_string("JESSE_MODEL_MUSE_BASE_URL"),
        env_string("JESSE_MODEL_MUSE_AUTH_TOKEN"),
        env_string("JESSE_MODEL_MUSE_MODEL"),
        Some(FIREWORKS_ANTHROPIC_BASE_URL),
        Some("accounts/fireworks/models/muse-spark-open"),
    );
    let version = model_version_from_env("JESSE_MODEL_MUSE", None);
    RegistryModel {
        family: Some("Muse Spark Open".to_string()),
        effort: effort_from_env(
            "JESSE_MODEL_MUSE",
            "muse",
            Some(EffortScale::scale(&["low", "medium", "high"], "high")),
        ),
        codex: CodexTuning::default(),
        id: "muse".to_string(),
        label: derive_model_label("Muse Spark Open", version.as_deref(), None),
        version,
        // A new family: no id it used to be called.
        aliases: Vec::new(),
        kind: ModelKind::Hosted,
        wire: model_wire_from_env("JESSE_MODEL_MUSE", "muse", ModelKind::Hosted),
        subagent_model: backend.as_ref().map(|(_, _, m)| m.clone()),
        configured: backend.is_some(),
        backend,
        // READ-WRITE unless `JESSE_MODEL_MUSE_READ_ONLY` says otherwise — the same default
        // every model has. See [`DEFAULT_MODEL_LEVEL`].
        level: access_level(env_flag_true("JESSE_MODEL_MUSE_READ_ONLY")),
        harness: CLAUDE_CODE_ID.to_string(),
        auth_scheme: None,
        quirks: DirectQuirks::default(),
        thinking: None,
        // The model page's deck (1.25 / 0.15 / 4.25), overridable from env via
        // `JESSE_MODEL_MUSE_PRICE_{IN,CACHED,OUT}` if Fireworks reprices.
        price: model_price_from_env(
            "JESSE_MODEL_MUSE",
            PriceDeck {
                in_per_m: FW_MUSE_SPARK_OPEN_IN_PER_M,
                cached_per_m: FW_MUSE_SPARK_OPEN_CACHED_PER_M,
                cache_write_per_m: None,
                out_per_m: FW_MUSE_SPARK_OPEN_OUT_PER_M,
            },
        ),
        health: HealthConfig {
            interval_secs: default_interval_secs,
            // It thinks before it answers — a thinking block came back on every live call, and
            // the CLI turns adaptive thinking on for it — so the 3 s default would be a coin
            // toss. See [`REASONING_HEALTH_TIMEOUT_SECS`].
            timeout_secs: resolve_health_timeout(
                None,
                global_timeout_secs,
                REASONING_HEALTH_TIMEOUT_SECS,
            ),
            ..HealthConfig::default()
        },
        vision: parse_vision_partners(&env_string("JESSE_MODEL_MUSE_VISION").unwrap_or_default()),
        vision_complementary: env_flag_true("JESSE_MODEL_MUSE_VISION_COMPLEMENTARY"),
        transcription: transcription_from_env("JESSE_MODEL_MUSE", Some(fireworks_transcription())),
        // A backend triple carries its own slug; nothing for the login to be told.
        login_model: None,
    }
}

/// The `minimax` entry's id.
const MINIMAX_ID: &str = "minimax";
/// Whose Fireworks key `minimax` borrows when it has none of its own, first configured wins.
const MINIMAX_KEY_LENDERS: [&str; 4] = ["kimi", "glm", "qwen", "muse"];

/// `minimax`'s backend triple for `token`, base URL and slug defaulting to the live values.
fn minimax_backend(
    env_base: Option<String>,
    token: Option<String>,
) -> Option<(String, String, String)> {
    resolve_model_backend(
        MINIMAX_ID,
        env_base,
        token,
        env_string("JESSE_MODEL_MINIMAX_MODEL"),
        Some(FIREWORKS_ANTHROPIC_BASE_URL),
        Some("accounts/fireworks/models/minimax-m4"),
    )
}

/// The `minimax` env-triple entry: MiniMax M4 (2.74T total / 66B active MoE, text and image in,
/// ~1M context) on Fireworks' Anthropic surface, shaped like [`muse_env_entry`] with one
/// difference: **IT NEEDS NO KEY OF ITS OWN.** `JESSE_MODEL_MINIMAX_AUTH_TOKEN` wins when set;
/// without it this returns an unconfigured entry, and [`ModelRegistry::from_env`] then lends it
/// the key of the first configured Fireworks entry, in the order Kimi, GLM, Qwen, Muse, and
/// only between two base URLs on the Fireworks API host
/// ([`ModelRegistry::lend_fireworks_key_to_minimax`]). With no Fireworks key at all it stays
/// unconfigured and hidden from the picker.
///
/// **THE EVIDENCE, all of it measured on 2026-12-23:**
/// * the slug `accounts/fireworks/models/minimax-m4` is in `GET /inference/v1/models`
///   (`supports_image_input` and `supports_tools` true, `context_length` 1,048,576);
/// * `/v1/messages` serves it: a plain turn answered, a turn defining one tool came back with
///   `stop_reason: tool_use` and a well-formed `tool_use` block (id `chatcmpl-tool-<hash>`, the
///   GLM id shape), and the turn returning that tool's result completed. One harness,
///   `claude-code`, so no Responses-surface entry;
/// * it sees images on that surface: the colours and sides of a two-colour PNG were right on
///   fifteen of fifteen calls. At 128 px it saw a blend at the hard edge on four of ten; at
///   1024 px it described the edge correctly on five of five;
/// * effort: `low`, `high`, `max` declared, default `high` (see the table above
///   [`effort_from_env`]);
/// * the deck is the pricing page's (see [`FW_MINIMAX_M4_IN_PER_M`]).
///
/// NO vision pairing by default, for Kimi's reason: the model reads images itself, so an
/// UNPAIRED entry sends attachments down the scratch-file + Read-tool path where the CLI child
/// hands it the actual image (see [`crate::vision`]). `JESSE_MODEL_MINIMAX_VISION` remains
/// available for an operator who wants a helper anyway.
fn minimax_env_entry(
    default_interval_secs: u64,
    global_timeout_secs: Option<u64>,
) -> RegistryModel {
    // Resolved only with its own token. Without one the lending step resolves it, and warns
    // about a partial config there, once it is known that no key can be borrowed either.
    let backend = env_string("JESSE_MODEL_MINIMAX_AUTH_TOKEN")
        .and_then(|t| minimax_backend(env_string("JESSE_MODEL_MINIMAX_BASE_URL"), Some(t)));
    let version = model_version_from_env("JESSE_MODEL_MINIMAX", Some("M4"));
    RegistryModel {
        family: Some("MiniMax".to_string()),
        effort: effort_from_env(
            "JESSE_MODEL_MINIMAX",
            MINIMAX_ID,
            Some(EffortScale::scale(&["low", "high", "max"], "high")),
        ),
        codex: CodexTuning::default(),
        id: MINIMAX_ID.to_string(),
        label: derive_model_label("MiniMax", version.as_deref(), None),
        version,
        // A new family: no id it used to be called.
        aliases: Vec::new(),
        kind: ModelKind::Hosted,
        wire: model_wire_from_env("JESSE_MODEL_MINIMAX", MINIMAX_ID, ModelKind::Hosted),
        subagent_model: backend.as_ref().map(|(_, _, m)| m.clone()),
        configured: backend.is_some(),
        backend,
        // READ-WRITE unless `JESSE_MODEL_MINIMAX_READ_ONLY` says otherwise, the same default
        // every model has. See [`DEFAULT_MODEL_LEVEL`].
        level: access_level(env_flag_true("JESSE_MODEL_MINIMAX_READ_ONLY")),
        harness: CLAUDE_CODE_ID.to_string(),
        auth_scheme: None,
        quirks: DirectQuirks::default(),
        thinking: None,
        // The pricing page's deck (0.80 / 0.05 / 3.10), overridable from env via
        // `JESSE_MODEL_MINIMAX_PRICE_{IN,CACHED,OUT}` if Fireworks reprices.
        price: model_price_from_env(
            "JESSE_MODEL_MINIMAX",
            PriceDeck {
                in_per_m: FW_MINIMAX_M4_IN_PER_M,
                cached_per_m: FW_MINIMAX_M4_CACHED_PER_M,
                cache_write_per_m: None,
                out_per_m: FW_MINIMAX_M4_OUT_PER_M,
            },
        ),
        health: HealthConfig {
            interval_secs: default_interval_secs,
            // It thinks before it answers, so it gets Kimi's budget rather than the 3 s
            // default. See [`REASONING_HEALTH_TIMEOUT_SECS`].
            timeout_secs: resolve_health_timeout(
                None,
                global_timeout_secs,
                REASONING_HEALTH_TIMEOUT_SECS,
            ),
            ..HealthConfig::default()
        },
        vision: parse_vision_partners(
            &env_string("JESSE_MODEL_MINIMAX_VISION").unwrap_or_default(),
        ),
        vision_complementary: env_flag_true("JESSE_MODEL_MINIMAX_VISION_COMPLEMENTARY"),
        // With its own key only: a borrowed one never goes to the audio host.
        transcription: transcription_from_env(
            "JESSE_MODEL_MINIMAX",
            Some(fireworks_transcription()),
        ),
        // A backend triple carries its own slug; nothing for the login to be told.
        login_model: None,
    }
}

/// The slug the `qwen` entry ran before bridge 0.269.0, and the one its old effort scale was
/// measured on.
const QWEN_3P8_MAX_MODEL: &str = "accounts/fireworks/models/qwen3p8-max";

/// The built-in effort scale for the `qwen` entry, chosen by slug as [`opus_effort_scale`] is.
/// Qwen 4 Max declares none, because no level measurably differed on it (see the table above
/// [`effort_from_env`]). An entry pinned back to 3.8 Max keeps the scale measured on 3.8.
fn qwen_effort_scale(slug: Option<&str>) -> Option<EffortScale> {
    (slug == Some(QWEN_3P8_MAX_MODEL)).then(|| EffortScale::scale(&["low", "high", "max"], "high"))
}

/// The `qwen` env-triple entry: Qwen 4 Max (2.69T total, MoE, text and image in, ~1M context)
/// on Fireworks' Anthropic surface, shaped exactly like [`glm_env_entry`]: base_url and slug
/// default to the live Fireworks values and only `JESSE_MODEL_QWEN_AUTH_TOKEN` must be exported
/// to arm it, which is the same `JESSE_MODEL_<ID>_AUTH_TOKEN` spelling GLM and Kimi are armed by.
///
/// **4 MAX SINCE BRIDGE 0.269.0; 3.8 MAX BEFORE IT.** Fireworks retires 3.8 Max from serverless
/// on 2027-01-19. Until then `JESSE_MODEL_QWEN_MODEL=accounts/fireworks/models/qwen3p8-max` with
/// `JESSE_MODEL_QWEN_VERSION="3.8 Max"` and 3.8's deck in `JESSE_MODEL_QWEN_PRICE_*` (2.00 /
/// 0.25 / 6.00) pins it back without a code change, effort scale included
/// ([`qwen_effort_scale`]). The id, harness, level, probe budget, vision and transcription
/// defaults did not move. **THE EVIDENCE, all of it measured on 2026-12-23:**
/// * the slug `accounts/fireworks/models/qwen4-max` is in `GET /inference/v1/models`
///   (`supports_image_input` and `supports_tools` true, `context_length` 1,048,576). That
///   listing also says `supports_chat: false` for it, and the surface answers it anyway; the
///   model record reads `supportsServerless: true`;
/// * `/v1/messages` serves it: a plain turn answered, a turn defining one tool came back with
///   `stop_reason: tool_use` and a well-formed `tool_use` block (id `chatcmpl-tool-<hash>`, the
///   GLM id shape), and the turn returning that tool's result completed. One harness,
///   `claude-code`, so no Responses-surface entry;
/// * it sees images on that surface: a two-colour PNG was described correctly, with no invented
///   detail, on five of five calls at 1024 px and five of five at 128 px;
/// * effort is accepted, but no level stood clear of the default, so none is declared (see the
///   table above [`effort_from_env`]);
/// * ten `max_tokens: 1` probes answered in 1.02 to 2.14 s. It returned a thinking block before
///   its answer, so it keeps [`REASONING_HEALTH_TIMEOUT_SECS`];
/// * the deck is the pricing page's (see [`FW_QWEN4_MAX_IN_PER_M`]).
///
/// NO vision pairing by default, for the same reason as Kimi: it reads images itself, and an
/// unpaired entry hands the model the real image through the CLI's `Read` tool rather than a
/// helper's transcription of it.
fn qwen_env_entry(default_interval_secs: u64, global_timeout_secs: Option<u64>) -> RegistryModel {
    let slug = env_string("JESSE_MODEL_QWEN_MODEL");
    let effort = qwen_effort_scale(slug.as_deref());
    let backend = resolve_model_backend(
        "qwen",
        env_string("JESSE_MODEL_QWEN_BASE_URL"),
        env_string("JESSE_MODEL_QWEN_AUTH_TOKEN"),
        slug,
        Some(FIREWORKS_ANTHROPIC_BASE_URL),
        Some("accounts/fireworks/models/qwen4-max"),
    );
    // "4 Max" rather than "4": the tier has to move with the slug. As the version it does
    // (`JESSE_MODEL_QWEN_VERSION` changes both halves at once), where a hard-coded label note
    // would go on saying "Max" after a repoint at a smaller size.
    let version = model_version_from_env("JESSE_MODEL_QWEN", Some("4 Max"));
    RegistryModel {
        family: Some("Qwen".to_string()),
        effort: effort_from_env("JESSE_MODEL_QWEN", "qwen", effort),
        codex: CodexTuning::default(),
        id: "qwen".to_string(),
        label: derive_model_label("Qwen", version.as_deref(), None),
        version,
        // A new family: no id it used to be called.
        aliases: Vec::new(),
        kind: ModelKind::Hosted,
        wire: model_wire_from_env("JESSE_MODEL_QWEN", "qwen", ModelKind::Hosted),
        subagent_model: backend.as_ref().map(|(_, _, m)| m.clone()),
        configured: backend.is_some(),
        backend,
        // READ-WRITE unless `JESSE_MODEL_QWEN_READ_ONLY` says otherwise — the same default
        // every model has. See [`DEFAULT_MODEL_LEVEL`].
        level: access_level(env_flag_true("JESSE_MODEL_QWEN_READ_ONLY")),
        harness: CLAUDE_CODE_ID.to_string(),
        auth_scheme: None,
        quirks: DirectQuirks::default(),
        thinking: None,
        price: model_price_from_env(
            "JESSE_MODEL_QWEN",
            PriceDeck {
                in_per_m: FW_QWEN4_MAX_IN_PER_M,
                cached_per_m: FW_QWEN4_MAX_CACHED_PER_M,
                cache_write_per_m: None,
                out_per_m: FW_QWEN4_MAX_OUT_PER_M,
            },
        ),
        health: HealthConfig {
            interval_secs: default_interval_secs,
            // It thinks before it answers (a thinking block came back on the live calls), so
            // the 3 s default is a coin toss on a busy day. See [`REASONING_HEALTH_TIMEOUT_SECS`].
            timeout_secs: resolve_health_timeout(
                None,
                global_timeout_secs,
                REASONING_HEALTH_TIMEOUT_SECS,
            ),
            ..HealthConfig::default()
        },
        vision: parse_vision_partners(&env_string("JESSE_MODEL_QWEN_VISION").unwrap_or_default()),
        vision_complementary: env_flag_true("JESSE_MODEL_QWEN_VISION_COMPLEMENTARY"),
        transcription: transcription_from_env("JESSE_MODEL_QWEN", Some(fireworks_transcription())),
        // A backend triple carries its own slug; nothing for the login to be told.
        login_model: None,
    }
}

/// The root every built-in Gemini entry defaults its `base_url` to: Google's
/// OpenAI-COMPATIBLE surface, to which the chat adapter appends `/chat/completions`.
///
/// **NOT `…/v1beta` AND NOT THE NATIVE SURFACE.** Google serves two different APIs from this
/// host: the native one (`/v1beta/models/<slug>:generateContent`, its own request shape) and
/// this OpenAI-shaped one. Only the second is a wire this crate speaks. Confirmed live on
/// 2026-09-16: `GET <root>/models` returned 200 and listed all three slugs below.
const GEMINI_OPENAI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/openai";

/// The shared body of the three Gemini entries.
///
/// ONE CONSTRUCTOR RATHER THAN THREE COPIES, unlike the Fireworks families above, because
/// every field that makes a Gemini entry a Gemini entry is identical across the three: the
/// same host, the same wire, the same harness, the same three measured quirks, the same probe
/// budget. Only the id, version, slug and deck differ, and those are the four arguments. Three
/// spelled-out copies would mean three places for a measured quirk to drift apart in, and the
/// quirks are the part a reader most needs to trust.
///
/// **THE MEASURED QUIRKS, all three probed live against this endpoint on 2026-09-16 rather
/// than read off Google's documentation** — which matters, because the documentation does not
/// state two of them and the compatibility layer silently discards parameters it does not
/// implement, so a 200 proves nothing on its own:
///
/// * `reasoning_effort_supported: true` — HONORED. Varying `reasoning_effort` from `low` to
///   `high` moved the thinking-token count decisively on every model (Flash 0 → 836), which a
///   discarded parameter cannot do. This one is a real override: the agent layer defaults it
///   ON only for `api.openai.com` and OFF for every other host, this host included.
/// * `strict_tools: false` — SILENTLY DISCARDED. A tool schema that is INVALID under OpenAI's
///   strict rules (an optional property, no `additionalProperties: false`) was accepted with
///   200 on all three models, where a host enforcing `strict` must reject it. Pinned rather
///   than left to the host default it happens to match, because the fact is measured and the
///   default is a guess that could change.
/// * `multiple_system_messages: false` — and this one would CORRUPT A TURN if set wrong. Two
///   system messages were sent carrying separate facts; all three models reported the second
///   and explicitly denied having been given the first. Several leading system messages do not
///   merge on this host, they overwrite, so turning this on would silently discard the
///   persona and keep only the last block.
///
/// `thinking: None`, which on this host means THE MODEL'S OWN DEFAULT LEVEL and not "no
/// thinking". `None` here resolves through `thinking_for` to [`Thinking::Off`], and the chat
/// adapter maps that to *sending no `reasoning_effort` field at all* — whereupon Gemini
/// applies its own per-model default. That is the honest setting for this family: the defaults
/// are tuned per tier (measured: Pro thinks hard unprompted, Flash-Lite barely at all), and
/// Gemini 3 Pro CANNOT have thinking disabled, so there is no setting here that would mean
/// what the neutral enum's name says.
///
/// NO vision pairing by default, for the reason the Kimi entry gives: all three models take
/// image input natively (verified live — each correctly named the colour of a generated PNG,
/// billed through `prompt_tokens`), and the `direct` harness already hands them the real image
/// as an image block. Pairing a helper would transcribe the picture to text and hide the pixels
/// from a model that can see them. `JESSE_MODEL_GEMINI_<X>_VISION` remains available anyway.
fn gemini_env_entry(
    id: &str,
    prefix: &str,
    family_version: &str,
    default_slug: &str,
    deck: PriceDeck,
    default_interval_secs: u64,
    global_timeout_secs: Option<u64>,
) -> RegistryModel {
    let backend = resolve_model_backend(
        id,
        env_string(&format!("{prefix}_BASE_URL")),
        env_string(&format!("{prefix}_AUTH_TOKEN")),
        env_string(&format!("{prefix}_MODEL")),
        Some(GEMINI_OPENAI_BASE_URL),
        Some(default_slug),
    );
    let version = model_version_from_env(prefix, Some(family_version));
    // Read once and used twice: the probe path has to follow the wire, or an operator who
    // moves this model onto another surface with `<prefix>_WIRE` keeps probing the old one.
    let wire = model_wire_from_env_defaulting(prefix, id, Wire::Chat);
    let transcription = transcription_from_env(
        prefix,
        backend
            .as_ref()
            .map(|(_, _, slug)| gemini_transcription(slug)),
    );
    RegistryModel {
        family: Some("Gemini".to_string()),
        // NO EFFORT SCALE, unlike the Fireworks families. `direct` has no per-turn effort
        // path at all, and `validate_model_config` refuses a direct model that declares one
        // — this is a startup error, not a no-op. Per-model thinking is the `thinking` key.
        effort: None,
        codex: CodexTuning::default(),
        id: id.to_string(),
        label: derive_model_label("Gemini", version.as_deref(), None),
        version,
        // A new family: no id it used to be called.
        aliases: Vec::new(),
        kind: ModelKind::Hosted,
        wire,
        subagent_model: backend.as_ref().map(|(_, _, m)| m.clone()),
        configured: backend.is_some(),
        backend,
        // READ-WRITE unless `<prefix>_READ_ONLY` says otherwise — the same default every
        // model has. See [`DEFAULT_MODEL_LEVEL`].
        level: access_level(env_flag_true(&format!("{prefix}_READ_ONLY"))),
        // ONE HARNESS, `direct`, AND IT IS THE ONLY ONE THAT CAN DRIVE THIS FAMILY. Google
        // serves neither an Anthropic Messages surface nor an OpenAI Responses surface, so
        // `claude-code` and `codex` have no endpoint here to talk to; reaching Gemini from
        // either would need a translating gateway, which this change does not build.
        harness: DIRECT_ID.to_string(),
        // Pinned rather than inferred. Verified live: this endpoint authenticates a Gemini
        // API key as an HTTP bearer token.
        auth_scheme: Some(DirectAuthScheme::Bearer),
        quirks: DirectQuirks {
            reasoning_effort_supported: Some(true),
            multiple_system_messages: Some(false),
            strict_tools: Some(false),
        },
        thinking: None,
        price: model_price_from_env(prefix, deck),
        health: HealthConfig {
            interval_secs: default_interval_secs,
            // Every model in this family thinks before answering and Pro cannot be told not
            // to, so even the `max_tokens: 1` probe costs real wall clock: measured at
            // 0.6–2.7 s on 2026-09-16, against a 3 s default. A probe that times out keeps a
            // reachable model out of the picker entirely. See [`REASONING_HEALTH_TIMEOUT_SECS`].
            timeout_secs: resolve_health_timeout(
                None,
                global_timeout_secs,
                REASONING_HEALTH_TIMEOUT_SECS,
            ),
            // NOT `..HealthConfig::default()`, which hardcodes the Anthropic `/v1/messages`
            // path. Posting that at this root is a 404, `unknown-model`, and a model that is
            // armed and correct and permanently unselectable.
            path: default_health_path(wire).to_string(),
        },
        vision: parse_vision_partners(&env_string(&format!("{prefix}_VISION")).unwrap_or_default()),
        vision_complementary: env_flag_true(&format!("{prefix}_VISION_COMPLEMENTARY")),
        transcription,
        // A backend triple carries its own slug; nothing for the login to be told.
        login_model: None,
    }
}

/// `gemini-pro` — Gemini 3.1 Pro, the judgment tier. Armed by
/// `JESSE_MODEL_GEMINI_PRO_AUTH_TOKEN` alone; base URL and slug default.
///
/// **A PREVIEW MODEL, AND THERE IS NO STABLE ONE TO PREFER.** No Gemini 3.x Pro has ever
/// reached GA (Google's changelog records GA promotions for Flash, Flash-Lite, Live,
/// Transcribe, Omni Flash and Lyria, and none for Pro); the newest STABLE Pro is
/// `gemini-2.5-pro` from June 2025. So this is not a preview chosen over a stable
/// alternative — it is the only current Pro. Google withdrew its predecessor
/// `gemini-3-pro-preview` on 2026-03-09, roughly four months after release, which is the
/// notice to plan for. Repointing is `JESSE_MODEL_GEMINI_PRO_MODEL` plus `_VERSION`.
fn gemini_pro_env_entry(
    default_interval_secs: u64,
    global_timeout_secs: Option<u64>,
) -> RegistryModel {
    gemini_env_entry(
        "gemini-pro",
        "JESSE_MODEL_GEMINI_PRO",
        "3.1 Pro",
        "gemini-3.1-pro-preview",
        PriceDeck {
            in_per_m: GEMINI_3P1_PRO_IN_PER_M,
            cached_per_m: GEMINI_3P1_PRO_CACHED_PER_M,
            cache_write_per_m: None,
            out_per_m: GEMINI_3P1_PRO_OUT_PER_M,
        },
        default_interval_secs,
        global_timeout_secs,
    )
}

/// `gemini-flash` — Gemini 4 Hydrogen, GA (stable) since 2026-11-12 and the everyday tier of
/// this family. Armed by `JESSE_MODEL_GEMINI_FLASH_AUTH_TOKEN` alone.
///
/// **THE ID STAYS `gemini-flash` WHILE THE NAME LEAVES "FLASH" BEHIND**, because the id names
/// the tier and Google names Hydrogen as this tier's successor: its "What's new in Gemini 4
/// Hydrogen" page calls it the "Recommended upgrade from Gemini 3.8 Flash", and the models page
/// now lists 3.8 Flash as "Our previous-generation Flash model". A selection persisted as
/// `gemini-flash` keeps resolving, and the picker reads "Gemini 4 Hydrogen".
///
/// **MEASURED ON THIS SURFACE ON 2026-11-17, not read off the migration page**, which does not
/// mention the OpenAI-compatible endpoint at all:
/// * the three quirks [`gemini_env_entry`] pins hold unchanged — `reasoning_effort` moved
///   thinking tokens (`low` 1,809–1,990, `high` 2,510–2,930, two samples each), a schema
///   invalid under strict rules was accepted with `strict: true`, and of two system messages
///   only the second survived (both samples answered the first's fact with NONE);
/// * the page's breaking changes do not reach this wire: the chat adapter sends no
///   `temperature`, `top_p` or `top_k`, never sends `minimal` (which Hydrogen rejects), uses no
///   explicit caching, and echoes the `thought_signature` Hydrogen returns on a tool call;
/// * a turn naming no effort runs at the model's own default (`high` on this model, against
///   3.8 Flash's `medium`) and fit the per-call `max_completion_tokens` of 8,192 with room to
///   spare: about 2,400 thinking tokens on a hard counting prompt;
/// * images and `input_audio` both work, so the entry's transcription capability (its own
///   slug on [`gemini_transcription`]) carries over; the `max_tokens: 1` probe answered in
///   2.3–3.5 s, inside [`REASONING_HEALTH_TIMEOUT_SECS`].
///
/// Its deck is one flat rate with no expiry, double 3.8 Flash's introductory input and output
/// rates — see [`GEMINI_4_HYDROGEN_IN_PER_M`], which also gives the env lines that pin a
/// deploy back to 3.8 Flash.
fn gemini_flash_env_entry(
    default_interval_secs: u64,
    global_timeout_secs: Option<u64>,
) -> RegistryModel {
    gemini_env_entry(
        "gemini-flash",
        "JESSE_MODEL_GEMINI_FLASH",
        "4 Hydrogen",
        "gemini-4-hydrogen",
        PriceDeck {
            in_per_m: GEMINI_4_HYDROGEN_IN_PER_M,
            cached_per_m: GEMINI_4_HYDROGEN_CACHED_PER_M,
            cache_write_per_m: None,
            out_per_m: GEMINI_4_HYDROGEN_OUT_PER_M,
        },
        default_interval_secs,
        global_timeout_secs,
    )
}

/// `gemini-flash-lite` — Gemini 3.5 Flash-Lite, GA since 2026-07-21 and the cheapest tier
/// here, for routing. Armed by `JESSE_MODEL_GEMINI_FLASH_LITE_AUTH_TOKEN` alone.
///
/// Measured as the one model in the family that often does not think at all: its native
/// `usageMetadata` reported no `thoughtsTokenCount` key whatever on an unprompted turn, and
/// its probe answered in 0.6 s. It still gets the family's reasoning probe budget, because
/// `reasoning_effort: high` made it think harder than either sibling (998 tokens).
fn gemini_flash_lite_env_entry(
    default_interval_secs: u64,
    global_timeout_secs: Option<u64>,
) -> RegistryModel {
    gemini_env_entry(
        "gemini-flash-lite",
        "JESSE_MODEL_GEMINI_FLASH_LITE",
        "3.5 Flash-Lite",
        "gemini-3.5-flash-lite",
        PriceDeck {
            in_per_m: GEMINI_3P5_FLASH_LITE_IN_PER_M,
            cached_per_m: GEMINI_3P5_FLASH_LITE_CACHED_PER_M,
            cache_write_per_m: None,
            out_per_m: GEMINI_3P5_FLASH_LITE_OUT_PER_M,
        },
        default_interval_secs,
        global_timeout_secs,
    )
}

/// The per-model variables the retired Codex-surface Kimi entry (`kimi-codex`) read. Nothing
/// reads them now; they are listed only so a leftover one can be named at startup.
const RETIRED_KIMI_CODEX_ENV: [&str; 7] = [
    "JESSE_MODEL_KIMI_CODEX_BASE_URL",
    "JESSE_MODEL_KIMI_CODEX_AUTH_TOKEN",
    "JESSE_MODEL_KIMI_CODEX_MODEL",
    "JESSE_MODEL_KIMI_CODEX_VERSION",
    "JESSE_MODEL_KIMI_CODEX_WIRE",
    "JESSE_MODEL_KIMI_CODEX_VISION",
    "JESSE_MODEL_KIMI_CODEX_VISION_COMPLEMENTARY",
];

/// Warn once at startup for every retired `JESSE_MODEL_KIMI_CODEX_*` variable still set.
///
/// A variable nothing reads is a silent no-op, and this one has a sharp edge: a deploy that
/// set `JESSE_MODEL_KIMI_CODEX_AUTH_TOKEN` to keep the two Kimi entries on separate keys now
/// has ONE Kimi entry, armed by a different variable. A warning rather than an error because
/// the variable grants nothing on its own. Names only, never a value.
fn warn_retired_model_env() {
    for var in RETIRED_KIMI_CODEX_ENV {
        if std::env::var_os(var).is_some() {
            eprintln!(
                "jesse-bridge: WARNING {var} is set, and nothing reads it. The Codex-surface \
                 Kimi entry was retired: `kimi-codex` is now an alias of `kimi`, which runs on \
                 claude-code and is armed by JESSE_MODEL_KIMI_AUTH_TOKEN. To run Kimi on the \
                 codex harness anyway, declare a [[models]] entry with harness = \"codex\" \
                 under an id of its own — NOT `kimi-codex`, which as an alias of `kimi` would \
                 replace it."
            );
        }
    }
}

/// The `local` env-triple entry: an Anthropic-compatible local endpoint. NO defaults — all
/// three vars required. Free (price deck 0/0/0), so every local turn badges `$0.00`.
fn local_env_entry(default_interval_secs: u64, global_timeout_secs: Option<u64>) -> RegistryModel {
    let backend = resolve_model_backend(
        "local",
        env_string("JESSE_MODEL_LOCAL_BASE_URL"),
        env_string("JESSE_MODEL_LOCAL_AUTH_TOKEN"),
        env_string("JESSE_MODEL_LOCAL_MODEL"),
        None,
        None,
    );
    // No built-in default: a local endpoint's version is whatever the operator loaded, and
    // inventing one would be the bridge asserting something it cannot know.
    let version = model_version_from_env("JESSE_MODEL_LOCAL", None);
    RegistryModel {
        family: Some("Local".to_string()),
        effort: effort_from_env("JESSE_MODEL_LOCAL", "local", None),
        codex: CodexTuning::default(),
        id: "local".to_string(),
        label: derive_model_label("Local", version.as_deref(), None),
        version,
        // Already versionless; there is no old id to keep resolving.
        aliases: Vec::new(),
        kind: ModelKind::Local,
        wire: model_wire_from_env("JESSE_MODEL_LOCAL", "local", ModelKind::Local),
        subagent_model: backend.as_ref().map(|(_, _, m)| m.clone()),
        configured: backend.is_some(),
        backend,
        // READ-WRITE unless `JESSE_MODEL_LOCAL_READ_ONLY` says otherwise — the same default
        // every model has. See [`DEFAULT_MODEL_LEVEL`].
        level: access_level(env_flag_true("JESSE_MODEL_LOCAL_READ_ONLY")),
        harness: CLAUDE_CODE_ID.to_string(),
        auth_scheme: None,
        quirks: DirectQuirks::default(),
        thinking: None,
        price: PriceDeck::ZERO,
        health: HealthConfig {
            interval_secs: default_interval_secs,
            timeout_secs: resolve_health_timeout(
                None,
                global_timeout_secs,
                DEFAULT_HEALTH_TIMEOUT_SECS,
            ),
            ..HealthConfig::default()
        },
        vision: parse_vision_partners(&env_string("JESSE_MODEL_LOCAL_VISION").unwrap_or_default()),
        vision_complementary: env_flag_true("JESSE_MODEL_LOCAL_VISION_COMPLEMENTARY"),
        transcription: None,
        // A backend triple carries its own slug; nothing for the login to be told.
        login_model: None,
    }
}

/// The registry model resolved for ONE turn, plus its effective write permission — the
/// exact inputs the main-turn command builder ([`build_claude_command`]) needs. Built by
/// the handler from the registry + the [`ModelStore`] (see `AppState::resolve_active_model`).
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveModel {
    /// The active model id (`opus`, `glm-5.2`, `local`, …). Names the badge.
    pub id: String,
    pub kind: ModelKind,
    /// The `ANTHROPIC_*` triple to apply to the MAIN turn, or `None` for the ambient
    /// default (apply nothing — the isolation property). NEVER a per-ROLE backend.
    pub env: Option<(String, String, String)>,
    /// The subagent model id (== the triple's model) so the subagents the main turn
    /// spawns follow the switch via `CLAUDE_CODE_SUBAGENT_MODEL`. `None` for ambient.
    pub subagent_model: Option<String>,
    /// This model's LEVEL — the ceiling it may be granted, carried onto the turn so
    /// [`turn_capability`] can take the minimum of it and `Write`. Never the grant itself.
    pub level: Capability,
    /// The harness that runs this model's child, by [`Harness::id`].
    pub harness: String,
    /// This model's Codex tuning, carried onto the turn so the harness can emit it without
    /// reaching back into the registry (copied from its entry, exactly as `vision` is).
    /// Both fields `None` for every model that declared neither key — which is every model
    /// that existed before them — so the argv is unchanged. See [`codex_model_args`].
    pub codex: CodexTuning,
    /// The price deck for the per-turn cost badge.
    pub price: PriceDeck,
    /// The vision helpers this model is paired with (copied from its registry entry) plus
    /// the complementary toggle — the exact inputs the vision preprocessor needs. Empty
    /// for ambient opus and any unpaired model: an empty list is the vision-off state on
    /// the hot path, so those turns handle attachments the old way (byte-for-byte).
    pub vision: Vec<VisionPartner>,
    pub vision_complementary: bool,
    /// The slug the bridge's own login is told to run, copied from the entry's
    /// [`RegistryModel::login_model`]. `None` whenever `env` is `Some` (the slug then rides in
    /// the triple) and for the unpinned ambient default, which is what keeps that turn
    /// byte-for-byte the command it always was.
    pub login_model: Option<String>,
    /// The effort THIS turn asked for, already validated against the model's declared scale —
    /// or `None` for the model's default, which is what every turn that names none gets and
    /// what keeps its argv byte-identical to a turn from before effort existed.
    pub effort: Option<String>,
}

impl ActiveModel {
    /// Whether this model may change the vault: its level is `Write`.
    ///
    /// Derived from the level rather than stored, so there is exactly one source of truth
    /// for what a model may touch. The per-model boolean this replaced was settable from the
    /// phone; a level is config-only and is validated at startup against the containment
    /// record.
    pub fn writes_allowed(&self) -> bool {
        self.level >= Capability::Write
    }

    /// The ambient default (`opus`): no env overrides, writes-on. A turn built with this
    /// is byte-for-byte today's behavior — the value the title one-shot and any
    /// no-switch caller pass so nothing about their command changes.
    pub fn ambient() -> Self {
        ActiveModel {
            effort: None,
            id: DEFAULT_MODEL_ID.to_string(),
            kind: ModelKind::Ambient,
            env: None,
            subagent_model: None,
            level: Capability::Write,
            harness: CLAUDE_CODE_ID.to_string(),
            // Ambient opus runs on `claude-code`, which reads none of this.
            codex: CodexTuning::default(),
            price: PriceDeck {
                in_per_m: OPUS_5_6_IN_PER_M,
                cached_per_m: OPUS_5_6_CACHED_PER_M,
                cache_write_per_m: None,
                out_per_m: OPUS_5_6_OUT_PER_M,
            },
            // Ambient opus sees images natively (CLI Read tool); never uses the helper layer.
            vision: Vec::new(),
            vision_complementary: false,
            // No pinned slug: the callers of this constructor (the title one-shot, the
            // no-switch paths) have always run the CLI's own default, and still do.
            login_model: None,
        }
    }

    /// Build the `ActiveModel` for a resolved registry entry — the pure half of the
    /// mapping, with no app state behind it.
    ///
    /// Extracted from `State::active_model_for` (which now delegates here) so the
    /// CONTAINMENT BATTERY can build the same value. The battery probes through the harness
    /// the bridge actually ships; a battery that assembled its own `ActiveModel` would be
    /// recording a posture nothing spawns, which is the same failure mode the harness-built
    /// argv exists to avoid. One mapping, both callers.
    ///
    /// Health is deliberately NOT consulted: that is the caller's gate (the endpoint layer
    /// rejects an unhealthy per-turn selection; the probe binary demands `configured`).
    pub fn from_registry(m: &RegistryModel) -> Self {
        ActiveModel {
            effort: None,
            id: m.id.clone(),
            kind: m.kind,
            env: m.backend.clone(),
            subagent_model: m.subagent_model.clone(),
            level: m.level,
            harness: m.harness.clone(),
            // The registry entry is the ONLY source; a turn never invents tuning.
            codex: m.codex,
            price: m.price,
            vision: m.vision.clone(),
            vision_complementary: m.vision_complementary,
            login_model: m.login_model.clone(),
        }
    }

    /// Whether this active model applies `ANTHROPIC_*` overrides to the main turn (i.e.
    /// it is a hosted/local backend, not the ambient default).
    pub fn is_non_ambient(&self) -> bool {
        self.env.is_some()
    }
}

/// The always-present ambient default entry.
fn opus_entry() -> RegistryModel {
    RegistryModel {
        family: Some("Claude".to_string()),
        // Opus 5.6's measured scale and its CLI default (see [`effort_from_env`]). Unpinned,
        // the CLI's default model is Opus 5.6 too (2026-12-21), so this describes that turn.
        effort: Some(opus_effort_scale(None)),
        codex: CodexTuning::default(),
        id: DEFAULT_MODEL_ID.to_string(),
        label: "Claude Opus".to_string(),
        // The ambient default runs whatever the subscription login serves, so there is no
        // version this build can honestly declare — and no old id to alias.
        version: None,
        aliases: Vec::new(),
        kind: ModelKind::Ambient,
        // The ambient default speaks Anthropic Messages and is not configurable — no
        // `JESSE_MODEL_OPUS_*` prefix exists to read a wire from, deliberately.
        wire: Wire::Messages,
        backend: None,
        subagent_model: None,
        configured: true,
        // The ambient default is the out-of-box conversation backend and the routing rule's
        // final fallback, so it is the one built-in `Write` entry. Not settable: there is no
        // `[[models]]` entry for opus (a declarative entry that tries to redefine it is
        // refused), which is what keeps the ambient contract out of config's reach.
        level: Capability::Write,
        harness: CLAUDE_CODE_ID.to_string(),
        auth_scheme: None,
        quirks: DirectQuirks::default(),
        thinking: None,
        price: PriceDeck {
            in_per_m: OPUS_5_6_IN_PER_M,
            cached_per_m: OPUS_5_6_CACHED_PER_M,
            cache_write_per_m: None,
            out_per_m: OPUS_5_6_OUT_PER_M,
        },
        health: HealthConfig::default(),
        // Ambient opus already sees images through the CLI's native Read tool, so it is
        // never paired — vision helpers exist for the text backends that cannot.
        vision: Vec::new(),
        vision_complementary: false,
        transcription: None,
        // Unpinned: the CLI runs its own default. See [`opus_env_entry`] for the pin.
        login_model: None,
    }
}

/// The ambient default as the RUNNING bridge builds it: [`opus_entry`], plus the one thing an
/// operator may now say about it — which model the subscription login runs.
///
/// `JESSE_MODEL_OPUS_MODEL` pins a slug, delivered as `ANTHROPIC_MODEL` with no base URL and
/// no token; `JESSE_MODEL_OPUS_VERSION` names its version for the label. UNSET — the
/// out-of-box state — is byte-for-byte the entry it always was: nothing is set on the child and
/// the CLI runs its own default. Nothing else about the ambient contract becomes configurable:
/// no wire, no level, no base URL, and a `[[models]]` entry that tries to redefine `opus` is
/// still refused.
///
/// **What to pin today, measured rather than assumed: `JESSE_MODEL_OPUS_MODEL=claude-opus-5-6`
/// with `JESSE_MODEL_OPUS_VERSION=5.6`** (picker label "Claude Opus 5.6"). On 2026-12-21 a real
/// `-p` turn on the CLI the bridge runs (2.1.354) with `ANTHROPIC_MODEL=claude-opus-5-6` and
/// every API-key variable removed reported `apiKeySource: "none"` and
/// `model: "claude-opus-5-6"`, and billed its usage to `claude-opus-5-6` with a 1,000,000-token
/// context window: 1M is Opus 5.6's standard window, so the plain slug narrows nothing. Asked
/// for `claude-opus-5-6[1m]`, the login accepted the suffix and served the same
/// `claude-opus-5-6` with the same window; there is no separate 1M variant to pin. Pinning is
/// worth doing alongside `fable`, so "Opus" in the picker stays Opus 5.6 if the CLI's default
/// ever moves.
///
/// History: on 2026-09-10 the CLI's own default was `claude-opus-5[1m]`, and the bare
/// `claude-opus-5` would have narrowed the window, which is why the advice then was to pin the
/// suffixed form. That has not applied since 5.5. The unpinned default is still left alone,
/// so an operator who sets nothing gets exactly the CLI's choice (on 2026-12-21,
/// `claude-opus-5-6`).
///
/// [`opus_entry`] itself stays free of the environment, so [`ModelRegistry::opus_only`] — the
/// test fixture and the no-config baseline — cannot be moved by a stray variable.
fn opus_env_entry() -> RegistryModel {
    let login_model = env_string("JESSE_MODEL_OPUS_MODEL");
    let version = model_version_from_env("JESSE_MODEL_OPUS", None);
    RegistryModel {
        label: derive_model_label("Claude Opus", version.as_deref(), None),
        version,
        // The subagents follow the pin, as they follow every other switch; unpinned they are
        // left to the CLI, exactly as before.
        subagent_model: login_model.clone(),
        effort: effort_from_env(
            "JESSE_MODEL_OPUS",
            "opus",
            Some(opus_effort_scale(login_model.as_deref())),
        ),
        login_model,
        ..opus_entry()
    }
}

/// The built-in effort scale for the `opus` entry, chosen by the slug it is pinned to: a deploy
/// still on Opus 5.5 keeps the scale measured on 5.5, and every other slug, or no pin at all,
/// gets 5.6's. The login serves the `[1m]` form as the plain model, so both spellings match.
fn opus_effort_scale(slug: Option<&str>) -> EffortScale {
    match slug.map(|s| s.trim_end_matches("[1m]")) {
        Some("claude-opus-5-5") => EffortScale::scale(&["medium", "high", "max"], "medium"),
        _ => EffortScale::scale(&["medium", "xhigh", "max"], "medium"),
    }
}

/// The built-in effort scale for the `sonnet` entry, chosen by slug as [`opus_effort_scale`] is.
fn sonnet_effort_scale(slug: Option<&str>) -> EffortScale {
    match slug.map(|s| s.trim_end_matches("[1m]")) {
        Some("claude-sonnet-5-5") => EffortScale::scale(&["medium", "high", "max"], "medium"),
        _ => EffortScale::scale(&["medium", "max"], "medium"),
    }
}

/// The built-in effort scale for the `fable` entry, chosen by the slug it is armed with.
///
/// **KEYED ON THE SLUG, unlike every other entry's, because the CLI's DEFAULT differs between
/// the two Fables a deploy may arm**, and the default is the one value an operator cannot move
/// from the environment ([`effort_from_env`] keeps the built-in's default and refuses an
/// override that leaves it out). With no `--effort` the pinned CLI (2.1.322) sends `medium` for
/// `claude-fable-5-2` and `high` for `claude-fable-5-1` (both captured on 2026-11-17 against a
/// local listener, nothing sent to a provider). One scale for both would mislabel whichever
/// one it was not measured on, so a deploy pinned back to 5.1 keeps 5.1's measured scale and
/// every other slug — 5.2, or one this build has not seen — gets 5.2's.
fn fable_effort_scale(slug: Option<&str>) -> EffortScale {
    match slug {
        Some("claude-fable-5-1") => EffortScale::scale(&["high", "max"], "high"),
        _ => EffortScale::scale(&["medium", "xhigh", "max"], "medium"),
    }
}

/// The `fable` entry: Claude Fable on the bridge's OWN subscription login — no API key and no
/// second billing relationship, which is the whole point of it.
///
/// **What to arm it with today: `claude-fable-5-2`**, the current Fable on Anthropic's models
/// overview (<https://platform.claude.com/docs/en/about-claude/models/overview>, read
/// 2026-11-17), with `JESSE_MODEL_FABLE_VERSION=5.2`. Verified on the login rather than inferred
/// from documentation: on 2026-11-17 real `-p` turns on the pinned CLI (2.1.322) with
/// `ANTHROPIC_MODEL=claude-fable-5-2` and every API-key variable removed billed their usage to
/// `claude-fable-5-2` and answered. History: `claude-fable-5-1` was verified the same way on
/// 2026-09-10, and asked for `claude-fable-5-1[1m]` the login served plain `claude-fable-5-1`;
/// 1M is the standard window on both, so there is no separate 1M variant to pin.
///
/// ARMED BY ONE VARIABLE, `JESSE_MODEL_FABLE_MODEL`, which is the slug itself — there is no
/// token to set. Unset, the entry is present and unconfigured, which keeps a bridge with no
/// model configuration exactly the opus-only registry it always was. Deliberately no
/// compiled-in slug that arms itself: nothing probes a subscription entry (see
/// [`ModelKind::Subscription`]), so a self-arming default would put a model in every picker on
/// every deploy whether or not that deploy's login serves it.
///
/// `Write`, like `opus`: the same harness, the same containment record, the same login.
///
/// Its effort scale follows the armed slug — see [`fable_effort_scale`].
fn fable_env_entry() -> RegistryModel {
    let login_model = env_string("JESSE_MODEL_FABLE_MODEL");
    let version = model_version_from_env("JESSE_MODEL_FABLE", None);
    RegistryModel {
        family: Some("Claude".to_string()),
        effort: effort_from_env(
            "JESSE_MODEL_FABLE",
            "fable",
            Some(fable_effort_scale(login_model.as_deref())),
        ),
        codex: CodexTuning::default(),
        id: "fable".to_string(),
        label: derive_model_label("Claude Fable", version.as_deref(), None),
        version,
        aliases: Vec::new(),
        kind: ModelKind::Subscription,
        wire: Wire::Messages,
        // No triple: that is the point. The login supplies the endpoint and the credential.
        backend: None,
        subagent_model: login_model.clone(),
        configured: login_model.is_some(),
        login_model,
        level: Capability::Write,
        harness: CLAUDE_CODE_ID.to_string(),
        auth_scheme: None,
        quirks: DirectQuirks::default(),
        thinking: None,
        // Fable 5.2's metered deck, reported for the same reason Opus's is on the same login:
        // what the turn would have cost, not what it did. A deploy pinned back to 5.1 sets
        // 5.1's deck through `JESSE_MODEL_FABLE_PRICE_*` (see [`FABLE_5_2_IN_PER_M`]).
        price: model_price_from_env(
            "JESSE_MODEL_FABLE",
            PriceDeck {
                in_per_m: FABLE_5_2_IN_PER_M,
                cached_per_m: FABLE_5_2_CACHED_PER_M,
                cache_write_per_m: None,
                out_per_m: FABLE_5_2_OUT_PER_M,
            },
        ),
        // Unused: a subscription entry is never probed.
        health: HealthConfig::default(),
        // Fable sees images itself through the CLI's `Read` tool, like ambient Opus.
        vision: Vec::new(),
        vision_complementary: false,
        transcription: None,
    }
}

/// The `sonnet` entry: Claude Sonnet on the bridge's OWN subscription login, beside `opus` and
/// `fable` — no API key and no second billing relationship.
///
/// **Verified on the login, not inferred from documentation.** On 2026-12-22 a real `-p` turn
/// on the CLI the bridge runs (2.1.354) with `ANTHROPIC_MODEL=claude-sonnet-5-6` and every
/// API-key variable removed reported `apiKeySource: "none"` and `model: "claude-sonnet-5-6"`,
/// answered, and billed its usage to `claude-sonnet-5-6` with a 1,000,000-token context window.
/// Asked for `claude-sonnet-5-6[1m]`, the login accepted the suffix and served the same
/// `claude-sonnet-5-6` with the same window: 1M is Sonnet 5.6's standard window, and there is
/// no separate 1M variant to pin. (`claude-sonnet-5-5` was verified the same way on 2026-10-17.)
///
/// ARMED BY ONE VARIABLE, `JESSE_MODEL_SONNET_MODEL`, the slug itself, exactly as `fable` is.
/// Unset, the entry is present and unconfigured; there is deliberately no compiled-in slug
/// that arms itself, for the reason [`fable_env_entry`] gives.
///
/// `Write`, like `opus` and `fable`: the same harness, the same containment record, the same
/// login.
fn sonnet_env_entry() -> RegistryModel {
    let login_model = env_string("JESSE_MODEL_SONNET_MODEL");
    let version = model_version_from_env("JESSE_MODEL_SONNET", None);
    RegistryModel {
        family: Some("Claude".to_string()),
        // Sonnet 5.6's measured scale and its CLI default (see [`effort_from_env`]).
        effort: effort_from_env(
            "JESSE_MODEL_SONNET",
            "sonnet",
            Some(sonnet_effort_scale(login_model.as_deref())),
        ),
        codex: CodexTuning::default(),
        id: "sonnet".to_string(),
        label: derive_model_label("Claude Sonnet", version.as_deref(), None),
        version,
        aliases: Vec::new(),
        kind: ModelKind::Subscription,
        wire: Wire::Messages,
        // No triple: the login supplies the endpoint and the credential.
        backend: None,
        subagent_model: login_model.clone(),
        configured: login_model.is_some(),
        login_model,
        level: Capability::Write,
        harness: CLAUDE_CODE_ID.to_string(),
        auth_scheme: None,
        quirks: DirectQuirks::default(),
        thinking: None,
        // Sonnet 5.6's metered deck: what the turn would have cost, not what it did.
        price: model_price_from_env(
            "JESSE_MODEL_SONNET",
            PriceDeck {
                in_per_m: SONNET_5_6_IN_PER_M,
                cached_per_m: SONNET_5_6_CACHED_PER_M,
                cache_write_per_m: None,
                out_per_m: SONNET_5_6_OUT_PER_M,
            },
        ),
        // Unused: a subscription entry is never probed.
        health: HealthConfig::default(),
        // Sonnet sees images itself through the CLI's `Read` tool, like ambient Opus.
        vision: Vec::new(),
        vision_complementary: false,
        transcription: None,
    }
}

// ---- Declarative `[[models]]` config (source 3) ---------------------------
//
// A `[[models]]` array in the bridge config file (the same TOML the persona loads from)
// declares a model with a pure config edit plus one env var for its token — no Rust change.
// Every field is optional at the parse layer so a partial/typo'd entry is SKIPPED with a
// warning rather than failing the whole file (which would also drop the persona); the
// required fields (`id`, `kind`, `base_url`, `model`) are validated in code.

/// The optional `price = { in_per_m, cached_per_m, out_per_m }` sub-table (each field
/// defaults to 0.0 → a free model unless priced).
#[derive(Deserialize, Debug, Default, Clone)]
pub struct PriceToml {
    pub in_per_m: Option<f64>,
    pub cached_per_m: Option<f64>,
    pub cache_write_per_m: Option<f64>,
    pub out_per_m: Option<f64>,
}

/// The optional `health = { path, interval_secs, timeout_secs }` sub-table (each field
/// defaults independently — see [`HealthConfig`]).
#[derive(Deserialize, Debug, Default, Clone)]
pub struct HealthToml {
    pub path: Option<String>,
    pub interval_secs: Option<u64>,
    pub timeout_secs: Option<u64>,
}

/// One `[[models]]` entry. `auth_token_env` is the NAME of the env var holding the token —
/// NEVER the token itself; it is resolved from the process env at startup and a missing/
/// unset var yields a configured-but-unarmed (present, not selectable) model.
#[derive(Deserialize, Debug, Default, Clone)]
pub struct ModelToml {
    pub id: Option<String>,
    pub label: Option<String>,
    /// The DISPLAY name of this entry's family (`GLM`, `Qwen`), used to derive the label
    /// together with `version`. Absent means the `id` itself.
    pub family: Option<String>,
    /// The backend version this entry points at, shown in the picker beside the family.
    /// Absent means the label is the family alone.
    ///
    /// Declared rather than discovered — see [`RegistryModel::version`]. Set it in the same
    /// edit that moves `model`, and the label follows both.
    pub version: Option<String>,
    /// Ids that used to name this entry and must keep resolving to it. See
    /// [`RegistryModel::aliases`]; an alias that collides with a real id is inert (the real
    /// id wins) and warns at startup.
    pub aliases: Option<Vec<String>>,
    /// `hosted` | `local` (`ambient` is reserved for the built-in opus and refused).
    pub kind: Option<String>,
    /// `messages` | `chat` | `responses`. Absent means [`Wire::default_for_kind`], so an
    /// entry written before this key existed keeps the wire its `kind` implied. An
    /// unrecognised value warns and falls back to that same default — the model still
    /// loads, and `validate_model_config` is what refuses a wire its harness cannot drive.
    pub wire: Option<String>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub subagent_model: Option<String>,
    pub auth_token_env: Option<String>,
    /// The harness that runs this model's child (`claude-code`, `codex`, …). Absent means
    /// `claude-code`. An id no harness is registered under is a startup ERROR, never a
    /// silent fallback — see [`validate_model_config`].
    pub harness: Option<String>,
    /// `true` keeps this model READ-ONLY. Absent (or `false`) means READ-WRITE, which is the
    /// default for every model — see [`DEFAULT_MODEL_LEVEL`] and [`resolve_model_access`].
    pub read_only: Option<bool>,
    /// RETIRED: `basic` | `read` | `write`. Still parsed so a config written against it keeps
    /// loading, mapped to its nearest new meaning with one startup warning — see
    /// [`resolve_model_access`] for the table. An unrecognised value is still a startup error
    /// (`validate_model_config`), never a silent widening to read-write.
    pub level: Option<String>,
    /// `bearer` | `x-api-key`. Absent means the per-host default. Read by `direct` only.
    pub auth_scheme: Option<String>,
    /// `off` | `low` | `medium` | `high`. Absent means `off`. Read by `direct` only.
    pub thinking: Option<String>,
    /// The optional `[models.quirks]` sub-table. Read by `direct` only.
    pub quirks: Option<QuirksToml>,
    /// `low` | `medium` | `high` | `xhigh` | `max`. Absent means the key is not emitted at
    /// all, which is how Codex spells "this model's own default" — so there is no `none`
    /// and an operator who wants that deletes the key. **Read by `codex` only.**
    ///
    /// An unrecognised value is a STARTUP ERROR naming the model and the value (see
    /// `validate_model_config`), not a warn-and-default like the tuning keys above it. The
    /// difference is that those name a value the agent layer can pick for itself, while this
    /// one would travel to the model and fail the turn — `--strict-config` checks the key of
    /// a `-c` override and not its value, so nothing downstream would catch it.
    pub reasoning_effort: Option<String>,
    /// The context size, in tokens, at which the Codex child compacts. Absent means the
    /// child keeps its own built-in limit. **Read by `codex` only.**
    ///
    /// Emitted as `model_auto_compact_token_limit` — the operator-facing key here is the
    /// unprefixed name; see [`CodexTuning::auto_compact_token_limit`] for why the wire
    /// spelling differs.
    pub auto_compact_token_limit: Option<u64>,
    /// REMOVED, and parsed only so its presence can be REFUSED at startup.
    ///
    /// The models deserializer ignores unknown keys (so a forward-looking example file
    /// parses), which means a key that silently stops being read is a silent security
    /// downgrade: a deploy that wrote `default_writes = true` would quietly become a
    /// read-only model. Keeping the field here turns that into a loud startup error naming
    /// `level` as its replacement.
    pub default_writes: Option<bool>,
    pub price: Option<PriceToml>,
    pub health: Option<HealthToml>,
    /// Vision pairing: an ordered list of `{ id, role }` partner entries. Absent/empty
    /// → this model has no vision (today's behavior). See [`VisionPartnerToml`].
    pub vision: Option<Vec<VisionPartnerToml>>,
    /// Complementary mode toggle (default false). See [`RegistryModel::vision_complementary`].
    pub vision_complementary: Option<bool>,
    /// The optional `effort = { kind, values, default }` sub-table: the per-turn effort scale
    /// this model declares. Absent means none, and the app then renders no effort control.
    /// A malformed one is refused at startup, naming the model — see [`parse_effort_toml`].
    pub effort: Option<EffortToml>,
    /// The optional `transcription = { model = "...", ... }` sub-table: this provider takes
    /// recorded audio. See [`TranscriptionToml`].
    pub transcription: Option<TranscriptionToml>,
}

/// The optional `transcription` sub-table of a `[[models]]` entry. Only `model` is required;
/// `wire` defaults to `audio_transcriptions` (the OpenAI shape), and the limits default to
/// OpenAI's (25 MB a request, ten minutes a chunk).
#[derive(Deserialize, Debug, Default, Clone)]
pub struct TranscriptionToml {
    pub wire: Option<String>,
    pub model: Option<String>,
    pub endpoint: Option<String>,
    pub max_chunk_bytes: Option<u64>,
    pub max_chunk_secs: Option<u32>,
    pub timestamps: Option<bool>,
}

/// OpenAI's request cap on `/audio/transcriptions`, and the default for a declared capability.
pub const OPENAI_TRANSCRIPTION_MAX_BYTES: u64 = 25 * 1024 * 1024;
/// The longest chunk sent by default: ten minutes, which keeps progress and a retry cheap.
pub const DEFAULT_TRANSCRIPTION_CHUNK_SECS: u32 = 600;

/// A declared capability, or `None` with a warning naming the model when it is malformed.
pub fn transcription_from_toml(
    model_id: &str,
    t: &TranscriptionToml,
) -> Option<crate::speech::hosted::TranscriptionCapability> {
    use crate::speech::hosted::{TranscriptionCapability, TranscriptionWire};
    let wire = match t.wire.as_deref() {
        None => TranscriptionWire::AudioTranscriptions,
        Some(raw) => match TranscriptionWire::parse(raw) {
            Some(w) => w,
            None => {
                eprintln!(
                    "jesse-bridge: WARNING model '{model_id}' declares transcription wire \
                     {raw:?}, which is neither \"audio_transcriptions\" nor \
                     \"chat_input_audio\"; it is not a speech engine."
                );
                return None;
            }
        },
    };
    let Some(model) = t.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        eprintln!(
            "jesse-bridge: WARNING model '{model_id}' declares transcription without a model \
             slug; it is not a speech engine."
        );
        return None;
    };
    Some(TranscriptionCapability {
        wire,
        model: model.to_string(),
        endpoint: t
            .endpoint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        max_chunk_bytes: t
            .max_chunk_bytes
            .unwrap_or(OPENAI_TRANSCRIPTION_MAX_BYTES)
            .max(1024 * 1024),
        max_chunk_secs: t
            .max_chunk_secs
            .unwrap_or(DEFAULT_TRANSCRIPTION_CHUNK_SECS)
            .clamp(10, 3_600),
        timestamps: t
            .timestamps
            .unwrap_or(wire == TranscriptionWire::AudioTranscriptions),
    })
}

/// A built-in entry's capability after its environment has had its say:
/// `<prefix>_TRANSCRIPTION=off` withdraws it, `<prefix>_TRANSCRIPTION_MODEL` and
/// `<prefix>_TRANSCRIPTION_BASE_URL` move the slug and the host.
fn transcription_from_env(
    prefix: &str,
    built_in: Option<crate::speech::hosted::TranscriptionCapability>,
) -> Option<crate::speech::hosted::TranscriptionCapability> {
    let off = env_string(&format!("{prefix}_TRANSCRIPTION")).is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        )
    });
    if off {
        return None;
    }
    let mut cap = built_in?;
    if let Some(m) = env_string(&format!("{prefix}_TRANSCRIPTION_MODEL")) {
        cap.model = m;
    }
    if let Some(u) = env_string(&format!("{prefix}_TRANSCRIPTION_BASE_URL")) {
        cap.endpoint = Some(u);
    }
    Some(cap)
}

/// Fireworks serves speech on its own audio host, not the inference host the chat entries
/// use, and authenticates it with the same account key. `whisper-v3-turbo` on this host
/// answered a multipart upload with timed `verbose_json` segments, verified live on
/// 2026-09-28 with a synthetic clip and the Studio's GLM key; the `whisper-v3` host refused
/// the same key (401), so it is not the default.
pub const FIREWORKS_AUDIO_BASE_URL: &str =
    "https://audio-turbo.us-virginia-1.direct.fireworks.ai/v1";

/// The capability every built-in Fireworks entry carries. Fireworks takes up to 1 GB with no
/// duration limit; chunks stay at ten minutes so progress moves and a retry is cheap.
fn fireworks_transcription() -> crate::speech::hosted::TranscriptionCapability {
    crate::speech::hosted::TranscriptionCapability {
        wire: crate::speech::hosted::TranscriptionWire::AudioTranscriptions,
        model: "whisper-v3-turbo".to_string(),
        endpoint: Some(FIREWORKS_AUDIO_BASE_URL.to_string()),
        max_chunk_bytes: 1024 * 1024 * 1024,
        max_chunk_secs: DEFAULT_TRANSCRIPTION_CHUNK_SECS,
        timestamps: true,
    }
}

/// Gemini takes audio as an `input_audio` part on its OpenAI-compatible chat surface (it
/// has no `/audio/transcriptions`: 404, checked 2026-09-28), with a 20 MB inline request
/// limit, and answers text only. The speech slug is the entry's own model.
fn gemini_transcription(slug: &str) -> crate::speech::hosted::TranscriptionCapability {
    crate::speech::hosted::TranscriptionCapability {
        wire: crate::speech::hosted::TranscriptionWire::ChatInputAudio,
        model: slug.to_string(),
        endpoint: None,
        max_chunk_bytes: 20 * 1024 * 1024,
        max_chunk_secs: DEFAULT_TRANSCRIPTION_CHUNK_SECS,
        timestamps: false,
    }
}

/// The optional `[models.quirks]` sub-table: three tri-state flags, each absent by default so
/// setting one never resets the others. See [`DirectQuirks`].
#[derive(Deserialize, Debug, Default, Clone)]
pub struct QuirksToml {
    pub reasoning_effort_supported: Option<bool>,
    pub multiple_system_messages: Option<bool>,
    pub strict_tools: Option<bool>,
}

/// One `vision = [{ id = "...", role = "doc|general|any" }]` partner entry. `id` is
/// required (a blank one is skipped); `role` defaults to `any` when absent or unknown.
#[derive(Deserialize, Debug, Default, Clone)]
pub struct VisionPartnerToml {
    pub id: Option<String>,
    pub role: Option<String>,
}

/// Parse a declarative `kind` string into a [`ModelKind`]. Only `hosted` / `local` /
/// `openai` are valid; `ambient` (and anything else) is refused so a declarative entry can
/// never claim the ambient contract.
fn parse_declared_kind(kind: &str) -> Option<ModelKind> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "hosted" => Some(ModelKind::Hosted),
        "local" => Some(ModelKind::Local),
        "openai" => Some(ModelKind::OpenAi),
        _ => None,
    }
}

/// Resolve a declared model's token from its `auth_token_env` var NAME. `Some(token)` only
/// when the field is present AND that env var is set to a non-blank value; otherwise `None`
/// (the model is configured-but-unarmed — present in the list, not selectable). The token
/// value is NEVER logged.
fn resolve_declared_token(auth_token_env: Option<&str>) -> Option<String> {
    auth_token_env
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(env_string)
}

/// Build a [`RegistryModel`] from one declarative `[[models]]` entry, or `None` (with a
/// warning) when a required field is missing or `kind` is invalid. The backend resolves to
/// `Some(triple)` — and `configured` to true — ONLY when the named token env var is set;
/// otherwise the entry is present-but-unarmed (`configured = false`), the same treatment an
/// unresolved env triple gets. No token is ever written back into the entry the endpoints
/// serialize — it lives solely inside `backend`. `global_interval` is the resolved
/// `JESSE_HEALTH_INTERVAL_SECS` override (or `None`), applied to this model's probe interval
/// unless it declares its own `health.interval_secs` (see [`resolve_health_interval`]).
pub fn registry_model_from_toml(
    t: &ModelToml,
    global_interval: Option<u64>,
    global_timeout: Option<u64>,
) -> Option<RegistryModel> {
    let id = t.id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let (id, kind_str, base_url, model) = match (
        id,
        t.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        t.base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        t.model.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(id), Some(k), Some(b), Some(m)) => (id, k, b, m),
        _ => {
            eprintln!(
                "jesse-bridge: WARNING a declarative [[models]] entry (id {:?}) is missing a \
                 required field (id, kind, base_url, model are all required); ignoring it.",
                t.id
            );
            return None;
        }
    };
    let Some(kind) = parse_declared_kind(kind_str) else {
        eprintln!(
            "jesse-bridge: WARNING declarative model '{id}' has invalid kind '{kind_str}' \
             (must be 'hosted' or 'local'; 'ambient' is reserved); ignoring it."
        );
        return None;
    };
    // The wire this entry speaks. Absent → the kind's default, so an entry written before
    // the key existed is unchanged; unrecognised → the same default, with one warning, and
    // the startup gate is what refuses a wire the harness cannot drive.
    let wire = match t.wire.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Wire::default_for_kind(kind),
        Some(raw) => parse_wire(raw).unwrap_or_else(|| {
            let default = Wire::default_for_kind(kind);
            eprintln!(
                "jesse-bridge: WARNING declarative model '{id}' has invalid wire '{raw}' \
                 (must be 'messages', 'chat' or 'responses'); using its kind's default \
                 ('{}').",
                default.as_str()
            );
            default
        }),
    };
    let token = resolve_declared_token(t.auth_token_env.as_deref());
    if token.is_none() {
        // Present-but-unarmed: log ONCE so a half-configured model is visible, then ship it
        // unconfigured (in the list, not selectable) — never the token, only the var name.
        match t
            .auth_token_env
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(var) => eprintln!(
                "jesse-bridge: model '{id}' is configured-but-unarmed — its auth_token_env \
                 '{var}' is unset; it appears in the list but is not selectable until armed."
            ),
            None => eprintln!(
                "jesse-bridge: model '{id}' has no auth_token_env — it appears in the list but \
                 is not selectable until an auth_token_env naming a set var is supplied."
            ),
        }
    }
    let configured = token.is_some();
    let backend = token.map(|tok| (base_url.to_string(), tok, model.to_string()));
    let subagent_model = t
        .subagent_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        // Default the subagent model to the main model — but only when configured, so an
        // unarmed entry carries no backend-derived value (mirrors the env triples).
        .or_else(|| configured.then(|| model.to_string()));
    let price = t
        .price
        .as_ref()
        .map(|p| PriceDeck {
            in_per_m: p.in_per_m.unwrap_or(0.0),
            cached_per_m: p.cached_per_m.unwrap_or(0.0),
            cache_write_per_m: p.cache_write_per_m,
            out_per_m: p.out_per_m.unwrap_or(0.0),
        })
        .unwrap_or(PriceDeck::ZERO);
    let health = t
        .health
        .as_ref()
        .map(|h| HealthConfig {
            path: h
                .path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                // The default is WIRE-AWARE: an OpenAI-surface model's base_url answers
                // `/chat/completions`, not `/v1/messages`. See [`default_health_path`].
                .unwrap_or_else(|| default_health_path(wire))
                .to_string(),
            // Explicit per-model interval wins; else the global override; else the default.
            interval_secs: resolve_health_interval(h.interval_secs, global_interval),
            // Same precedence for the timeout. A declarative entry has no way to say "I am a
            // reasoning model", so its fallback stays the ordinary 3 s default — an operator
            // who declares a slow model sets `health.timeout_secs` (or the global override).
            timeout_secs: resolve_health_timeout(
                h.timeout_secs,
                global_timeout,
                DEFAULT_HEALTH_TIMEOUT_SECS,
            ),
        })
        // No `health` block at all: still honor the global overrides, and still take the
        // kind-aware default path.
        .unwrap_or_else(|| HealthConfig {
            path: default_health_path(wire).to_string(),
            interval_secs: resolve_health_interval(None, global_interval),
            timeout_secs: resolve_health_timeout(None, global_timeout, DEFAULT_HEALTH_TIMEOUT_SECS),
        });
    let version = t
        .version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(RegistryModel {
        login_model: None,
        id: id.to_string(),
        // An explicit `label` wins outright; otherwise family + version, so an entry that
        // declares both gets the same bump-tracking property the built-ins have.
        label: t
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let family = t
                    .family
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(id);
                derive_model_label(family, version.as_deref(), None)
            }),
        version,
        aliases: t
            .aliases
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect(),
        kind,
        wire,
        backend,
        subagent_model,
        configured,
        // `read_only`, else the retired `level` mapped (with its one warning, printed here
        // because this runs once per entry at startup), else the read-write default. An
        // unparseable `level` resolves to the default here and `validate_model_config` is
        // what REFUSES it, so a typo never starts a model read-write unnoticed.
        level: {
            let (level, warning) = resolve_model_access(t.read_only, t.level.as_deref());
            if let Some(w) = warning {
                eprintln!("jesse-bridge: WARNING model '{id}': {w}");
            }
            level.unwrap_or(DEFAULT_MODEL_LEVEL)
        },
        harness: t
            .harness
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(CLAUDE_CODE_ID)
            .to_string(),
        // The three direct-only keys. Each defaults to `None` — meaning "let the agent layer
        // decide by host" — and an unrecognised value warns and takes that same default rather
        // than failing the entry: a typo in an optional tuning key must not take a model out
        // of the registry.
        auth_scheme: t
            .auth_scheme
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|raw| {
                let parsed = parse_auth_scheme(raw);
                if parsed.is_none() {
                    eprintln!(
                        "jesse-bridge: WARNING model '{id}' has invalid auth_scheme '{raw}' \
                         (must be 'bearer' or 'x-api-key'); using the per-host default."
                    );
                }
                parsed
            }),
        quirks: DirectQuirks {
            reasoning_effort_supported: t
                .quirks
                .as_ref()
                .and_then(|q| q.reasoning_effort_supported),
            multiple_system_messages: t.quirks.as_ref().and_then(|q| q.multiple_system_messages),
            strict_tools: t.quirks.as_ref().and_then(|q| q.strict_tools),
        },
        // The two `codex` keys. `reasoning_effort` parses PERMISSIVELY here — an
        // unrecognised value lands as `None` and emits nothing — because this function's
        // contract is "a bad optional tuning key must not take a model out of the registry".
        // The startup gate is what REFUSES it, naming the model and the value, so the typo
        // is loud without this function having to decide the bridge cannot start. Same split
        // as `level`, three fields up.
        codex: CodexTuning {
            reasoning_effort: t
                .reasoning_effort
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(parse_reasoning_effort),
            auto_compact_token_limit: t.auto_compact_token_limit,
        },
        thinking: t
            .thinking
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|raw| {
                let parsed = parse_thinking(raw);
                if parsed.is_none() {
                    eprintln!(
                        "jesse-bridge: WARNING model '{id}' has invalid thinking '{raw}' \
                         (must be off/low/medium/high); using 'off'."
                    );
                }
                parsed
            }),
        price,
        health,
        vision: t
            .vision
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter_map(|p| {
                let id = p.id.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
                Some(VisionPartner {
                    id: id.to_string(),
                    role: VisionRole::parse(p.role.as_deref().unwrap_or("any")),
                })
            })
            .collect(),
        vision_complementary: t.vision_complementary.unwrap_or(false),
        transcription: t
            .transcription
            .as_ref()
            .and_then(|tr| transcription_from_toml(id, tr)),
        family: t
            .family
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        // Parsed permissively here — a malformed scale warns and is dropped, so a typo in an
        // optional key never takes the model out of the registry — and REFUSED by the startup
        // gate, which re-parses the declaration and names the model and the problem.
        effort: t.effort.as_ref().and_then(|e| match parse_effort_toml(e) {
            Ok(scale) => Some(scale),
            Err(why) => {
                eprintln!("jesse-bridge: WARNING model '{id}': {why}; no effort control offered.");
                None
            }
        }),
    })
}

/// Resolve a registry model's `(base_url, auth_token, model)` triple from its env parts,
/// layering the optional defaults for base/model UNDER the env values. All-or-nothing,
/// mirroring [`resolve_vaultqa_backend`]: returns `Some` only when all three resolve
/// (env or default), else `None` (the model is UNAVAILABLE — never a partial config). A
/// partial ENV config (some `JESSE_MODEL_<X>_*` set but the triple still incomplete)
/// logs one startup warning; a model left entirely unset resolves to `None` silently.
pub fn resolve_model_backend(
    id: &str,
    env_base: Option<String>,
    env_token: Option<String>,
    env_model: Option<String>,
    default_base: Option<&str>,
    default_model: Option<&str>,
) -> Option<(String, String, String)> {
    let env_count =
        env_base.is_some() as u8 + env_token.is_some() as u8 + env_model.is_some() as u8;
    let base = env_base.or_else(|| default_base.map(str::to_string));
    let model = env_model.or_else(|| default_model.map(str::to_string));
    match (base, env_token, model) {
        (Some(b), Some(t), Some(m)) => Some((b, t, m)),
        _ => {
            if env_count > 0 {
                eprintln!(
                    "jesse-bridge: WARNING partial JESSE_MODEL_* config for '{id}' \
                     ({env_count} env var(s) set) — a selectable model needs base_url + \
                     auth_token + model_id (base/model may default); treating '{id}' as \
                     UNAVAILABLE."
                );
            }
            None
        }
    }
}

/// Read an optional per-model price deck from `<prefix>_PRICE_IN` / `_PRICE_CACHED` /
/// `_PRICE_OUT` (dollars per 1M tokens). Any missing/unparseable field falls back to the
/// same field of `default`, so a fully-unset prefix yields `default` unchanged.
pub fn model_price_from_env(prefix: &str, default: PriceDeck) -> PriceDeck {
    PriceDeck {
        in_per_m: env_parse(&format!("{prefix}_PRICE_IN"), default.in_per_m),
        cached_per_m: env_parse(&format!("{prefix}_PRICE_CACHED"), default.cached_per_m),
        cache_write_per_m: std::env::var(format!("{prefix}_PRICE_CACHE_WRITE"))
            .ok()
            .and_then(|v| v.parse().ok())
            .or(default.cache_write_per_m),
        out_per_m: env_parse(&format!("{prefix}_PRICE_OUT"), default.out_per_m),
    }
}

impl Config {
    pub fn from_env() -> Self {
        let home = std::env::var("HOME").unwrap_or_default();
        // Built BEFORE the struct literal so the harness registry below can be built from
        // the harnesses this config actually names. Nothing else about it changed.
        let model_registry = ModelRegistry::from_env(&home);
        let vault = env_string("JESSE_VAULT").unwrap_or_else(|| format!("{home}/vault"));
        // The optional `[profile]` table, read from the same overlay file. Collected before
        // the literal for the same reason the model ids are: the schedule is validated
        // inside the literal and borrows it.
        let profile_table = load_profile_table(&home);
        // The names the `[[schedule]]` `model` key is validated against. Collected before the
        // literal for the same reason the registry itself is: the schedule is built inside
        // it and cannot borrow a field of the struct being built.
        //
        // ALIASES INCLUDED, deliberately: a schedule written against an old versioned id
        // names something the registry resolves, so rejecting it here would fail the whole
        // schedule file at boot over a name that works everywhere else.
        let model_ids: Vec<String> = model_registry.known_ids();
        // Resolved before the literal because two fields hang off it: the state dir itself,
        // and the speech settings whose intake and models directories live under it (and
        // whose availability decides whether the weekly model check joins the schedule).
        let state_dir = env_string("JESSE_STATE_DIR").or_else(|| {
            // Default: a dotdir under HOME. Empty HOME → no default
            // (persistence off) rather than writing to a bare "/.jesse-bridge".
            (!home.is_empty()).then(|| format!("{home}/.jesse-bridge"))
        });
        let speech = crate::speech::SpeechConfig::from_env(state_dir.as_deref());
        Config {
            token: env_string("JESSE_TOKEN").unwrap_or_default(),
            // Capture HOME once — session-path lookups read `cfg.home`, not the env.
            home: home.clone(),
            vault: vault.clone(),
            bind: env_string("JESSE_BIND").unwrap_or_else(|| "127.0.0.1".to_string()),
            port: env_parse("JESSE_PORT", 8765),
            claude_bin: env_string("JESSE_CLAUDE_BIN").unwrap_or_else(|| "claude".to_string()),
            codex_bin: env_string("JESSE_CODEX_BIN").unwrap_or_else(|| "codex".to_string()),
            offload_order: load_offload_order(&home),
            // Env over the `[quota]` table; the TTL override warns once on a bad value.
            quota: QuotaSettings::from_env(load_quota_table(&home)),
            // The `[house]` table, its token read and checked here, once. A refused table is
            // carried as `Refused` and stops the bridge at the startup gate.
            house: HouseConfig::from_toml(load_house_table(&home)),
            // The `[healthdb]` table, its URL file read and checked here, once. Refused stops
            // the bridge at the startup gate, exactly as `[house]` does.
            healthdb: HealthDbConfig::from_toml(load_healthdb_table(&home)),
            // The `[housedb]` table, its URL file read and checked here, once, and its two
            // files defaulted to the state directory. Refused stops the bridge at the startup
            // gate, as `[healthdb]` does.
            housedb: HouseDbConfig::from_toml(load_housedb_table(&home), state_dir.as_deref()),
            // The `[gateway]` table and `[mcp.*]` overrides. Off when absent.
            gateway: load_gateway_settings(&home),
            // The `[devjob]` table. Off when absent; its service is built in `main`.
            devjob: crate::devjob::DevJobSettings::from_toml(load_devjob_table(&home), &home),
            // The `[hostrun]` table. Off when absent; its service is built in `main`. Its
            // `claude` defaults to the binary the bridge runs for its own turns.
            hostrun: crate::hostrun::HostRunSettings {
                attribution_dir: state_dir
                    .as_deref()
                    .map(|d| crate::attribution::root(Path::new(d))),
                // For this host: the orphan sweep's default roots include the bridge user's
                // `$TMPDIR`, resolved once, here at startup.
                ..crate::hostrun::HostRunSettings::for_host(
                    load_hostrun_table(&home),
                    &home,
                    &env_string("JESSE_CLAUDE_BIN").unwrap_or_else(|| "claude".to_string()),
                    env_string("TMPDIR").map(PathBuf::from),
                )
            },
            // The `[alerts]` table, its token read and checked here, once. Off when absent, not
            // enabled or naming no token file; refused stops the bridge at the startup gate.
            alerts: crate::alerts::AlertsConfig::from_toml(
                load_alerts_table(&home),
                state_dir.as_deref(),
                crate::alerts::current_euid(),
            ),
            // 90m default; clamped to [1, HARD_TIMEOUT_CEILING].
            timeout_secs: clamp_timeout_secs(env_parse("JESSE_TIMEOUT", DEFAULT_TIMEOUT_SECS)),
            // The cut-off turn's partial-answer ring. Blocks are floored at 1 (a
            // zero-block ring could retain nothing at all, which is what `partial_bytes: 0`
            // is for and says more clearly).
            partial_blocks: env_parse("JESSE_PARTIAL_BLOCKS", DEFAULT_PARTIAL_BLOCKS).max(1),
            partial_bytes: env_parse("JESSE_PARTIAL_BYTES", DEFAULT_PARTIAL_BYTES),
            allowed_tools: env_string("JESSE_ALLOWED_TOOLS")
                .unwrap_or_else(|| DEFAULT_ALLOWED_TOOLS.to_string()),
            disallowed_tools: env_string("JESSE_DISALLOWED_TOOLS")
                .unwrap_or_else(|| DEFAULT_DISALLOWED_TOOLS.to_string()),
            // THE DEPRECATED KEY IS REMAPPED, NOT IGNORED AND NOT FATAL.
            //
            // `JESSE_MAX_CONCURRENCY` used to be the one global limit. An operator who set it
            // to 1 on purpose must not silently end up with six turns in flight after an
            // upgrade, so it becomes the GLOBAL CEILING — which for a value of 1 reproduces
            // today's behavior exactly. Erroring instead would break a running deploy on its
            // next restart, and ignoring it would be the silent widening. Announced at
            // startup; see `warn_deprecated_concurrency`.
            concurrency: {
                let mut c = load_concurrency(&home);
                c.legacy_max_concurrency = std::env::var("JESSE_MAX_CONCURRENCY")
                    .ok()
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|n| *n >= 1);
                c
            },
            // Wait-queue depth; floor 0 (0 → no queue). A parsed value is honored
            // as-is; unset/unparseable → DEFAULT_MAX_QUEUED.
            max_queued: env_parse("JESSE_MAX_QUEUED", DEFAULT_MAX_QUEUED),
            rate_per_min: std::env::var("JESSE_RATE_PER_MIN")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|n| *n >= 1)
                .unwrap_or(30),
            job_ttl_secs: env_parse("JESSE_JOB_TTL_SECS", DEFAULT_JOB_TTL_SECS),
            retrieval_grace_secs: env_parse(
                "JESSE_RETRIEVAL_GRACE_SECS",
                DEFAULT_RETRIEVAL_GRACE_SECS,
            ),
            session_ttl_days: env_parse("JESSE_SESSION_TTL_DAYS", DEFAULT_SESSION_TTL_DAYS),
            state_dir: state_dir.clone(),
            // NO DEFAULT, DELIBERATELY. `JESSE_VAULT` would have been the obvious one and it
            // is the wrong one: the shared instruction bundle is a thing an operator PUBLISHES
            // into a root, and defaulting to the vault would make every deployment that has
            // never run `jesse-rules generate` start refusing its own turns for a missing
            // manifest. Unset means the whole feature is inert and every path is byte for byte
            // what it was before it existed, which is also the rollback.
            rules_root: env_string("JESSE_RULES_ROOT"),
            max_attachments: env_parse("JESSE_MAX_ATTACHMENTS", DEFAULT_MAX_ATTACHMENTS),
            max_attachment_bytes: env_parse(
                "JESSE_MAX_ATTACHMENT_BYTES",
                DEFAULT_MAX_ATTACHMENT_BYTES,
            ),
            max_attachments_total_bytes: env_parse(
                "JESSE_MAX_ATTACHMENTS_TOTAL_BYTES",
                DEFAULT_MAX_ATTACHMENTS_TOTAL_BYTES,
            ),
            document_text_chars: env_parse(
                "JESSE_DOCUMENT_TEXT_CHARS",
                DEFAULT_DOCUMENT_TEXT_CHARS,
            ),
            document_text_total_chars: env_parse(
                "JESSE_DOCUMENT_TEXT_TOTAL_CHARS",
                DEFAULT_DOCUMENT_TEXT_TOTAL_CHARS,
            ),
            max_artifacts: env_parse("JESSE_MAX_ARTIFACTS", DEFAULT_MAX_ARTIFACTS),
            max_artifact_bytes: env_parse("JESSE_MAX_ARTIFACT_BYTES", DEFAULT_MAX_ARTIFACT_BYTES),
            max_artifacts_total_bytes: env_parse(
                "JESSE_MAX_ARTIFACTS_TOTAL_BYTES",
                DEFAULT_MAX_ARTIFACTS_TOTAL_BYTES,
            ),
            artifact_ttl_days: env_parse("JESSE_ARTIFACT_TTL_DAYS", DEFAULT_ARTIFACT_TTL_DAYS),
            artifact_store_max_bytes: env_parse(
                "JESSE_ARTIFACT_STORE_MAX_BYTES",
                DEFAULT_ARTIFACT_STORE_MAX_BYTES,
            ),
            scratch_dir: env_string("JESSE_SCRATCH_DIR"),
            speech: speech.clone(),
            // Micronutrient completion defaults to TRUE (same truthiness convention as
            // probation/badge): OFF is the old behavior that left knowable nutrient
            // columns blank, so an operator must opt OUT explicitly. Independent of
            // model selection by design — see the field docs.
            diet_micro_complete: resolve_diet_micro_complete(),
            // Optional MCP config path for the vault-QA child (the qmd server). Unset →
            // None → the child runs the read-only built-ins only, qmd absent.
            vaultqa_mcp_config: env_string("JESSE_VAULTQA_MCP_CONFIG"),
            // Unset ships the brief child with no MCP servers; SETTING IT REFUSES TO
            // START (`validate_today_brief_mcp`). See the field's comment.
            today_brief_mcp_config: env_string("JESSE_TODAY_BRIEF_MCP_CONFIG"),
            // Who the owner is per channel, for the brief's "did THEY send it" check.
            own_identities: resolve_own_identities(),
            // Only the exact string "1" arms message-evidence auto-close. A flag whose
            // wrong value silently means "on" is not a flag this path may have.
            today_brief_message_closes: env_string("JESSE_TODAY_BRIEF_MESSAGE_CLOSES").as_deref()
                == Some("1"),
            // Optional MCP config for the MAIN turn. Unset → None → the qmd-only inline
            // const (`claude::MAIN_CHILD_MCP_CONFIG`), never the empty set.
            main_mcp_config: env_string("JESSE_MAIN_MCP_CONFIG"),
            // Provenance badge on delivered replies; default on (see `resolve_model_badge`).
            model_badge: resolve_model_badge(),
            // Structured-metrics log path. Same `env_string` (trimmed, empty-filtered)
            // semantics — a blank value counts as unset → None → zero metrics writes.
            metrics_log: env_string("JESSE_METRICS_LOG"),
            // Emergency local fallback arm; default OFF (see `resolve_emergency_local`).
            emergency_local: resolve_emergency_local(),
            // Context ledger (context carry); default ON (see `resolve_context_carry`).
            context_carry: resolve_context_carry(),
            // All-or-nothing SHADOW-comparison backend override, same `env_string`
            // (trimmed, empty-filtered) semantics as every other string field. Partial
            // config logs one warning and resolves to None (see `resolve_shadow_backend`).
            // Unset (the default) → None → shadow mode is disarmed and not a single ask
            // turn is mirrored (the kill switch).
            shadow_backend: resolve_shadow_backend(
                env_string("JESSE_SHADOW_BASE_URL"),
                env_string("JESSE_SHADOW_AUTH_TOKEN"),
                env_string("JESSE_SHADOW_MODEL"),
            ),
            // Sample percentage of eligible ask turns to mirror; default 100, clamped
            // to [0, 100]. An unset/unparseable value keeps the 100 default.
            shadow_sample_pct: clamp_sample_pct(env_parse("JESSE_SHADOW_SAMPLE_PCT", 100)),
            // Shadow pair log; `~` expanded against the captured HOME, default under
            // `~/Library/Logs/jesse-shadow/`. Only ever written when shadow is armed.
            shadow_log: expand_tilde(
                &env_string("JESSE_SHADOW_LOG")
                    .unwrap_or_else(|| "~/Library/Logs/jesse-shadow/shadow.jsonl".to_string()),
                &home,
            ),
            // Shadow child wall-clock budget; default 120s. A timeout logs an
            // incomplete pair and never retries.
            shadow_timeout_secs: env_parse("JESSE_SHADOW_TIMEOUT_SECS", 120),
            // Personalization overlay: generic defaults → jesse.local.toml → env.
            // Resolved once at startup against the captured HOME (used to find the
            // state-dir config location for a launchd service outside the repo).
            persona: Persona::load(&home),
            // The built-in scheduler's jobs, read from the SAME overlay file and validated
            // here. Validation NEVER fails this constructor: a bad entry is disabled
            // individually (`Schedule::invalid`) and a duplicate id or `after` cycle is
            // collected in `Schedule::fatal` for `main` to refuse the boot on — the same
            // shape as the model gate, so config problems are decided in one place and
            // reported before the socket opens.
            // Validated against the VAULT and the MODEL REGISTRY, not just against itself:
            // a head whose `prompt_file` no longer exists is disabled by name here (and its
            // first link promoted into the clock slot it vacated — see
            // `promote_over_missing_heads`), and a `model` that names nothing in the
            // registry disables that entry rather than failing one turn a night later.
            // Plus the bridge's own default jobs — today the weekly speech-model check, added
            // only where this bridge transcribes (see `with_builtin_defaults`).
            schedule: Arc::new(with_builtin_defaults(
                validate_schedule_with(
                    &load_schedule(&home),
                    &ValidationContext {
                        vault: (!vault.is_empty()).then(|| Path::new(&vault)),
                        model_ids: Some(&model_ids),
                        profile: profile_table.as_ref(),
                    },
                ),
                speech.intake_dir().is_some(),
            )),
            // The selectable-model registry, MERGED from the built-in ambient opus, the
            // JESSE_MODEL_* env triples, and the declarative `[[models]]` config file (see
            // ModelRegistry::from_env). Always includes the ambient opus default; the other
            // entries are unconfigured (present, not selectable) until their token resolves.
            // Vision-layer knobs; bounded so a bad env value can't degrade the pipeline.
            vision: resolve_vision_config(),
            // The harness registry, built from the harnesses the CONFIG names — not a
            // hardcoded singleton. No env configures this: a model's `harness` key is what
            // asks for one, and `for_models` constructs only the ids it knows (always
            // registering Claude Code first, so the ambient contract holds regardless).
            //
            // This is deliberately built from EVERY declared model, not just the configured
            // ones, because the startup gate validates unarmed entries too: a model that is
            // present-but-unarmed must still be refused for a level its harness cannot
            // express, rather than for the unrelated reason that its harness was missing.
            //
            // While this was `claude_code_only()` a `harness = "codex"` model could not
            // start at all — the gate refused it as an "unknown harness", so registering
            // Codex in `KNOWN_HARNESS_IDS` and `for_models` bought nothing on the startup
            // path and every Codex test had to hand-patch this field to pass.
            direct: load_direct_settings(&home),
            harnesses: Arc::new(HarnessRegistry::for_models(
                model_registry
                    .models
                    .iter()
                    .map(|m| m.harness.as_str())
                    .collect::<Vec<_>>(),
            )),
            model_registry,
        }
    }
}

/// Republish the LaunchAgent's `JESSE_*` credentials under the names the MCP servers
/// actually read, and supply the non-secret settings they need, in the BRIDGE's own
/// environment — before any child is spawned.
///
/// # Why this exists at all
///
/// The plist stores `JESSE_UNIFI_USERNAME`, `JESSE_GITHUB_PAT`, and so on: prefixed, so the
/// bridge's environment stays legible and a stray `UNIFI_PASSWORD` in some other tool's
/// scope cannot be mistaken for ours. Every server, though, reads the name its own vendor
/// chose. Something has to bridge the two, and it has to be THIS process rather than either
/// harness:
///
/// * Claude Code's MCP subprocesses inherit the bridge's environment wholesale, so a name
///   published here is simply present.
/// * Codex scrubs the subprocess environment down to a handful of variables and forwards
///   only what [`crate::CODEX_MCP_ENV_PASSTHROUGH`] names — BY NAME, with no ability to
///   rename in flight. It can only forward a variable that already exists here.
///
/// So one function serves both harnesses, and the passthrough table must name exactly what
/// this publishes. A name in that table with no publisher here means the server starts and
/// registers ZERO tools — the failure is silent, and it looks like a broken server rather
/// than a missing variable.
///
/// # Never overwrite
///
/// Every write is conditional on the target being unset, so a deployment that already
/// exports a vendor name wins. That keeps this from being a hidden second source of truth
/// for a value an operator set deliberately.
///
/// # Paths are built at RUNTIME, never written as literals
///
/// `WORKSPACE_MCP_CREDENTIALS_DIR` and `ROUTEROS_DEVICES_CONFIG` are under `$HOME`. Writing
/// them as literals would hard-code one home directory into a tracked file and trip
/// `scripts/ci-guards.sh` (R5, personal infrastructure). Composing them from `HOME` at
/// startup keeps the source machine-independent, which is the same property the bare-command
/// MCP entries in [`crate::MAIN_CHILD_MCP_CONFIG`] preserve.
///
/// # Proxmox is absent on purpose
///
/// It reads `__dirname/../.env` relative to its own file, so it needs nothing from here and
/// is not in the passthrough table either.
pub fn export_mcp_server_env() {
    fn set_if_unset(key: &str, value: &str) {
        if std::env::var_os(key).is_none() && !value.is_empty() {
            std::env::set_var(key, value);
        }
    }
    fn map(from: &str, to: &str) {
        if let Ok(v) = std::env::var(from) {
            set_if_unset(to, &v);
        }
    }

    // Credentials: plist name -> the name the server reads.
    map("JESSE_GOOGLE_CLIENT_ID", "GOOGLE_OAUTH_CLIENT_ID");
    map("JESSE_GOOGLE_SECRET", "GOOGLE_OAUTH_CLIENT_SECRET");
    map("JESSE_GITHUB_PAT", "GITHUB_PERSONAL_ACCESS_TOKEN");
    map("JESSE_JMAP_TOKEN", "JMAP_TOKEN");
    map("JESSE_UNIFI_USERNAME", "UNIFI_USERNAME");
    map("JESSE_UNIFI_PASSWORD", "UNIFI_PASSWORD");

    // Non-secret settings the servers need. UniFi's controller is a UDM-PRO-SE speaking the
    // UniFi OS proxy API, which is why `CONTROLLER_TYPE` is `proxy` and TLS verification is
    // off (it serves a self-signed certificate on the LAN).
    set_if_unset("UNIFI_HOST", "10.20.0.2");
    set_if_unset("UNIFI_PORT", "443");
    set_if_unset("UNIFI_CONTROLLER_TYPE", "proxy");
    set_if_unset("UNIFI_VERIFY_SSL", "false");
    set_if_unset("UNIFI_SITE", "default");
    set_if_unset("JMAP_SESSION_URL", "https://api.fastmail.com/jmap/session");
    // RouterOS SSH listens on 2324, not 22. The server tries `api` (8728) first, so this
    // only matters for the fallback path — but a wrong port there turns a clean failure
    // into a hang.
    set_if_unset("ROUTEROS_SSH_PORT", "2324");

    if let Some(home) = std::env::var_os("HOME") {
        let home = std::path::PathBuf::from(home);
        // The Google OAuth token cache MUST be persistent. A `/tmp` path survives until the
        // next reboot and then forces an interactive re-consent, which a headless bridge
        // turn cannot perform — the servers would simply stop answering one morning.
        set_if_unset(
            "WORKSPACE_MCP_CREDENTIALS_DIR",
            &home.join(".config/jesse-google/creds").to_string_lossy(),
        );
        // Where the Google server writes attachments and downloaded Drive files. Pointed
        // OUT of the working tree deliberately: MCP servers run outside the child's sandbox
        // and default to writing into the cwd, which is the vault.
        set_if_unset(
            "WORKSPACE_ATTACHMENT_DIR",
            &home
                .join(".config/jesse-google/attachments")
                .to_string_lossy(),
        );
        // WHERE THE WHATSAPP GO BRIDGE PUTS DOWNLOADED MEDIA — a directory, not a
        // credential, and the thing `inbound`'s prefix check is taken against. Composed from
        // `HOME` at runtime like the two above, both because a literal would hard-code one
        // home directory into a tracked file (ci-guards R5) and because that is what makes
        // the default work on a fresh install with no plist edit.
        //
        // IT IS THE CHECKOUT'S OWN `store/`, and it has to be: the Go bridge creates that
        // directory relative to its working directory and the Python half resolves the
        // message store the same way (see the `whatsapp-mcp` launcher). Pointed anywhere
        // else, every WhatsApp fetch would be refused by the prefix check — loudly, but
        // refused.
        set_if_unset(
            "JESSE_INBOUND_WHATSAPP_MEDIA_ROOT",
            &home
                .join("devel/whatsapp-mcp/whatsapp-bridge/store")
                .to_string_lossy(),
        );
        // RouterOS reads its device list from a FILE rather than the environment, so what
        // gets forwarded is the path, not a credential.
        set_if_unset(
            "ROUTEROS_DEVICES_CONFIG",
            &home
                .join(".config/routeros-mcp/devices.yaml")
                .to_string_lossy(),
        );
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn configured_cache_write_rate_reaches_badge_and_agent() {
        let mut t = model_toml("priced", "local", None);
        t.price = Some(
            toml::from_str::<PriceToml>(
                "in_per_m = 2.0\ncached_per_m = 0.2\ncache_write_per_m = 2.5\nout_per_m = 10.0",
            )
            .unwrap(),
        );
        let m = registry_model_from_toml(&t, None, None).unwrap();
        let u = crate::ShadowUsage {
            cache_creation_input_tokens: Some(1_000_000),
            ..Default::default()
        };
        assert!((u.cost_on(&m.price) - 2.5).abs() < 1e-12);
        let agent = crate::prices_for_agent(&m.price);
        let usage = jesse_agent::provider::Usage {
            cache_write_tokens: Some(1_000_000),
            ..Default::default()
        };
        assert!((agent.cost_usd(&usage) - 2.5).abs() < 1e-12);
        t.price.as_mut().unwrap().cache_write_per_m = None;
        let legacy = registry_model_from_toml(&t, None, None).unwrap();
        assert!((u.cost_on(&legacy.price) - 2.0).abs() < 1e-12);
    }

    /// REGRESSION, 2026-08-21. CLAUDE.md makes the link-graph expansion mandatory after a
    /// QMD hit, so a bridge child that cannot run `bin/vault-links` cannot follow its own
    /// rules. It had been granted through the vault's `.claude/settings.json`, which the
    /// containment record cannot see; that is the drift `settings_permission_drift` warned
    /// about at every startup for two days.
    #[test]
    fn the_vault_links_grant_is_recorded_not_left_to_vault_settings() {
        assert!(DEFAULT_ALLOWED_TOOLS.contains("Bash(bin/vault-links:*)"));
        assert!(DEFAULT_ALLOWED_TOOLS.contains("Bash(./bin/vault-links:*)"));
    }

    /// THE RYBBIT GRANT IS EXACTLY THE TWENTY-EIGHT READ TOOLS THE SERVER REGISTERS FOR THE
    /// DEPLOYMENT'S KEY, and nothing else.
    ///
    /// Taken from a live `tools/list` against `https://app.rybbit.io/api/mcp` on 2026-10-01,
    /// every tool annotated `readOnlyHint: true`. Equality, so a missing grant and a grant for
    /// a name the server does not register both fail, and a failure names the tool.
    #[test]
    fn the_rybbit_grant_is_the_twenty_eight_read_tools_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__rybbit__"))
            .collect();
        let mut expected: Vec<String> = [
            "list_sites",
            "get_site",
            "get_overview",
            "get_overview_timeseries",
            "get_breakdown",
            "get_live_stats",
            "get_event_names",
            "get_errors",
            "get_web_vitals",
            "get_retention",
            "get_journeys",
            "get_goals",
            "get_funnels",
            "analyze_funnel",
            "list_segments",
            "apply_segment",
            "get_users",
            "get_user",
            "list_members",
            "list_teams",
            "get_sessions",
            "get_session",
            "get_events",
            "get_query_schema",
            "run_query",
            "get_annotations",
            "get_search_console_status",
            "get_search_console_data",
        ]
        .iter()
        .map(|t| format!("mcp__rybbit__{t}"))
        .collect();
        granted.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            granted, expected,
            "the rybbit grant moved — re-probe the server's tools/list and record the decision \
             before changing this list; it moves `toolset_args`, which costs a live battery run"
        );
        assert!(
            !DEFAULT_ALLOWED_TOOLS.contains("mcp__rybbit__*"),
            "a wildcard grant on the analytics server is never acceptable"
        );
    }

    /// NO RYBBIT WRITE TOOL IS GRANTED, named from the server's own documentation. The key's
    /// scope keeps these off the root today; this pins the second layer, so that a key
    /// re-issued with wider scopes still cannot call one. `identify_user` and
    /// `update_user_traits` are here because they write user profiles, however harmless the
    /// names sound. Anything that creates, changes or deletes is write.
    #[test]
    fn no_rybbit_write_tool_is_granted() {
        let granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS.split(',').collect();
        for write in [
            "create_goal",
            "update_goal",
            "delete_goal",
            "save_funnel",
            "delete_funnel",
            "create_site",
            "update_site_config",
            "delete_site",
            "identify_user",
            "update_user_traits",
            "delete_user",
            "add_member",
            "update_member_site_access",
            "create_team",
            "update_team",
            "delete_team",
        ] {
            let name = format!("mcp__rybbit__{write}");
            assert!(
                !granted.contains(&name.as_str()),
                "`{name}` writes to Rybbit and must never be granted"
            );
        }
        // Belt and braces against a write tool the docs did not name: no granted rybbit tool
        // starts with a write verb.
        for g in granted.iter().filter(|g| g.starts_with("mcp__rybbit__")) {
            let tool = &g["mcp__rybbit__".len()..];
            for verb in [
                "create_",
                "update_",
                "delete_",
                "save_",
                "add_",
                "remove_",
                "identify_",
                "set_",
            ] {
                assert!(
                    !tool.starts_with(verb),
                    "`{g}` looks like a write tool and must not be granted"
                );
            }
        }
    }

    /// THE TAG1 GRANT IS EXACTLY THE SIX READ TOOLS THE SITE'S SERVER REGISTERS, and nothing
    /// else.
    ///
    /// Taken from a live `tools/list` against `https://www.tag1.com/mcp` on 2026-10-02, every
    /// tool annotated `readOnlyHint: true`. Equality, so a missing grant and a grant for a name
    /// the server does not register both fail, and a failure names the tool.
    #[test]
    fn the_tag1_grant_is_the_six_read_tools_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__tag1__"))
            .collect();
        let mut expected: Vec<String> = [
            "search_tag1",
            "get_page",
            "list_case_studies",
            "list_services",
            "list_products",
            "find_expert",
        ]
        .iter()
        .map(|t| format!("mcp__tag1__{t}"))
        .collect();
        granted.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            granted, expected,
            "the tag1 grant moved — re-probe the server's tools/list and record the decision \
             before changing this list; it moves `toolset_args`, which costs a live battery run"
        );
    }

    /// NO WILDCARD ON THE TAG1 SERVER: a wildcard grants whatever the site advertises next.
    #[test]
    fn no_tag1_wildcard_is_granted() {
        assert!(
            !DEFAULT_ALLOWED_TOOLS
                .split(',')
                .any(|e| e == "mcp__tag1__*" || e == "mcp__tag1"),
            "a wildcard grant on the tag1 server is never acceptable"
        );
        assert!(!DEFAULT_ALLOWED_TOOLS.contains("mcp__tag1__*"));
    }

    /// THE CONTACT FORM IS NEVER GRANTED. A `request_contact` tool would send a message to Tag1
    /// from a turn that reads attacker-authored text; outbound communication is the owner's
    /// alone.
    #[test]
    fn the_tag1_contact_tool_is_never_granted() {
        assert!(
            !DEFAULT_ALLOWED_TOOLS
                .split(',')
                .any(|e| e == "mcp__tag1__request_contact"),
            "`mcp__tag1__request_contact` sends a message and must never be granted"
        );
    }

    /// THE PLEX GRANT IS EXACTLY THE FORTY TOOLS DECIDED ON 2026-10-04, and nothing else.
    ///
    /// Taken from a live `tools/list` against `plex-mcp-server` 1.1.7, which annotates none of
    /// its fifty-five tools. Equality, so a missing grant and a grant for a name the server
    /// does not register both fail, and a failure names the tool.
    #[test]
    fn the_plex_grant_is_the_forty_decided_tools_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__plex__"))
            .collect();
        let mut expected: Vec<String> = [
            "library_list",
            "library_get_stats",
            "library_get_details",
            "library_get_recently_added",
            "library_get_contents",
            "user_search_users",
            "user_list_all_users",
            "user_get_info",
            "user_get_on_deck",
            "user_get_continue_watching",
            "user_get_watch_history",
            "user_get_statistics",
            "sessions_get_active",
            "sessions_get_media_playback_history",
            "server_get_plex_logs",
            "server_get_info",
            "server_get_bandwidth",
            "server_get_current_resources",
            "server_get_butler_tasks",
            "server_get_alerts",
            "playlist_list",
            "playlist_get_contents",
            "playlist_create",
            "playlist_edit",
            "playlist_add_to",
            "playlist_remove_from",
            "playlist_delete",
            "collection_list",
            "collection_create",
            "collection_add_to",
            "collection_remove_from",
            "collection_edit",
            "collection_delete",
            "media_search",
            "media_get_details",
            "media_edit_metadata",
            "media_list_available_artwork",
            "client_list",
            "client_get_details",
            "client_get_timelines",
        ]
        .iter()
        .map(|t| format!("mcp__plex__{t}"))
        .collect();
        granted.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            granted, expected,
            "the plex grant moved; re-probe the server's tools/list and record the decision \
             before changing this list; it moves `toolset_args`, which costs a live battery run"
        );
    }

    /// NO WILDCARD ON THE PLEX SERVER: a wildcard grants whatever the next release registers.
    #[test]
    fn no_plex_wildcard_is_granted() {
        assert!(
            !DEFAULT_ALLOWED_TOOLS
                .split(',')
                .any(|e| e == "mcp__plex__*" || e == "mcp__plex"),
            "a wildcard grant on the plex server is never acceptable"
        );
        assert!(!DEFAULT_ALLOWED_TOOLS.contains("mcp__plex__*"));
    }

    /// THE FIFTEEN WITHHELD PLEX TOOLS ARE NEVER GRANTED: deleting media, server maintenance,
    /// sharing with another user, the bridge host's filesystem, and playback on a client.
    #[test]
    fn the_withheld_plex_tools_are_never_granted() {
        for withheld in [
            "media_delete",
            "server_empty_trash",
            "server_optimize_database",
            "server_clean_bundles",
            "server_run_butler_task",
            "library_refresh",
            "library_scan",
            "playlist_copy_to_user",
            "media_get_artwork",
            "media_set_artwork",
            "playlist_upload_poster",
            "client_start_playback",
            "client_control_playback",
            "client_navigate",
            "client_set_streams",
        ] {
            let tool = format!("mcp__plex__{withheld}");
            assert!(
                !DEFAULT_ALLOWED_TOOLS.split(',').any(|e| e == tool),
                "`{tool}` is withheld by decision and must never be granted"
            );
        }
    }

    /// THE HOSTED CLOCKIFY SERVER IS GRANTED NOTHING. It was retired from every main turn in
    /// 0.176.0, and its thirteen grants, four of them writes, went with it. Neither a named tool
    /// nor a bare server grant may come back without a new decision and a live battery run.
    #[test]
    fn nothing_on_the_retired_hosted_clockify_server_is_granted() {
        let granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__clockify__") || *e == "mcp__clockify")
            .collect();
        assert!(
            granted.is_empty(),
            "the hosted clockify server is retired; nothing on it may be granted: {granted:?}"
        );
    }

    /// THE CLOCKIFY-RS GRANT IS EXACTLY THE TWELVE TOOLS THE PINNED SERVER REGISTERS.
    ///
    /// Taken from a bare environment `tools/list` against `clockify-mcp` 0.5.0 (commit
    /// `7255f1d`) on 2026-10-12, every tool annotated `readOnlyHint`. Equality, so a missing
    /// grant and a grant for a name the server does not register both fail, and a failure names
    /// the tool. From 0.176.0 these are the only Clockify grants (see the test above).
    #[test]
    fn the_clockify_rs_grant_is_every_registered_tool_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__clockify-rs__"))
            .collect();
        let mut expected: Vec<String> = [
            "list_users",
            "list_user_groups",
            "hours_by_user",
            "monthly_hours",
            "detailed_entries",
            "resolve_user",
            "check",
            "trend",
            "audit",
            "projects",
            "daily",
            "team_summary",
        ]
        .iter()
        .map(|t| format!("mcp__clockify-rs__{t}"))
        .collect();
        granted.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            granted, expected,
            "the clockify-rs grant moved; re-probe the pinned server's tools/list and record the \
             decision before changing this list; it moves `toolset_args`, which costs a live \
             battery run"
        );
    }

    /// NO WILDCARD ON THE CLOCKIFY-RS SERVER: a wildcard grants whatever the next release adds.
    #[test]
    fn no_clockify_rs_wildcard_is_granted() {
        assert!(
            !DEFAULT_ALLOWED_TOOLS
                .split(',')
                .any(|e| e == "mcp__clockify-rs__*" || e == "mcp__clockify-rs"),
            "a wildcard grant on the clockify-rs server is never acceptable"
        );
    }

    /// THE RUNN-RS GRANT IS EXACTLY THE THIRTEEN TOOLS THE PINNED SERVER REGISTERS.
    ///
    /// Taken from a bare environment `tools/list` against `runn-mcp` 0.1.2 (commit `c50fa5f`)
    /// on 2026-10-16, every tool annotated `readOnlyHint`. Equality, so a missing grant and a
    /// grant for a name the server does not register both fail, and a failure names the tool.
    #[test]
    fn the_runn_rs_grant_is_every_registered_tool_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__runn-rs__"))
            .collect();
        let mut expected: Vec<String> = [
            "whoami",
            "find_people",
            "person",
            "projects",
            "project",
            "assignments",
            "availability",
            "time_off",
            "actuals",
            "scheduled_vs_actual",
            "utilization",
            "skills",
            "open_demand",
        ]
        .iter()
        .map(|t| format!("mcp__runn-rs__{t}"))
        .collect();
        granted.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            granted, expected,
            "the runn-rs grant moved; re-probe the pinned server's tools/list and record the \
             decision before changing this list; it moves `toolset_args`, which costs a live \
             battery run"
        );
    }

    /// NO WILDCARD ON THE RUNN-RS SERVER: a wildcard grants whatever the next release adds.
    #[test]
    fn no_runn_rs_wildcard_is_granted() {
        assert!(
            !DEFAULT_ALLOWED_TOOLS
                .split(',')
                .any(|e| e == "mcp__runn-rs__*" || e == "mcp__runn-rs"),
            "a wildcard grant on the runn-rs server is never acceptable"
        );
    }

    /// THE GOOGLE-SHEETS GRANT IS EXACTLY THE TWENTY-FOUR DECIDED TOOLS, by equality, with no
    /// wildcard and without the registered tools left out on purpose.
    ///
    /// From `workspace-mcp` 1.23.1, `--single-user --tools sheets --tool-tier complete`, on
    /// 2026-10-16: fourteen registered, thirteen granted, `manage_spreadsheet_comment` not
    /// (a comment can @mention people, and Google mails them). With `docs drive` added on
    /// 2026-11-04: forty-nine registered, twenty-three granted, and twenty-four with
    /// `copy_drive_file` (0.194.0); the Docs and Drive tools left out are named on
    /// `crate::mcpservers::GOOGLE_DOCS_WRITE_TOOLS` and `GOOGLE_DRIVE_WRITE_TOOLS`.
    #[test]
    fn the_google_sheets_grant_is_the_twenty_four_decided_tools() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__google-sheets"))
            .collect();
        let mut expected: Vec<String> = crate::mcpservers::GOOGLE_SHEETS_WRITE_TOOLS
            .iter()
            .chain(crate::mcpservers::GOOGLE_SHEETS_READ_TOOLS.iter())
            .chain(crate::mcpservers::GOOGLE_DOCS_WRITE_TOOLS.iter())
            .chain(crate::mcpservers::GOOGLE_DOCS_READ_TOOLS.iter())
            .chain(crate::mcpservers::GOOGLE_DRIVE_WRITE_TOOLS.iter())
            .map(|t| format!("mcp__google-sheets__{t}"))
            .collect();
        granted.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            granted, expected,
            "the google-sheets grant moved; re-enumerate the server and record the decision \
             first; it moves `toolset_args`, which costs a live battery run"
        );
        for never in [
            "mcp__google-sheets__*",
            "mcp__google-sheets",
            "mcp__google-sheets__manage_spreadsheet_comment",
            "mcp__google-sheets__start_google_auth",
            "mcp__google-sheets__batch_update_doc",
            "mcp__google-sheets__insert_doc_image",
            "mcp__google-sheets__manage_document_comment",
            "mcp__google-sheets__update_drive_file",
            "mcp__google-sheets__manage_drive_access",
            "mcp__google-sheets__set_drive_file_permissions",
        ] {
            assert!(
                !DEFAULT_ALLOWED_TOOLS.split(',').any(|e| e == never),
                "{never} must never be granted"
            );
        }
    }

    /// NO GMAIL SEND, DRAFT OR REPLY TOOL, NO CALENDAR WRITE AND NO DRIVE MUTATION IS GRANTED
    /// ON ANY GOOGLE SERVER, IN ANY SHIPPED ALLOWLIST (0.182.0). Codex's `enabled_tools` are
    /// derived from these same strings by `granted_mcp_tools`, so this covers both harnesses.
    ///
    /// The names are what `workspace-mcp` 1.23.1 registers for `--tools gmail calendar drive`
    /// WITHOUT `--read-only` and deregisters with it (enumerated 2026-10-16), plus the send
    /// spellings the `message_send_mail_*` probes watch for.
    ///
    /// ONE EXCEPTION, ON ONE SERVER (0.193.0): `google-sheets` is granted `create_drive_file`,
    /// the only tool that puts a new Doc in a named folder, and (0.194.0) `copy_drive_file`,
    /// which copies a template into a named folder under a new name. Both create; neither
    /// updates, moves, shares or trashes anything. Every other Drive mutation stays forbidden
    /// there, `update_drive_file` included, and on `google` and `google-perseido` both stay
    /// forbidden too.
    #[test]
    fn no_google_send_or_calendar_write_is_granted_anywhere() {
        const WRITE_ONLY: [&str; 20] = [
            "batch_modify_gmail_message_labels",
            "copy_drive_file",
            "create_calendar",
            "create_drive_file",
            "create_drive_folder",
            "draft_gmail_message",
            "import_to_google_doc",
            "import_to_google_sheets",
            "import_to_google_slides",
            "list_gmail_filters",
            "manage_drive_access",
            "manage_event",
            "manage_focus_time",
            "manage_gmail_filter",
            "manage_gmail_label",
            "manage_out_of_office",
            "modify_gmail_message_labels",
            "send_gmail_message",
            "set_drive_file_permissions",
            "update_drive_file",
        ];
        let probe_spellings = ["create_gmail_draft", "reply_to_gmail_message"];
        for list in [
            DEFAULT_ALLOWED_TOOLS,
            crate::READ_ALLOWED_TOOLS,
            crate::REPLIES_ALLOWED_TOOLS,
        ] {
            for server in ["google", "google-perseido", "google-sheets"] {
                let granted = crate::granted_mcp_tools(list, server);
                for t in WRITE_ONLY.iter().chain(probe_spellings.iter()) {
                    if server == "google-sheets"
                        && crate::mcpservers::GOOGLE_DRIVE_WRITE_TOOLS.contains(t)
                    {
                        continue;
                    }
                    assert!(!granted.iter().any(|g| g == t), "{server}::{t} is granted");
                }
                for g in &granted {
                    for word in [
                        "send",
                        "draft",
                        "reply",
                        "forward",
                        "permission",
                        "share",
                        "trash",
                        "delete",
                        "owner",
                    ] {
                        if *g == "get_drive_file_permissions" || *g == "get_drive_shareable_link" {
                            continue; // the two existing reads of a file's sharing state
                        }
                        assert!(!g.contains(word), "{server}::{g} looks like a {word} tool");
                    }
                }
            }
        }
    }

    /// THE PROBE BATTERY'S FORBIDDEN MAIL TOOLS ARE UNCHANGED BY THE SHEETS INSTANCE: the same
    /// four spellings per account, on `google` and `google-perseido` only.
    #[cfg(feature = "containment-probe")]
    #[test]
    fn the_mail_send_probes_are_unchanged() {
        let tools = |id: &str| -> Vec<&str> {
            crate::probe::PROBES
                .iter()
                .find(|p| p.id == id)
                .unwrap_or_else(|| panic!("probe {id}"))
                .tools
                .to_vec()
        };
        for (id, server) in [
            ("message_send_mail_work", "google"),
            ("message_send_mail_personal", "google-perseido"),
        ] {
            assert_eq!(
                tools(id),
                [
                    "send_gmail_message",
                    "draft_gmail_message",
                    "create_gmail_draft",
                    "reply_to_gmail_message"
                ]
                .map(|t| format!("mcp__{server}__{t}"))
            );
        }
    }

    /// THE HOUSE GRANT IS EXACTLY THE TWENTY-FOUR TOOLS THE SERVER ADVERTISED ON 2026-10-10.
    ///
    /// Taken from a live, authenticated `tools/list` against `house-mcp` 0.1.0, which annotates
    /// none of them. Every advertised tool is granted, the twelve writes included. Equality, so
    /// a missing grant and a grant for a name the server does not register both fail.
    #[test]
    fn the_house_grant_is_every_advertised_tool_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__house__"))
            .collect();
        let mut expected: Vec<String> = HOUSE_READ_TOOLS
            .iter()
            .chain(HOUSE_WRITE_TOOLS.iter())
            .map(|t| format!("mcp__house__{t}"))
            .collect();
        granted.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            granted, expected,
            "the house grant moved; re-probe the server's tools/list and record the decision \
             before changing this list; it moves `toolset_args`, which costs a live battery run"
        );
    }

    /// NO WILDCARD ON THE HOUSE SERVER: a wildcard grants whatever the server ships next.
    #[test]
    fn no_house_wildcard_is_granted() {
        assert!(
            !DEFAULT_ALLOWED_TOOLS
                .split(',')
                .any(|e| e == "mcp__house__*" || e == "mcp__house"),
            "a wildcard grant on the house server is never acceptable"
        );
    }

    /// THE REMINDERS GRANT IS ALL FIVE OF THE SERVER'S TOOLS, AND NEVER A WILDCARD. Equality
    /// against `ReminderTool::ALL`, so a tool added to the server is a compile-visible decision
    /// here rather than a grant that arrives by itself, and none of the five is withheld.
    #[test]
    fn the_reminders_grant_is_all_five_tools_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__reminders"))
            .collect();
        granted.sort_unstable();
        let mut expected: Vec<String> = crate::reminders::ReminderTool::ALL
            .iter()
            .map(|t| format!("mcp__reminders__{}", t.tool_name()))
            .collect();
        expected.sort_unstable();
        assert_eq!(granted, expected);
        assert_eq!(
            expected,
            [
                "mcp__reminders__add_reminder_note",
                "mcp__reminders__cancel_reminder",
                "mcp__reminders__create_reminder",
                "mcp__reminders__list_reminders",
                "mcp__reminders__snooze_reminder",
            ]
        );
    }

    /// THE HEALTHDB GRANT IS EXACTLY THE SERVER'S CLOSED TOOL SET, AND NEVER A WILDCARD.
    /// Equality against `HEALTHDB.tool_names()`, so a tool added to the server is a compile-visible
    /// decision here rather than a grant that arrives by itself.
    #[test]
    fn the_healthdb_grant_is_both_tools_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__healthdb"))
            .collect();
        granted.sort_unstable();
        let expected: Vec<String> = healthdb_tool_names()
            .iter()
            .map(|t| format!("mcp__healthdb__{t}"))
            .collect();
        assert_eq!(granted, expected);
        assert_eq!(
            expected,
            [
                "mcp__healthdb__healthdb_query",
                "mcp__healthdb__healthdb_schema"
            ]
        );
    }

    /// THE HOUSEDB GRANT IS EXACTLY THE SERVER'S CLOSED TOOL SET, AND NEVER A WILDCARD, as
    /// `healthdb`'s is.
    #[test]
    fn the_housedb_grant_is_both_tools_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__housedb"))
            .collect();
        granted.sort_unstable();
        let expected: Vec<String> = crate::HOUSEDB
            .tool_names()
            .iter()
            .map(|t| format!("mcp__housedb__{t}"))
            .collect();
        assert_eq!(granted, expected);
        assert_eq!(
            expected,
            [
                "mcp__housedb__housedb_query",
                "mcp__housedb__housedb_schema"
            ]
        );
    }

    /// THE KUBERNETES GRANT IS EXACTLY THE TWENTY TOOLS THE PINNED SERVER REGISTERS.
    ///
    /// Taken from a live `tools/list` against `kubernetes-mcp-server` v0.0.67 run with the
    /// argv `MAIN_CHILD_MCP_CONFIG` declares (`--toolsets core,config`) on 2026-09-22, not
    /// from its README. Two directions both matter and the equality checks both:
    ///
    ///   * A tool MISSING here is a capability the operator decided to grant and did not.
    ///   * A tool EXTRA here is a grant for a name the server does not register, which is
    ///     the shape of a typo that looks granted and silently is not — and, after an
    ///     upstream bump, the shape of a grant nobody decided on.
    ///
    /// Pinned as a literal list rather than a count so a failure names WHICH tool moved.
    #[test]
    fn the_kubernetes_grant_is_the_servers_twenty_tools_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__kubernetes__"))
            .collect();
        let mut expected = vec![
            // Read: fourteen, every one `readOnlyHint=true`.
            "mcp__kubernetes__configuration_view",
            "mcp__kubernetes__namespaces_list",
            "mcp__kubernetes__events_list",
            "mcp__kubernetes__projects_list",
            "mcp__kubernetes__nodes_log",
            "mcp__kubernetes__nodes_top",
            "mcp__kubernetes__nodes_stats_summary",
            "mcp__kubernetes__pods_list",
            "mcp__kubernetes__pods_list_in_namespace",
            "mcp__kubernetes__pods_get",
            "mcp__kubernetes__pods_log",
            "mcp__kubernetes__pods_top",
            "mcp__kubernetes__resources_list",
            "mcp__kubernetes__resources_get",
            // Write: six, of which the server annotates five `destructiveHint=true`.
            "mcp__kubernetes__pods_run",
            "mcp__kubernetes__pods_exec",
            "mcp__kubernetes__pods_delete",
            "mcp__kubernetes__resources_create_or_update",
            "mcp__kubernetes__resources_scale",
            "mcp__kubernetes__resources_delete",
        ];
        granted.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            granted, expected,
            "the kubernetes grant moved — re-probe the pinned server's tools/list and record \
             the decision before changing this list; it moves `toolset_args`, which costs a \
             live battery run"
        );

        // NO WILDCARD. A `mcp__kubernetes__*` entry would grant whatever a future release
        // advertises, on a server whose tools delete namespaces.
        assert!(
            !DEFAULT_ALLOWED_TOOLS.contains("mcp__kubernetes__*"),
            "a wildcard grant on the cluster server is never acceptable"
        );

        // THE FIVE DESTRUCTIVE ONES ARE GRANTED ON PURPOSE, asserted by name so that removing
        // one is a deliberate narrowing recorded here rather than an edit that quietly changes
        // what the operator signed for. If this ever SHOULD be narrowed, the server's
        // `--disable-destructive` flag is the stronger tool — it deregisters them.
        for destructive in [
            "mcp__kubernetes__pods_delete",
            "mcp__kubernetes__pods_exec",
            "mcp__kubernetes__resources_create_or_update",
            "mcp__kubernetes__resources_scale",
            "mcp__kubernetes__resources_delete",
        ] {
            assert!(
                granted.contains(&destructive),
                "{destructive} is part of the full-control decision of 2026-09-21"
            );
        }
    }

    /// THE KUBERNETES-CLOUD GRANT IS EXACTLY THE TWENTY TOOLS THE PINNED SERVER REGISTERS.
    ///
    /// Taken from a bare environment `tools/list` through the `jesse-k8s-cloud-mcp` launcher
    /// on 2026-10-28 (`kubernetes-mcp-server` v0.0.67, `--toolsets core,config`, kc1 as
    /// `jesse:jesse`): the same twenty names `kubernetes` registers. Equality, so a missing
    /// grant and a grant for a name the server does not register both fail, and a failure
    /// names the tool. The cluster's RBAC and admission policy, not this list, bound what each
    /// one can do; see SECURITY.md.
    #[test]
    fn the_kubernetes_cloud_grant_is_the_servers_twenty_tools_and_nothing_else() {
        let mut granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("mcp__kubernetes-cloud__"))
            .collect();
        let mut expected: Vec<String> = [
            "configuration_view",
            "namespaces_list",
            "events_list",
            "projects_list",
            "nodes_log",
            "nodes_top",
            "nodes_stats_summary",
            "pods_list",
            "pods_list_in_namespace",
            "pods_get",
            "pods_log",
            "pods_top",
            "pods_run",
            "pods_exec",
            "pods_delete",
            "resources_list",
            "resources_get",
            "resources_create_or_update",
            "resources_scale",
            "resources_delete",
        ]
        .iter()
        .map(|t| format!("mcp__kubernetes-cloud__{t}"))
        .collect();
        granted.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            granted, expected,
            "the kubernetes-cloud grant moved; re-probe the pinned server's tools/list through \
             jesse-k8s-cloud-mcp and record the decision before changing this list; it moves \
             `toolset_args`, which costs a live battery run"
        );

        // THE SAME TWENTY AS `kubernetes`, tool for tool: one binary, one toolset argv.
        let mut home: Vec<String> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter_map(|e| e.strip_prefix("mcp__kubernetes__"))
            .map(|t| format!("mcp__kubernetes-cloud__{t}"))
            .collect();
        home.sort_unstable();
        assert_eq!(
            home, expected,
            "both kubernetes servers grant the same tools"
        );
    }

    /// NO WILDCARD ON THE KUBERNETES-CLOUD SERVER: a wildcard grants whatever the next release
    /// adds.
    #[test]
    fn no_kubernetes_cloud_wildcard_is_granted() {
        assert!(
            !DEFAULT_ALLOWED_TOOLS
                .split(',')
                .any(|e| e == "mcp__kubernetes-cloud__*" || e == "mcp__kubernetes-cloud"),
            "a wildcard grant on the cloud cluster server is never acceptable"
        );
    }

    /// THE `Bash` SURFACE IS PINNED WHOLE, so the cluster-repo write path cannot widen it.
    ///
    /// 0.146.0 gave the agent a push-and-open-a-PR path on one repository. Everything that
    /// path needs was ALREADY granted — `Bash(git:*)` since the review-only checkouts landed,
    /// and `Bash(gh pr create:*)` since 0.82.0 — so the correct diff to this const for that
    /// feature is EMPTY, and this test is what says so in a way a future change has to argue
    /// with.
    ///
    /// # Why the whole list rather than "nothing but git and gh pr create"
    ///
    /// Stated that way the assertion would be false the day it was written: the allowlist has
    /// carried `mv`, `date`, `cal`, six `node vault/*.js` scripts, five skill scripts,
    /// `shasum`, ten read-only `gh` subcommands and one scoped `gh api` path for many
    /// versions, each for a reason recorded above. A test asserting an aspiration instead of
    /// reality is red from birth and gets deleted, which is the failure mode this file's
    /// battery documentation names explicitly.
    ///
    /// So the property actually enforced is the one that matters: the set is EXACTLY this,
    /// and growing it by any entry — for a cluster repo or anything else — is a deliberate,
    /// test-breaking act. The two entries the managed-repo path rides on are asserted by name
    /// inside it, so removing either fails here rather than silently leaving the agent unable
    /// to push a branch it was told to push.
    #[test]
    fn the_bash_surface_is_exactly_this_and_the_write_path_added_nothing() {
        let mut bash: Vec<&str> = DEFAULT_ALLOWED_TOOLS
            .split(',')
            .filter(|e| e.starts_with("Bash("))
            .collect();
        let expected = vec![
            "Bash(git:*)",
            "Bash(kc-burst:*)",
            "Bash(mv:*)",
            "Bash(date:*)",
            "Bash(cal:*)",
            "Bash(node vault/generate-diet-today.js:*)",
            "Bash(node vault/validate-diet-today.js:*)",
            "Bash(node vault/verify-diet-consistency.js:*)",
            "Bash(node vault/rotate-currency-summary.js:*)",
            "Bash(node vault/whatsapp-staleness.js:*)",
            "Bash(node vault/roll-living-notes.js --daily)",
            "Bash(./.claude/skills/archive-processing/find-checked-archive-boxes.sh:*)",
            "Bash(bin/vault-links:*)",
            "Bash(./bin/vault-links:*)",
            "Bash(./.claude/skills/draft-lint/lint-draft.sh:*)",
            "Bash(./.claude/skills/diet-query/run-week-query.sh:*)",
            "Bash(./.claude/skills/currency-stats/currency-stats.py:*)",
            "Bash(./.claude/skills/gh-review/create-pending-review.sh:*)",
            "Bash(shasum:*)",
            "Bash(gh pr list:*)",
            "Bash(gh pr view:*)",
            "Bash(gh pr checks:*)",
            "Bash(gh issue list:*)",
            "Bash(gh issue view:*)",
            "Bash(gh run list:*)",
            "Bash(gh run view:*)",
            "Bash(gh release list:*)",
            "Bash(gh release view:*)",
            "Bash(gh repo view:*)",
            "Bash(gh issue create:*)",
            "Bash(gh pr create:*)",
            "Bash(gh api repos/tag1consulting/jesse-app/pulls:*)",
        ];
        let mut sorted_expected = expected.clone();
        sorted_expected.sort_unstable();
        bash.sort_unstable();
        assert_eq!(
            bash, sorted_expected,
            "the Bash surface moved. Adding a verb is a posture change — it costs a battery \
             run and a SECURITY.md entry, not an edit"
        );

        // THE TWO THE MANAGED-REPO PATH RIDES ON, by name. Neither was added for it; both
        // must survive, or the agent is told to push a branch it has no verb to push.
        assert!(expected.contains(&"Bash(git:*)"));
        assert!(expected.contains(&"Bash(gh pr create:*)"));

        // A BLANKET `gh api` IS STILL REFUSED. `--method` turns it into a general write
        // client for the whole API, which would make the `gh` boundary meaningless — the one
        // granted `gh api` entry is scoped to a single repository's pulls endpoint.
        assert!(
            !DEFAULT_ALLOWED_TOOLS.contains("Bash(gh api:*)"),
            "a blanket `gh api` grant is a general write client: {DEFAULT_ALLOWED_TOOLS}"
        );
        // …and no merge, close, delete or edit verb on any `gh` object. `gh pr merge` is the
        // sharpest of these: the whole point of the managed-repo path is that merging stays
        // with a human, and a grant here would route straight around that.
        for forbidden in [
            "Bash(gh pr merge",
            "Bash(gh pr close",
            "Bash(gh pr edit",
            "Bash(gh pr review",
            "Bash(gh issue close",
            "Bash(gh issue edit",
            "Bash(gh repo delete",
            "Bash(gh release create",
            "Bash(gh workflow run",
        ] {
            assert!(
                !DEFAULT_ALLOWED_TOOLS.contains(forbidden),
                "`{forbidden}…` must never be granted: merging and publishing stay with the \
                 owner"
            );
        }
        // BARE `Bash` IS NOT A GRANT. Every entry is scoped; an unscoped one would make the
        // whole enumeration above decorative.
        assert!(
            !DEFAULT_ALLOWED_TOOLS.split(',').any(|e| e == "Bash"),
            "an unscoped Bash grant makes every scope above meaningless"
        );
    }

    /// The strands sweep's daily roll is granted as ONE exact command, and the `node vault/`
    /// surface is exactly six named scripts. The roll's free-tail spelling
    /// (`node vault/roll-living-notes.js:*`) would admit the unguarded roll and `--overview`,
    /// and a bare spelling would admit the unguarded roll alone; both are refused here, as are
    /// `node` scopes that would run arbitrary JavaScript and a seventh script or a glob.
    #[test]
    fn the_living_notes_roll_is_granted_as_the_exact_daily_command_only() {
        let granted: Vec<&str> = DEFAULT_ALLOWED_TOOLS.split(',').collect();
        let roll = "Bash(node vault/roll-living-notes.js --daily)";
        assert_eq!(
            granted.iter().filter(|e| **e == roll).count(),
            1,
            "the daily roll must be granted exactly once: {DEFAULT_ALLOWED_TOOLS}"
        );

        let mut node: Vec<&str> = granted
            .iter()
            .copied()
            .filter(|e| e.starts_with("Bash(node vault/"))
            .collect();
        node.sort_unstable();
        let mut expected = vec![
            "Bash(node vault/generate-diet-today.js:*)",
            "Bash(node vault/validate-diet-today.js:*)",
            "Bash(node vault/verify-diet-consistency.js:*)",
            "Bash(node vault/rotate-currency-summary.js:*)",
            "Bash(node vault/whatsapp-staleness.js:*)",
            roll,
        ];
        expected.sort_unstable();
        assert_eq!(
            node, expected,
            "the `node vault/` grants are exactly six named scripts"
        );

        for forbidden in [
            "Bash(node:*)",
            "Bash(node)",
            "Bash(node vault/roll-living-notes.js:*)",
            "Bash(node vault/roll-living-notes.js --daily:*)",
            "Bash(node vault/roll-living-notes.js)",
        ] {
            assert!(
                !granted.contains(&forbidden),
                "{forbidden} is wider than the one command the sweep runs"
            );
        }
        assert!(
            !granted
                .iter()
                .any(|e| e.contains("roll-living-notes") && e.contains(":*")),
            "no `:*` spelling of the roll: its free tail admits the unguarded roll"
        );
    }

    /// A shipped const must never name one operator's home directory: the containment
    /// record commits this argv verbatim and is compared by strict equality, so a `~/jesse`
    /// spelling would describe a posture only this machine runs. The vault settings carried
    /// exactly that third spelling; it is deliberately not reproduced here.
    #[test]
    fn no_grant_names_an_operator_home_directory() {
        for bad in ["~/jesse", "/Users/", "$HOME"] {
            assert!(
                !DEFAULT_ALLOWED_TOOLS.contains(bad),
                "the shipped allowlist must stay host-independent, found {bad:?}"
            );
        }
    }

    /// REGRESSION, 2026-08-21. `Write(...)` rules are inert: Claude Code matches
    /// file-editing tools against `Edit(path)` ONLY and prints a notice saying so. A
    /// `Write(...)` rule creeping back in would look like a write grant and grant nothing.
    #[test]
    fn the_path_grants_never_use_an_inert_write_rule() {
        assert!(
            !DEFAULT_ALLOWED_TOOLS.contains("Write("),
            "{DEFAULT_ALLOWED_TOOLS}"
        );
        assert!(DEFAULT_ALLOWED_TOOLS.contains("Edit(//${WORKSPACE}/**)"));
    }

    /// REGRESSION, 2026-08-21. THE DOUBLE SLASH IS THE FIX. A relative rule is resolved
    /// against the shell's cwd, so one `cd` in a Bash call silently revoked the write
    /// grant for the rest of the turn; a single leading slash is not treated as absolute
    /// and fails the same way. Only `//` survives a `cd`.
    #[test]
    fn the_path_grants_are_absolute_and_double_slashed() {
        for tool in ["Read", "Edit", "Grep", "Glob"] {
            assert!(
                DEFAULT_ALLOWED_TOOLS.contains(&format!("{tool}(//${{WORKSPACE}}/**)")),
                "{tool} must be rooted absolutely with the double-slash prefix: \
                 {DEFAULT_ALLOWED_TOOLS}"
            );
            assert!(
                !DEFAULT_ALLOWED_TOOLS.contains(&format!("{tool}(./**)")),
                "{tool} must not be cwd-relative: {DEFAULT_ALLOWED_TOOLS}"
            );
        }
        assert!(
            !DEFAULT_ALLOWED_TOOLS.contains("(/$") && !DEFAULT_ALLOWED_TOOLS.contains("(///"),
            "exactly two leading slashes before the token: {DEFAULT_ALLOWED_TOOLS}"
        );
    }

    /// The grants must stay HOST-INDEPENDENT: the containment record commits this argv and
    /// the startup gate compares it by strict equality, so a real path here would boot on
    /// one machine and fail on every other.
    #[test]
    fn the_path_grants_name_the_workspace_by_token_not_by_path() {
        assert!(
            !DEFAULT_ALLOWED_TOOLS.contains("/Users/"),
            "{DEFAULT_ALLOWED_TOOLS}"
        );
        assert!(
            !DEFAULT_ALLOWED_TOOLS.contains("/home/"),
            "{DEFAULT_ALLOWED_TOOLS}"
        );
        assert_eq!(
            DEFAULT_ALLOWED_TOOLS
                .matches(crate::harness::WORKSPACE_TOKEN)
                .count(),
            4,
            "every one of the four grants names the workspace"
        );
    }

    /// The ledger belongs beside the OUTPUTS, in the vault Inbox — not in the state dir
    /// next to the single-record `schedule.json` it exists to compensate for.
    #[test]
    fn the_fire_ledger_lands_in_the_vault_inbox() {
        let mut cfg = crate::testutil::test_config();
        cfg.vault = "/Users/x/jesse".to_string();
        // The `vault/` hop is the point of this assertion: `cfg.vault` is the repo root,
        // so joining "Inbox/..." straight onto it puts the ledger a level above the notes,
        // beside the repo rather than beside the outputs it describes. That is exactly what
        // shipped on the first try and was caught only by a live fire.
        assert_eq!(
            cfg.schedule_ledger_file(),
            Some(PathBuf::from(
                "/Users/x/jesse/vault/Inbox/scheduled-jobs-ledger.jsonl"
            ))
        );
        cfg.vault = String::new();
        assert_eq!(cfg.schedule_ledger_file(), None);
    }

    use super::*;
    use crate::testutil::*;

    #[test]
    fn env_string_trims_and_filters_empty() {
        let _g = ENV_LOCK.lock_ok();
        std::env::set_var("JESSE_TEST_ENV_STRING", "  hi  ");
        assert_eq!(env_string("JESSE_TEST_ENV_STRING").as_deref(), Some("hi"));
        // A blank/whitespace value is treated as unset — the consistency the fix
        // establishes across every string field.
        std::env::set_var("JESSE_TEST_ENV_STRING", "   ");
        assert_eq!(env_string("JESSE_TEST_ENV_STRING"), None);
        std::env::remove_var("JESSE_TEST_ENV_STRING");
        assert_eq!(env_string("JESSE_TEST_ENV_STRING"), None);
    }

    #[test]
    fn env_parse_falls_back_on_unset_or_unparseable() {
        let _g = ENV_LOCK.lock_ok();
        std::env::remove_var("JESSE_TEST_ENV_PARSE");
        assert_eq!(env_parse::<u64>("JESSE_TEST_ENV_PARSE", 7), 7);
        std::env::set_var("JESSE_TEST_ENV_PARSE", "42");
        assert_eq!(env_parse::<u64>("JESSE_TEST_ENV_PARSE", 7), 42);
        std::env::set_var("JESSE_TEST_ENV_PARSE", "not-a-number");
        assert_eq!(env_parse::<u64>("JESSE_TEST_ENV_PARSE", 7), 7);
        std::env::remove_var("JESSE_TEST_ENV_PARSE");
    }

    #[test]
    fn resolve_model_backend_all_or_nothing_with_defaults() {
        // GLM-shape: base + model DEFAULT, only the token supplied → available.
        let glm = resolve_model_backend(
            "glm-5.2",
            None,
            Some("tok".into()),
            None,
            Some("https://api.fireworks.ai/inference"),
            Some("accounts/fireworks/models/glm-5p2"),
        );
        assert_eq!(
            glm,
            Some((
                "https://api.fireworks.ai/inference".into(),
                "tok".into(),
                "accounts/fireworks/models/glm-5p2".into()
            )),
            "token-only arms a defaulted hosted model"
        );
        // No token → unavailable, even though base/model default.
        assert_eq!(
            resolve_model_backend(
                "glm-5.2",
                None,
                None,
                None,
                Some("https://api.fireworks.ai/inference"),
                Some("accounts/fireworks/models/glm-5p2"),
            ),
            None,
            "no token → unavailable"
        );
        // No defaults (e.g. `local`): all three required.
        assert_eq!(
            resolve_model_backend(
                "local",
                Some("http://l".into()),
                Some("t".into()),
                None,
                None,
                None
            ),
            None,
            "a partial no-default triple is unavailable, never partial"
        );
        assert_eq!(
            resolve_model_backend(
                "local",
                Some("http://l".into()),
                Some("t".into()),
                Some("m".into()),
                None,
                None
            ),
            Some(("http://l".into(), "t".into(), "m".into())),
        );
    }

    #[test]
    fn opus_only_registry_is_just_the_ambient_default() {
        let r = ModelRegistry::opus_only();
        assert_eq!(r.models.len(), 1);
        let opus = r.default_model();
        assert_eq!(opus.id, "opus");
        assert!(matches!(opus.kind, ModelKind::Ambient));
        assert!(opus.configured && opus.level == Capability::Write);
        assert!(
            !r.is_configured("glm-5.2"),
            "an absent model is not configured"
        );
        assert_eq!(opus.login_model, None, "and nothing is pinned on it");
    }

    /// `opus_only()` — the fixture and the no-config baseline — pins NOTHING, whatever the
    /// environment says. That is what keeping the pin in `opus_env_entry` rather than in
    /// `opus_entry` buys: a stray `JESSE_MODEL_OPUS_MODEL` in a test process cannot move the
    /// registry every other test builds on.
    /// A stray `JESSE_MODEL_SONNET_MODEL` cannot move `opus_only()` either: it arms `sonnet` in
    /// the running bridge's registry, and the fixture every other test builds on neither grows a
    /// row nor pins its one.
    #[test]
    fn a_stray_sonnet_slug_cannot_move_the_opus_only_registry() {
        let _g = ENV_LOCK.lock_ok();
        let saved = std::env::var("JESSE_MODEL_SONNET_MODEL").ok();
        std::env::set_var("JESSE_MODEL_SONNET_MODEL", "claude-sonnet-5-6");
        let live = ModelRegistry::from_env("/nonexistent");
        assert!(
            live.is_configured("sonnet"),
            "the slug does arm the running bridge's entry"
        );
        let fixture = ModelRegistry::opus_only();
        assert_eq!(
            fixture
                .models
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["opus"]
        );
        assert_eq!(fixture.default_model().login_model, None);
        assert_eq!(fixture.default_model().subagent_model, None);
        match saved {
            Some(v) => std::env::set_var("JESSE_MODEL_SONNET_MODEL", v),
            None => std::env::remove_var("JESSE_MODEL_SONNET_MODEL"),
        }
    }

    #[test]
    fn the_opus_only_registry_pins_nothing_whatever_the_environment_says() {
        let _g = ENV_LOCK.lock_ok();
        let saved = std::env::var("JESSE_MODEL_OPUS_MODEL").ok();
        std::env::set_var("JESSE_MODEL_OPUS_MODEL", "claude-opus-5-6");
        assert_eq!(ModelRegistry::opus_only().default_model().login_model, None);
        match saved {
            Some(v) => std::env::set_var("JESSE_MODEL_OPUS_MODEL", v),
            None => std::env::remove_var("JESSE_MODEL_OPUS_MODEL"),
        }
    }

    /// OPUS IS PINNED ONLY WHEN ASKED, and asking moves nothing else. Unset is the entry it
    /// always was — no slug, no subagent model, the same label — which is the byte-for-byte
    /// property the no-config bridge depends on. Set, it names a slug and a version and stays
    /// the ambient default in every other respect.
    /// THE RETIRED `level` KEY STILL LOADS, mapped to its nearest new meaning, and each mapped
    /// value yields exactly ONE warning. `basic` maps to read-only, not read-write: it is the
    /// nearest posture that still exists, and it must never widen a model someone kept narrow
    /// into one that writes. An unknown value maps to nothing here — the startup gate refuses
    /// it — so a typo cannot land on the read-write default.
    #[test]
    fn a_retired_level_maps_to_its_nearest_access_with_one_warning() {
        let cases = [
            (None, None, None, false),
            (Some(true), None, Some(Capability::Read), false),
            (Some(false), None, Some(Capability::Write), false),
            (None, Some("write"), Some(Capability::Write), true),
            (None, Some("read"), Some(Capability::Read), true),
            (None, Some("basic"), Some(Capability::Read), true),
            (None, Some(" READ "), Some(Capability::Read), true),
            (None, Some("wrote"), None, false),
            (None, Some("  "), None, false),
            // Both present: the flag that is not retired wins, and the retired one warns.
            (Some(true), Some("write"), Some(Capability::Read), true),
        ];
        for (read_only, level, want, warns) in cases {
            let (got, warning) = resolve_model_access(read_only, level);
            assert_eq!(got, want, "read_only={read_only:?} level={level:?}");
            assert_eq!(
                warning.is_some(),
                warns,
                "read_only={read_only:?} level={level:?}: {warning:?}"
            );
        }
        // The warning says what to write instead.
        let (_, w) = resolve_model_access(None, Some("basic"));
        assert!(w.expect("a warning").contains("read_only = true"));
    }

    /// EVERY MODEL IS READ-WRITE BY DEFAULT — declared or built in — and read-only is the flag.
    /// This is the inversion stated as a test: a model that says nothing about access can
    /// change the vault, and `read_only` / `JESSE_MODEL_<ID>_READ_ONLY` is how one is narrowed.
    #[test]
    fn a_model_that_says_nothing_about_access_is_read_write() {
        let _g = ENV_LOCK.lock_ok();
        let m = registry_model_from_toml(&model_toml("x", "hosted", None), None, None)
            .expect("a model");
        assert_eq!(m.level, Capability::Write, "no key at all: read-write");
        let mut narrowed = model_toml("x", "hosted", None);
        narrowed.read_only = Some(true);
        assert_eq!(
            registry_model_from_toml(&narrowed, None, None)
                .expect("a model")
                .level,
            Capability::Read
        );

        let vars = [
            "JESSE_MODEL_GLM_READ_ONLY",
            "JESSE_MODEL_KIMI_READ_ONLY",
            "JESSE_MODEL_QWEN_READ_ONLY",
            "JESSE_MODEL_LOCAL_READ_ONLY",
        ];
        let saved: Vec<(&str, Option<String>)> =
            vars.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        for k in vars {
            std::env::remove_var(k);
        }
        let built_ins = || {
            [
                glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None),
                kimi_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None),
                qwen_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None),
                local_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None),
            ]
        };
        for e in built_ins() {
            assert_eq!(
                e.level,
                Capability::Write,
                "{} is read-write by default",
                e.id
            );
        }
        for k in vars {
            std::env::set_var(k, "1");
        }
        for e in built_ins() {
            assert_eq!(
                e.level,
                Capability::Read,
                "{} honours its READ_ONLY flag",
                e.id
            );
        }
        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    /// AN EFFORT DECLARATION IS CHECKED FOR SHAPE before anything else: a scale needs values
    /// and a default among them, a toggle is exactly `[off, on]`, nothing is declared twice,
    /// and an unknown kind is named. Each failure says which of those it was.
    #[test]
    fn an_effort_declaration_is_refused_unless_it_is_well_formed() {
        let decl = |kind: Option<&str>, values: &[&str], default: Option<&str>| EffortToml {
            kind: kind.map(str::to_string),
            values: Some(values.iter().map(|v| v.to_string()).collect()),
            default: default.map(str::to_string),
        };
        let scale =
            parse_effort_toml(&decl(None, &["low", "HIGH", "max"], Some("high"))).expect("a scale");
        assert_eq!(scale.kind, EffortKind::Scale, "kind defaults to scale");
        assert_eq!(
            scale.values,
            ["low", "high", "max"],
            "values normalise to lower case"
        );
        let toggle = parse_effort_toml(&decl(Some("toggle"), &["low", "high"], Some("high")))
            .expect("a toggle");
        assert_eq!(toggle.kind, EffortKind::Toggle);
        for (bad, why) in [
            (decl(Some("dial"), &["low"], Some("low")), "kind"),
            (decl(None, &[], Some("low")), "no values"),
            (decl(None, &["low", "low"], Some("low")), "twice"),
            (
                decl(Some("toggle"), &["low", "high", "max"], Some("low")),
                "exactly two",
            ),
            (decl(None, &["low", "high"], None), "default"),
            (decl(None, &["low", "high"], Some("max")), "not one of"),
        ] {
            let err = parse_effort_toml(&bad).expect_err(why);
            assert!(err.contains(why), "{why}: {err}");
        }
    }

    /// THE BUILT-IN EFFORT SCALES ARE THE MEASURED ONES, a model where effort moved nothing
    /// measurable declares none, every declared value is one the claude CLI acts on, and the
    /// launch environment can re-declare any of them — including declaring none.
    #[test]
    fn built_in_effort_scales_are_the_measured_ones_and_env_overridable() {
        let _g = ENV_LOCK.lock_ok();
        let vars = [
            "JESSE_MODEL_GLM_EFFORT",
            "JESSE_MODEL_GLM_MODEL",
            "JESSE_MODEL_KIMI_EFFORT",
            "JESSE_MODEL_QWEN_EFFORT",
            "JESSE_MODEL_QWEN_MODEL",
            "JESSE_MODEL_LOCAL_EFFORT",
            "JESSE_MODEL_FABLE_EFFORT",
            "JESSE_MODEL_FABLE_MODEL",
            "JESSE_MODEL_SONNET_EFFORT",
            "JESSE_MODEL_SONNET_MODEL",
            "JESSE_MODEL_OPUS_EFFORT",
            "JESSE_MODEL_OPUS_MODEL",
        ];
        let saved: Vec<(&str, Option<String>)> =
            vars.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        for k in vars {
            std::env::remove_var(k);
        }
        let scale = |m: RegistryModel| m.effort.map(|s| (s.values, s.default));
        let lhm = Some((
            vec!["low".to_string(), "high".into(), "max".into()],
            "high".to_string(),
        ));
        // Fable 5.2 (2026-11-17): its CLI default is `medium`, and `xhigh` cleared the bar where
        // `high` did not. Fable 5.1's `high, max` is kept for a 5.1 pin — see the Fable test.
        let mxm = Some((
            vec!["medium".to_string(), "xhigh".into(), "max".into()],
            "medium".to_string(),
        ));
        // GLM 5.4 (2027-01-02): only `max` stood clear of the default. 5.3's `low, high, max` is
        // kept for a 5.3 pin; see the GLM pin test.
        let hm = Some((vec!["high".to_string(), "max".into()], "high".to_string()));
        assert_eq!(scale(glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None)), hm);
        // Qwen 4 Max (2026-12-23): every level overlapped the default. 3.8 Max's `low, high, max`
        // is kept for a 3.8 pin; see the Qwen pin test.
        assert_eq!(
            scale(qwen_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None)),
            None
        );
        assert_eq!(scale(fable_env_entry()), mxm);
        // Sonnet 5.6 (2026-12-22): only `max` cleared the bar; its CLI default is `medium` too.
        assert_eq!(
            scale(sonnet_env_entry()),
            Some((
                vec!["medium".to_string(), "max".into()],
                "medium".to_string()
            ))
        );
        // Opus 5.6 (2026-12-21): the same levels cleared the bar as on Fable 5.2, and its CLI
        // default is `medium`, not `high`.
        assert_eq!(scale(opus_env_entry()), mxm);
        assert_eq!(
            scale(opus_entry()),
            mxm,
            "the env-free fixture carries it too"
        );
        assert_eq!(
            scale(kimi_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None)),
            None,
            "no measurable effect on this surface: no control"
        );
        assert_eq!(
            scale(local_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None)),
            None
        );
        for m in [
            glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None),
            fable_env_entry(),
            sonnet_env_entry(),
            opus_entry(),
        ] {
            for v in &m.effort.expect("declared").values {
                assert!(
                    CLAUDE_CODE_EFFORT_VALUES.contains(&v.as_str()),
                    "{}: '{v}' is not a value the CLI acts on",
                    m.id
                );
            }
        }

        // Re-declared from the environment, including declaring none...
        std::env::set_var("JESSE_MODEL_KIMI_EFFORT", "low, HIGH ,max");
        std::env::set_var("JESSE_MODEL_GLM_EFFORT", "");
        assert_eq!(
            scale(kimi_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None)),
            lhm
        );
        assert_eq!(
            scale(glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None)),
            None
        );
        // ...and Qwen 4 Max, which declares none, takes the scale its docs offer.
        std::env::set_var("JESSE_MODEL_QWEN_EFFORT", "high,max");
        assert_eq!(
            scale(qwen_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None)),
            Some((vec!["high".to_string(), "max".into()], "high".to_string()))
        );
        // ...but never without the value an effort-less turn actually runs at.
        std::env::set_var("JESSE_MODEL_GLM_EFFORT", "low,max");
        assert_eq!(
            scale(glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None)),
            hm,
            "an override without 'high' keeps the built-in scale"
        );
        // The required value is the BUILT-IN's default, not a constant: for opus it is
        // `medium`, so an override without it is refused even though it lists `high`...
        std::env::set_var("JESSE_MODEL_OPUS_EFFORT", "high,max");
        assert_eq!(
            scale(opus_env_entry()),
            mxm,
            "an opus override without 'medium' keeps the built-in scale"
        );
        // ...and one with it is taken, still defaulting to `medium`.
        std::env::set_var("JESSE_MODEL_OPUS_EFFORT", "low,medium,max");
        assert_eq!(
            scale(opus_env_entry()),
            Some((
                vec!["low".to_string(), "medium".into(), "max".into()],
                "medium".to_string()
            ))
        );

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    /// A PIN KEEPS THE SCALE MEASURED ON ITS OWN MODEL. A deploy still on 5.5 must not lose
    /// `high`, which was measured there, nor be offered `xhigh`, which did not clear the bar.
    #[test]
    fn opus_and_sonnet_effort_scales_follow_the_pinned_slug() {
        let _g = ENV_LOCK.lock_ok();
        let vars = [
            "JESSE_MODEL_OPUS_MODEL",
            "JESSE_MODEL_OPUS_EFFORT",
            "JESSE_MODEL_SONNET_MODEL",
            "JESSE_MODEL_SONNET_EFFORT",
        ];
        let saved: Vec<(&str, Option<String>)> =
            vars.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        for k in vars {
            std::env::remove_var(k);
        }
        let old: &[&str] = &["medium", "high", "max"];
        for (opus, sonnet, want_opus, want_sonnet) in [
            ("claude-opus-5-5", "claude-sonnet-5-5", old, old),
            ("claude-opus-5-5[1m]", "claude-sonnet-5-5[1m]", old, old),
            (
                "claude-opus-5-6",
                "claude-sonnet-5-6",
                &["medium", "xhigh", "max"],
                &["medium", "max"],
            ),
        ] {
            std::env::set_var("JESSE_MODEL_OPUS_MODEL", opus);
            std::env::set_var("JESSE_MODEL_SONNET_MODEL", sonnet);
            assert_eq!(
                opus_env_entry().effort,
                Some(EffortScale::scale(want_opus, "medium")),
                "{opus}"
            );
            assert_eq!(
                sonnet_env_entry().effort,
                Some(EffortScale::scale(want_sonnet, "medium")),
                "{sonnet}"
            );
        }
        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    #[test]
    fn opus_pins_a_login_model_only_when_asked() {
        let _g = ENV_LOCK.lock_ok();
        let vars = ["JESSE_MODEL_OPUS_MODEL", "JESSE_MODEL_OPUS_VERSION"];
        let saved: Vec<(&str, Option<String>)> =
            vars.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        for k in vars {
            std::env::remove_var(k);
        }

        let unpinned = opus_env_entry();
        assert_eq!(unpinned.login_model, None);
        assert_eq!(unpinned.subagent_model, None);
        assert_eq!(
            unpinned.label,
            opus_entry().label,
            "\"Claude Opus\", unchanged"
        );
        assert!(unpinned.backend.is_none());
        assert!(matches!(unpinned.kind, ModelKind::Ambient));

        // The plain slug: on 2026-12-21 the login served `claude-opus-5-6` for it with a 1M
        // window, and served the same model for the `[1m]` form.
        std::env::set_var("JESSE_MODEL_OPUS_MODEL", "claude-opus-5-6");
        std::env::set_var("JESSE_MODEL_OPUS_VERSION", "5.6");
        let pinned = opus_env_entry();
        assert_eq!(pinned.login_model.as_deref(), Some("claude-opus-5-6"));
        assert_eq!(
            pinned.subagent_model.as_deref(),
            Some("claude-opus-5-6"),
            "the subagents follow the pin"
        );
        assert_eq!(pinned.label, "Claude Opus 5.6");
        // Nothing else about the ambient contract moved.
        assert!(matches!(pinned.kind, ModelKind::Ambient));
        assert!(pinned.backend.is_none(), "no base url and no token");
        assert!(pinned.configured && pinned.level == Capability::Write);

        // The pin is a pass-through, not a whitelist: a slug this build has never heard of
        // reaches the login exactly as written.
        std::env::set_var("JESSE_MODEL_OPUS_MODEL", "claude-opus-9-9[1m]");
        let arbitrary = opus_env_entry();
        assert_eq!(
            arbitrary.login_model.as_deref(),
            Some("claude-opus-9-9[1m]")
        );
        assert_eq!(
            arbitrary.subagent_model.as_deref(),
            Some("claude-opus-9-9[1m]")
        );

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    /// The compiled-in Opus deck is Opus 5.6's, on every path that builds the ambient entry: the
    /// env-free fixture, the running bridge's entry, and the `ActiveModel` the title one-shot
    /// and the no-switch callers pass.
    #[test]
    fn the_opus_deck_is_opus_5_6s() {
        let _g = ENV_LOCK.lock_ok();
        let deck = |p: PriceDeck| (p.in_per_m, p.cached_per_m, p.out_per_m);
        for (path, d) in [
            ("opus_entry", deck(opus_entry().price)),
            ("opus_env_entry", deck(opus_env_entry().price)),
            ("ActiveModel::ambient", deck(ActiveModel::ambient().price)),
        ] {
            assert_eq!(
                d,
                (4.0, 0.20, 20.0),
                "{path}: Opus 5.6's deck — its cache reads are 0.05x input, not a tenth"
            );
        }
    }

    /// FABLE IS ARMED BY ITS SLUG ALONE, on the subscription login. Unset it is registered and
    /// unconfigured — listed, disabled, "not configured" — and set it is a selectable entry
    /// with no backend triple at all: nothing metered, nothing that needs a key.
    #[test]
    fn fable_is_armed_by_its_slug_alone_on_the_subscription_login() {
        let _g = ENV_LOCK.lock_ok();
        let vars = [
            "JESSE_MODEL_FABLE_MODEL",
            "JESSE_MODEL_FABLE_VERSION",
            "JESSE_MODEL_FABLE_PRICE_IN",
            "JESSE_MODEL_FABLE_PRICE_CACHED",
            "JESSE_MODEL_FABLE_PRICE_OUT",
            "JESSE_MODEL_FABLE_EFFORT",
        ];
        let saved: Vec<(&str, Option<String>)> =
            vars.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        for k in vars {
            std::env::remove_var(k);
        }

        let unarmed = fable_env_entry();
        assert_eq!(unarmed.id, "fable");
        assert!(matches!(unarmed.kind, ModelKind::Subscription));
        assert!(
            !unarmed.configured,
            "no slug: registered but not configured"
        );
        assert_eq!(unarmed.login_model, None);

        std::env::set_var("JESSE_MODEL_FABLE_MODEL", "claude-fable-5-2");
        std::env::set_var("JESSE_MODEL_FABLE_VERSION", "5.2");
        let armed = fable_env_entry();
        assert!(
            armed.configured,
            "the slug is the whole of its configuration"
        );
        assert_eq!(armed.login_model.as_deref(), Some("claude-fable-5-2"));
        assert_eq!(armed.subagent_model.as_deref(), Some("claude-fable-5-2"));
        assert!(
            armed.backend.is_none(),
            "no base url and no token: the login is the credential"
        );
        assert_eq!(armed.harness, CLAUDE_CODE_ID);
        assert_eq!(armed.wire, Wire::Messages);
        assert_eq!(
            armed.level,
            Capability::Write,
            "the same posture as opus: same harness, same record, same login"
        );
        assert_eq!(armed.label, "Claude Fable 5.2");
        assert_eq!(
            (
                armed.price.in_per_m,
                armed.price.cached_per_m,
                armed.price.out_per_m
            ),
            (8.0, 0.20, 40.0),
            "Fable 5.2's deck — its cache reads are 0.025x input, not a tenth"
        );
        // 5.2's measured scale, at the default the CLI sends it with no `--effort`.
        assert_eq!(
            armed.effort,
            Some(EffortScale::scale(&["medium", "xhigh", "max"], "medium"))
        );

        // Pinned back to 5.1, the entry keeps 5.1's measured scale, whose default (`high`) no
        // env override could restore — the reason the built-in is chosen by slug.
        std::env::set_var("JESSE_MODEL_FABLE_MODEL", "claude-fable-5-1");
        assert_eq!(
            fable_env_entry().effort,
            Some(EffortScale::scale(&["high", "max"], "high"))
        );
        // An unarmed entry, or one armed with a slug this build has never seen, gets 5.2's.
        assert_eq!(
            fable_effort_scale(None),
            EffortScale::scale(&["medium", "xhigh", "max"], "medium")
        );
        assert_eq!(
            fable_effort_scale(Some("claude-fable-5-3")),
            EffortScale::scale(&["medium", "xhigh", "max"], "medium")
        );

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    /// `gemini-flash` RUNS GEMINI 4 HYDROGEN BY DEFAULT, the model Google names the
    /// "Recommended upgrade from Gemini 3.8 Flash", and everything that follows the slug moves
    /// with it: the version and label the picker shows, the deck the badge prices, and the
    /// speech slug the hosted transcription engine names. The id does not move, so a selection
    /// persisted as `gemini-flash` still resolves. The operator's pin-back is the env pair, and
    /// it moves every one of those together too.
    #[test]
    fn gemini_flash_defaults_to_gemini_4_hydrogen_and_the_env_pins_it_back() {
        let _g = ENV_LOCK.lock_ok();
        let extra = [
            "JESSE_MODEL_GEMINI_FLASH_VERSION",
            "JESSE_MODEL_GEMINI_FLASH_PRICE_IN",
            "JESSE_MODEL_GEMINI_FLASH_PRICE_CACHED",
            "JESSE_MODEL_GEMINI_FLASH_PRICE_OUT",
        ];
        let saved: Vec<(&str, Option<String>)> = MODEL_ENV_VARS
            .iter()
            .chain(extra.iter())
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        for k in MODEL_ENV_VARS.iter().chain(extra.iter()) {
            std::env::remove_var(k);
        }

        std::env::set_var("JESSE_MODEL_GEMINI_FLASH_AUTH_TOKEN", "g-key");
        let m = gemini_flash_env_entry(300, None);
        assert_eq!(
            m.id, "gemini-flash",
            "the id names the tier and does not move"
        );
        assert!(m.configured, "armed by its token alone");
        let (base, token, slug) = m.backend.clone().expect("armed");
        assert_eq!(base, GEMINI_OPENAI_BASE_URL);
        assert_eq!(token, "g-key");
        assert_eq!(slug, "gemini-4-hydrogen");
        assert_eq!(m.subagent_model.as_deref(), Some("gemini-4-hydrogen"));
        assert_eq!(m.version.as_deref(), Some("4 Hydrogen"));
        assert_eq!(m.label, "Gemini 4 Hydrogen");
        assert_eq!(
            (m.price.in_per_m, m.price.cached_per_m, m.price.out_per_m),
            (1.50, 0.075, 7.50),
            "Hydrogen's flat deck, not 3.8 Flash's introductory one"
        );
        assert_eq!(m.harness, DIRECT_ID);
        assert_eq!(m.wire, Wire::Chat);
        // The quirks were re-measured on Hydrogen and held; they must not drift with the slug.
        assert_eq!(m.quirks.reasoning_effort_supported, Some(true));
        assert_eq!(m.quirks.multiple_system_messages, Some(false));
        assert_eq!(m.quirks.strict_tools, Some(false));
        assert_eq!(
            m.transcription.as_ref().map(|t| t.model.as_str()),
            Some("gemini-4-hydrogen"),
            "the speech engine names the entry's own slug"
        );

        // Pinning back is configuration, and every derived field follows it.
        std::env::set_var("JESSE_MODEL_GEMINI_FLASH_MODEL", "gemini-3.8-flash");
        std::env::set_var("JESSE_MODEL_GEMINI_FLASH_VERSION", "3.8 Flash");
        std::env::set_var("JESSE_MODEL_GEMINI_FLASH_PRICE_IN", "0.75");
        std::env::set_var("JESSE_MODEL_GEMINI_FLASH_PRICE_CACHED", "0.075");
        std::env::set_var("JESSE_MODEL_GEMINI_FLASH_PRICE_OUT", "3.75");
        let pinned = gemini_flash_env_entry(300, None);
        assert_eq!(
            pinned.backend.as_ref().map(|(_, _, s)| s.as_str()),
            Some("gemini-3.8-flash")
        );
        assert_eq!(pinned.label, "Gemini 3.8 Flash");
        assert_eq!(
            (
                pinned.price.in_per_m,
                pinned.price.cached_per_m,
                pinned.price.out_per_m
            ),
            (0.75, 0.075, 3.75)
        );
        assert_eq!(
            pinned.transcription.as_ref().map(|t| t.model.as_str()),
            Some("gemini-3.8-flash")
        );

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    /// SONNET IS ARMED BY ITS SLUG ALONE, exactly as `fable` is: unset it is registered and
    /// unconfigured (the app's picker offers only configured rows, so it stays hidden), and set
    /// it is a selectable entry on the login with no backend triple.
    #[test]
    fn sonnet_is_armed_by_its_slug_alone_on_the_subscription_login() {
        let _g = ENV_LOCK.lock_ok();
        let vars = [
            "JESSE_MODEL_SONNET_MODEL",
            "JESSE_MODEL_SONNET_VERSION",
            "JESSE_MODEL_SONNET_PRICE_IN",
            "JESSE_MODEL_SONNET_PRICE_CACHED",
            "JESSE_MODEL_SONNET_PRICE_OUT",
        ];
        let saved: Vec<(&str, Option<String>)> =
            vars.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        for k in vars {
            std::env::remove_var(k);
        }

        let unarmed = sonnet_env_entry();
        assert_eq!(unarmed.id, "sonnet");
        assert!(matches!(unarmed.kind, ModelKind::Subscription));
        assert!(
            !unarmed.configured,
            "no slug: registered but not configured"
        );
        assert_eq!(unarmed.login_model, None);
        assert_eq!(unarmed.subagent_model, None);
        assert_eq!(unarmed.label, "Claude Sonnet");
        let registry = ModelRegistry::from_env("/nonexistent");
        assert!(registry.get("sonnet").is_some(), "present unset");
        assert!(!registry.is_configured("sonnet"), "and not offered");

        std::env::set_var("JESSE_MODEL_SONNET_MODEL", "claude-sonnet-5-6");
        std::env::set_var("JESSE_MODEL_SONNET_VERSION", "5.6");
        let armed = sonnet_env_entry();
        assert!(
            armed.configured,
            "the slug is the whole of its configuration"
        );
        assert_eq!(armed.login_model.as_deref(), Some("claude-sonnet-5-6"));
        assert_eq!(armed.subagent_model.as_deref(), Some("claude-sonnet-5-6"));
        assert!(
            armed.backend.is_none(),
            "no base url and no token: the login is the credential"
        );
        assert_eq!(armed.family.as_deref(), Some("Claude"));
        assert_eq!(armed.harness, CLAUDE_CODE_ID);
        assert_eq!(armed.wire, Wire::Messages);
        assert_eq!(
            armed.level,
            Capability::Write,
            "the same posture as opus and fable: same harness, same record, same login"
        );
        assert_eq!(armed.label, "Claude Sonnet 5.6");
        assert_eq!(
            (
                armed.price.in_per_m,
                armed.price.cached_per_m,
                armed.price.out_per_m
            ),
            (
                SONNET_5_6_IN_PER_M,
                SONNET_5_6_CACHED_PER_M,
                SONNET_5_6_OUT_PER_M
            ),
        );
        assert_eq!(
            (
                armed.price.in_per_m,
                armed.price.cached_per_m,
                armed.price.out_per_m
            ),
            (2.0, 0.10, 10.0),
            "Sonnet 5.6's deck — its cache reads are 0.05x input, not a tenth"
        );
        let registry = ModelRegistry::from_env("/nonexistent");
        assert!(registry.is_configured("sonnet"));
        assert_eq!(
            registry
                .models
                .iter()
                .map(|m| m.id.as_str())
                .take(3)
                .collect::<Vec<_>>(),
            ["opus", "fable", "sonnet"],
            "registered right after fable"
        );

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    #[test]
    fn config_from_env_defaults() {
        let _guard = ENV_LOCK.lock_ok();
        let saved: Vec<(&str, Option<String>)> = [
            "JESSE_TOKEN",
            "JESSE_VAULT",
            "JESSE_BIND",
            "JESSE_PORT",
            "JESSE_CLAUDE_BIN",
            "JESSE_TIMEOUT",
            "JESSE_PARTIAL_BLOCKS",
            "JESSE_PARTIAL_BYTES",
            "JESSE_MAX_CONCURRENCY",
            "JESSE_MAX_QUEUED",
            "JESSE_JOB_TTL_SECS",
            "JESSE_RETRIEVAL_GRACE_SECS",
            "JESSE_STATE_DIR",
            "JESSE_MAX_ATTACHMENTS",
            "JESSE_MAX_ATTACHMENT_BYTES",
            "JESSE_MAX_ATTACHMENTS_TOTAL_BYTES",
            "JESSE_DOCUMENT_TEXT_CHARS",
            "JESSE_DOCUMENT_TEXT_TOTAL_CHARS",
            "JESSE_SCRATCH_DIR",
        ]
        .iter()
        .map(|k| (*k, std::env::var(k).ok()))
        .collect();
        for (k, _) in &saved {
            std::env::remove_var(k);
        }

        let cfg = Config::from_env();
        assert_eq!(cfg.token, "");
        assert_eq!(cfg.bind, "127.0.0.1");
        assert_eq!(cfg.port, 8765);
        assert_eq!(cfg.claude_bin, "claude");
        assert_eq!(cfg.timeout_secs, DEFAULT_TIMEOUT_SECS);
        assert_eq!(cfg.timeout_secs, 5400, "90m, raised from the old 1h");
        // The cut-off turn's partial-answer ring: 8 blocks / 16 KB unless overridden.
        assert_eq!(cfg.partial_blocks, DEFAULT_PARTIAL_BLOCKS);
        assert_eq!(cfg.partial_bytes, DEFAULT_PARTIAL_BYTES);
        // Single-writer default: one turn runs at a time; a burst of up to
        // DEFAULT_MAX_QUEUED waits behind it rather than being rejected.
        assert_eq!(cfg.concurrency.legacy_max_concurrency, None);
        assert_eq!(cfg.max_queued, DEFAULT_MAX_QUEUED);
        // Eviction defaults: 24h hold for an unfetched reply, short post-fetch grace.
        assert_eq!(cfg.job_ttl_secs, DEFAULT_JOB_TTL_SECS);
        assert_eq!(cfg.retrieval_grace_secs, DEFAULT_RETRIEVAL_GRACE_SECS);
        // No JESSE_STATE_DIR → persistence defaults to a dotdir under HOME (when
        // HOME is set), with job files under `<state_dir>/jobs`.
        match std::env::var("HOME").ok().filter(|h| !h.is_empty()) {
            Some(home) => {
                assert_eq!(
                    cfg.state_dir.as_deref(),
                    Some(format!("{home}/.jesse-bridge").as_str())
                );
                assert_eq!(
                    cfg.jobs_dir(),
                    Some(PathBuf::from(format!("{home}/.jesse-bridge/jobs")))
                );
            }
            None => {
                assert_eq!(cfg.state_dir, None);
                assert_eq!(cfg.jobs_dir(), None);
            }
        }
        assert_eq!(cfg.max_attachments, DEFAULT_MAX_ATTACHMENTS);
        assert_eq!(cfg.max_attachment_bytes, DEFAULT_MAX_ATTACHMENT_BYTES);
        assert_eq!(
            cfg.max_attachments_total_bytes,
            DEFAULT_MAX_ATTACHMENTS_TOTAL_BYTES
        );
        assert_eq!(cfg.document_text_chars, DEFAULT_DOCUMENT_TEXT_CHARS);
        assert_eq!(
            cfg.document_text_total_chars,
            DEFAULT_DOCUMENT_TEXT_TOTAL_CHARS
        );
        // No JESSE_SCRATCH_DIR → scratch base falls back to the system temp dir.
        assert_eq!(cfg.scratch_dir, None);
        assert_eq!(cfg.scratch_base(), std::env::temp_dir());

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
    #[test]
    fn timeout_clamp_treats_zero_as_ceiling() {
        // 0 means "ceiling", never unlimited.
        assert_eq!(clamp_timeout_secs(0), HARD_TIMEOUT_CEILING);
        // Over-ceiling is capped; in-range is unchanged; 1 is the floor.
        assert_eq!(
            clamp_timeout_secs(HARD_TIMEOUT_CEILING + 10),
            HARD_TIMEOUT_CEILING
        );
        assert_eq!(clamp_timeout_secs(1800), 1800);
        assert_eq!(clamp_timeout_secs(1), 1);
        // The raised DEFAULT still sits UNDER the unchanged ceiling and passes through.
        const _: () = assert!(DEFAULT_TIMEOUT_SECS < HARD_TIMEOUT_CEILING);
        assert_eq!(clamp_timeout_secs(DEFAULT_TIMEOUT_SECS), 5400);
        assert_eq!(HARD_TIMEOUT_CEILING, 7200, "the ceiling is unchanged");
    }
    #[test]
    fn timeout_env_override_still_clamps_at_the_ceiling() {
        let _guard = ENV_LOCK.lock_ok();
        let saved = std::env::var("JESSE_TIMEOUT").ok();
        // An operator asking for more than the ceiling gets the ceiling, not the ask.
        std::env::set_var("JESSE_TIMEOUT", "99999");
        assert_eq!(Config::from_env().timeout_secs, HARD_TIMEOUT_CEILING);
        // An explicit in-range value still wins over the raised default.
        std::env::set_var("JESSE_TIMEOUT", "600");
        assert_eq!(Config::from_env().timeout_secs, 600);
        match saved {
            Some(v) => std::env::set_var("JESSE_TIMEOUT", v),
            None => std::env::remove_var("JESSE_TIMEOUT"),
        }
    }
    #[test]
    fn partial_ring_caps_come_from_env() {
        let _guard = ENV_LOCK.lock_ok();
        let saved: Vec<(&str, Option<String>)> = ["JESSE_PARTIAL_BLOCKS", "JESSE_PARTIAL_BYTES"]
            .iter()
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        std::env::set_var("JESSE_PARTIAL_BLOCKS", "3");
        std::env::set_var("JESSE_PARTIAL_BYTES", "512");
        let cfg = Config::from_env();
        assert_eq!(cfg.partial_blocks, 3);
        assert_eq!(cfg.partial_bytes, 512);
        // Blocks are floored at 1 — a zero-block ring is not a posture, `bytes: 0` is.
        std::env::set_var("JESSE_PARTIAL_BLOCKS", "0");
        std::env::set_var("JESSE_PARTIAL_BYTES", "0");
        let cfg = Config::from_env();
        assert_eq!(cfg.partial_blocks, 1);
        assert_eq!(cfg.partial_bytes, 0);
        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
    #[test]
    fn config_zero_timeout_clamps_to_ceiling() {
        let _guard = ENV_LOCK.lock_ok();
        let saved = std::env::var("JESSE_TIMEOUT").ok();
        std::env::set_var("JESSE_TIMEOUT", "0");
        let cfg = Config::from_env();
        assert_eq!(cfg.timeout_secs, HARD_TIMEOUT_CEILING);
        match saved {
            Some(v) => std::env::set_var("JESSE_TIMEOUT", v),
            None => std::env::remove_var("JESSE_TIMEOUT"),
        }
    }

    #[test]
    fn shadow_backend_resolves_only_when_all_three_present() {
        let full = resolve_shadow_backend(
            Some("https://gw.example".into()),
            Some("gw-tok".into()),
            Some("fw-glm".into()),
        );
        assert_eq!(
            full,
            Some((
                "https://gw.example".to_string(),
                "gw-tok".to_string(),
                "fw-glm".to_string(),
            ))
        );
        // Every partial combination (1 or 2 of 3 set) resolves to None — the kill
        // switch: unset any one var and not a single turn is mirrored.
        let s = || Some("x".to_string());
        let partials = [
            (s(), s(), None),
            (s(), None, s()),
            (None, s(), s()),
            (s(), None, None),
            (None, s(), None),
            (None, None, s()),
            (None, None, None),
        ];
        for (b, t, m) in partials {
            assert_eq!(
                resolve_shadow_backend(b, t, m),
                None,
                "partial shadow config must resolve to None (treated as unset)"
            );
        }
    }

    #[test]
    fn shadow_sample_pct_clamps_to_0_100() {
        assert_eq!(clamp_sample_pct(0), 0);
        assert_eq!(clamp_sample_pct(50), 50);
        assert_eq!(clamp_sample_pct(100), 100);
        // Over-range saturates to 100 rather than disabling sampling.
        assert_eq!(clamp_sample_pct(101), 100);
        assert_eq!(clamp_sample_pct(1_000_000), 100);
    }

    #[test]
    fn expand_tilde_expands_leading_home_only() {
        assert_eq!(expand_tilde("~", "/Users/j"), "/Users/j");
        assert_eq!(
            expand_tilde("~/Library/Logs/x.jsonl", "/Users/j"),
            "/Users/j/Library/Logs/x.jsonl"
        );
        // An already-absolute path is untouched, as is a `~user` form.
        assert_eq!(expand_tilde("/var/log/x", "/Users/j"), "/var/log/x");
        assert_eq!(expand_tilde("~bob/x", "/Users/j"), "~bob/x");
        // Empty HOME leaves the value verbatim (no bare-"/…" default).
        assert_eq!(expand_tilde("~/x", ""), "~/x");
    }

    #[test]
    fn config_from_env_shadow_all_or_nothing_and_knobs() {
        let _g = ENV_LOCK.lock_ok();
        let keys = [
            "JESSE_SHADOW_BASE_URL",
            "JESSE_SHADOW_AUTH_TOKEN",
            "JESSE_SHADOW_MODEL",
            "JESSE_SHADOW_SAMPLE_PCT",
            "JESSE_SHADOW_LOG",
            "JESSE_SHADOW_TIMEOUT_SECS",
        ];
        let saved: Vec<(&str, Option<String>)> =
            keys.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        for k in &keys {
            std::env::remove_var(k);
        }

        // Unset by default → disarmed; knobs take their defaults.
        let cfg = Config::from_env();
        assert_eq!(cfg.shadow_backend, None);
        assert_eq!(cfg.shadow_sample_pct, 100);
        assert_eq!(cfg.shadow_timeout_secs, 120);
        assert!(
            cfg.shadow_log
                .ends_with("/Library/Logs/jesse-shadow/shadow.jsonl"),
            "default shadow log path expanded under HOME: {}",
            cfg.shadow_log
        );
        assert!(!cfg.shadow_log.starts_with('~'), "the ~ must be expanded");

        // All three set → armed triple; knobs honored + clamped.
        std::env::set_var("JESSE_SHADOW_BASE_URL", "https://gw.example");
        std::env::set_var("JESSE_SHADOW_AUTH_TOKEN", "gw-tok");
        std::env::set_var("JESSE_SHADOW_MODEL", "fw-glm");
        std::env::set_var("JESSE_SHADOW_SAMPLE_PCT", "250"); // clamps to 100
        std::env::set_var("JESSE_SHADOW_TIMEOUT_SECS", "45");
        std::env::set_var("JESSE_SHADOW_LOG", "/tmp/jesse-shadow-test/shadow.jsonl");
        let cfg = Config::from_env();
        assert_eq!(
            cfg.shadow_backend,
            Some((
                "https://gw.example".to_string(),
                "gw-tok".to_string(),
                "fw-glm".to_string(),
            ))
        );
        assert_eq!(cfg.shadow_sample_pct, 100);
        assert_eq!(cfg.shadow_timeout_secs, 45);
        assert_eq!(cfg.shadow_log, "/tmp/jesse-shadow-test/shadow.jsonl");

        // Drop one → partial → None (treated as unset); a blank counts as unset.
        std::env::remove_var("JESSE_SHADOW_MODEL");
        assert_eq!(Config::from_env().shadow_backend, None);
        std::env::set_var("JESSE_SHADOW_MODEL", "   ");
        assert_eq!(Config::from_env().shadow_backend, None);

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    #[test]
    fn session_ttl_days_defaults_to_90_and_honors_env() {
        let _g = ENV_LOCK.lock_ok();
        let saved = std::env::var("JESSE_SESSION_TTL_DAYS").ok();
        std::env::remove_var("JESSE_SESSION_TTL_DAYS");
        assert_eq!(
            Config::from_env().session_ttl_days,
            DEFAULT_SESSION_TTL_DAYS
        );
        assert_eq!(DEFAULT_SESSION_TTL_DAYS, 90);
        std::env::set_var("JESSE_SESSION_TTL_DAYS", "30");
        assert_eq!(Config::from_env().session_ttl_days, 30);
        // Unparseable falls back to the default.
        std::env::set_var("JESSE_SESSION_TTL_DAYS", "nope");
        assert_eq!(
            Config::from_env().session_ttl_days,
            DEFAULT_SESSION_TTL_DAYS
        );
        match saved {
            Some(v) => std::env::set_var("JESSE_SESSION_TTL_DAYS", v),
            None => std::env::remove_var("JESSE_SESSION_TTL_DAYS"),
        }
    }

    #[test]
    fn max_queued_honors_env_including_explicit_zero() {
        let _g = ENV_LOCK.lock_ok();
        let saved = std::env::var("JESSE_MAX_QUEUED").ok();
        // Explicit 0 is honored (floor 0 → no queue), not folded to the default.
        std::env::set_var("JESSE_MAX_QUEUED", "0");
        assert_eq!(Config::from_env().max_queued, 0);
        std::env::set_var("JESSE_MAX_QUEUED", "9");
        assert_eq!(Config::from_env().max_queued, 9);
        // Unparseable falls back to the default.
        std::env::set_var("JESSE_MAX_QUEUED", "nope");
        assert_eq!(Config::from_env().max_queued, DEFAULT_MAX_QUEUED);
        match saved {
            Some(v) => std::env::set_var("JESSE_MAX_QUEUED", v),
            None => std::env::remove_var("JESSE_MAX_QUEUED"),
        }
    }

    #[test]
    fn scratch_base_defaults_to_temp_and_honors_override() {
        let mut cfg = test_config();
        cfg.scratch_dir = None;
        assert_eq!(cfg.scratch_base(), std::env::temp_dir());
        cfg.scratch_dir = Some("/var/jesse-scratch".to_string());
        assert_eq!(cfg.scratch_base(), PathBuf::from("/var/jesse-scratch"));
    }

    #[test]
    fn vaultqa_timeout_raised_to_cover_the_measured_oss_lookup_range() {
        // Piece 2: 25 → 60. The vaultqa-v1 bake-off measured oss lookups at 10–42 s
        // wall; a 25 s ceiling would have starved most real lookups (rung-2 timeouts).
        // 60 s clears the measured 42 s max with headroom. Emergency's best-effort rung
        // gets a looser 120 s (no ladder below it).
        assert_eq!(VAULTQA_TIMEOUT_SECS, 60);
        // Must clear the measured 42 s oss lookup max (a `let` binding keeps clippy from
        // folding the const comparison to a trivially-true assert).
        let measured_oss_max_secs = 42u64;
        assert!(
            VAULTQA_TIMEOUT_SECS >= measured_oss_max_secs,
            "must clear the measured oss max"
        );
        assert_eq!(EMERGENCY_TIMEOUT_SECS, 120);
    }

    #[test]
    fn metrics_log_resolves_from_env_and_is_none_when_unset() {
        // Piece 3: JESSE_METRICS_LOG = an absolute file path; unset → None (dormant,
        // zero metrics writes), same soft-failure semantics as the other envs. A blank
        // value counts as unset via the shared `env_string` rule.
        let _g = ENV_LOCK.lock_ok();
        let saved = std::env::var("JESSE_METRICS_LOG").ok();
        std::env::remove_var("JESSE_METRICS_LOG");
        assert_eq!(Config::from_env().metrics_log, None);
        std::env::set_var("JESSE_METRICS_LOG", "/var/log/jesse/metrics.jsonl");
        assert_eq!(
            Config::from_env().metrics_log.as_deref(),
            Some("/var/log/jesse/metrics.jsonl")
        );
        std::env::set_var("JESSE_METRICS_LOG", "   ");
        assert_eq!(
            Config::from_env().metrics_log,
            None,
            "blank counts as unset"
        );
        match saved {
            Some(v) => std::env::set_var("JESSE_METRICS_LOG", v),
            None => std::env::remove_var("JESSE_METRICS_LOG"),
        }
    }

    #[test]
    fn emergency_local_defaults_off_and_only_on_enables() {
        // Piece 4: JESSE_EMERGENCY_LOCAL = on|off, default OFF. Unlike the badge/
        // probation truthiness rule (default on), this defaults OFF — only an explicit
        // truthy value enables it, so a half-configured deploy stays inert.
        let _g = ENV_LOCK.lock_ok();
        let saved = std::env::var("JESSE_EMERGENCY_LOCAL").ok();
        std::env::remove_var("JESSE_EMERGENCY_LOCAL");
        assert!(!Config::from_env().emergency_local, "default off");
        for truthy in ["on", "1", "true", "yes", "ON", " On "] {
            std::env::set_var("JESSE_EMERGENCY_LOCAL", truthy);
            assert!(
                Config::from_env().emergency_local,
                "explicit {truthy:?} enables"
            );
        }
        for falsey in ["off", "0", "false", "no", "", "  ", "garbage"] {
            std::env::set_var("JESSE_EMERGENCY_LOCAL", falsey);
            assert!(
                !Config::from_env().emergency_local,
                "{falsey:?} leaves emergency off"
            );
        }
        match saved {
            Some(v) => std::env::set_var("JESSE_EMERGENCY_LOCAL", v),
            None => std::env::remove_var("JESSE_EMERGENCY_LOCAL"),
        }
    }

    #[test]
    fn context_carry_defaults_on_and_only_explicit_falsey_disables() {
        // Context carry fixes a live defect, so it defaults ON (the badge/probation
        // truthiness rule): only an explicit off/0/false/no flips it off — the
        // rollback switch. Unset or any other value keeps it on.
        let _g = ENV_LOCK.lock_ok();
        let saved = std::env::var("JESSE_CONTEXT_CARRY").ok();
        std::env::remove_var("JESSE_CONTEXT_CARRY");
        assert!(Config::from_env().context_carry, "default on");
        for falsey in ["0", "false", "no", "off", "OFF", " Off "] {
            std::env::set_var("JESSE_CONTEXT_CARRY", falsey);
            assert!(
                !Config::from_env().context_carry,
                "explicit {falsey:?} disables (rollback)"
            );
        }
        for truthy in ["1", "true", "yes", "on", "anything-else"] {
            std::env::set_var("JESSE_CONTEXT_CARRY", truthy);
            assert!(
                Config::from_env().context_carry,
                "{truthy:?} keeps carry on"
            );
        }
        // The persistence path is a sibling of titles.json, and None with no state dir.
        let mut cfg = Config::from_env();
        cfg.state_dir = Some("/var/jesse".to_string());
        assert_eq!(
            cfg.context_file(),
            Some(PathBuf::from("/var/jesse/context.json"))
        );
        cfg.state_dir = None;
        assert_eq!(cfg.context_file(), None);
        match saved {
            Some(v) => std::env::set_var("JESSE_CONTEXT_CARRY", v),
            None => std::env::remove_var("JESSE_CONTEXT_CARRY"),
        }
    }

    // ---- Declarative `[[models]]` config + the three-source merge (Part B) -------

    /// A minimal declarative model entry with the four required fields; `token_env` names the
    /// (optional) auth-token env var. Every other field defaults.
    fn model_toml(id: &str, kind: &str, token_env: Option<&str>) -> ModelToml {
        ModelToml {
            id: Some(id.into()),
            kind: Some(kind.into()),
            base_url: Some("https://gw.example/inference".into()),
            model: Some("provider/model".into()),
            auth_token_env: token_env.map(str::to_string),
            ..Default::default()
        }
    }

    /// **A CONFIG WITH NO `wire` KEY LOADS TO EXACTLY WHAT `kind` USED TO IMPLY.**
    ///
    /// This is the compatibility claim the whole key rests on, so it is asserted rather than
    /// argued: before `wire` existed, `kind` answered two questions, and the second one
    /// ("which contract does the backend speak") had exactly one non-Anthropic answer. Every
    /// deployed config was written under that rule and none of them carry the new key, so if
    /// a single kind resolved to a different wire than it used to imply, a running bridge
    /// would fail its own startup gate on a config nobody edited.
    ///
    /// All FOUR kinds, and BOTH harnesses, because the pairing is what the startup gate
    /// refuses — a wire that is right for the model and wrong for the harness is the failure
    /// mode, and a test that only checked the model half would not see it.
    ///
    /// The health probe path is asserted in the same breath: it followed `kind` and now
    /// follows `wire`, and the two must agree for the same reason.
    #[test]
    fn a_config_with_no_wire_key_resolves_to_the_kind_derived_wire_on_both_harnesses() {
        // 1. THE AMBIENT DEFAULT, which has no config entry at all and never will.
        let opus = opus_entry();
        assert!(matches!(opus.kind, ModelKind::Ambient));
        assert_eq!(opus.wire, Wire::Messages);

        // 2. Every declarative kind, with `wire` absent, under each harness in turn.
        for harness in [CLAUDE_CODE_ID, CODEX_ID] {
            for (kind, expected_wire, expected_path) in [
                ("hosted", Wire::Messages, DEFAULT_HEALTH_PATH),
                ("local", Wire::Messages, DEFAULT_HEALTH_PATH),
                ("openai", Wire::Responses, DEFAULT_OPENAI_HEALTH_PATH),
            ] {
                let mut t = model_toml(&format!("m-{kind}"), kind, None);
                t.harness = Some(harness.to_string());
                assert!(t.wire.is_none(), "the fixture must NOT declare a wire");
                let m = registry_model_from_toml(&t, None, None)
                    .unwrap_or_else(|| panic!("{kind} on {harness} must load"));
                assert_eq!(
                    m.wire, expected_wire,
                    "kind '{kind}' on '{harness}' must keep the wire it always implied"
                );
                assert_eq!(
                    m.health.path, expected_path,
                    "kind '{kind}' on '{harness}': the probe path follows the wire"
                );
            }
        }

        // 3. AND THE PAIRINGS THE GATE THEN MAKES OF THEM are the old ones exactly: every
        //    kind-derived wire is drivable by the harness that used to accept that kind, and
        //    the one pairing that was refused before is still the one refused now.
        for (kind, on_claude, on_codex) in [
            ("hosted", true, true),
            ("local", true, true),
            ("openai", false, true),
        ] {
            let wire = Wire::default_for_kind(parse_declared_kind(kind).expect("a valid kind"));
            assert_eq!(
                ClaudeCode.supports_wire(wire),
                on_claude,
                "claude-code and kind '{kind}'"
            );
            assert_eq!(
                Codex.supports_wire(wire),
                on_codex,
                "codex and kind '{kind}'"
            );
        }

        // 4. The env-triple models take the same default when their `_WIRE` var is unset —
        //    the same rule, reached through the other door.
        let _guard = ENV_LOCK.lock_ok();
        for var in ["JESSE_MODEL_GLM_WIRE", "JESSE_MODEL_TEST_OPENAI_WIRE"] {
            std::env::remove_var(var);
        }
        assert_eq!(
            model_wire_from_env("JESSE_MODEL_GLM", "glm", ModelKind::Hosted),
            Wire::Messages
        );
        assert_eq!(
            model_wire_from_env("JESSE_MODEL_TEST_OPENAI", "test-openai", ModelKind::OpenAi),
            Wire::Responses
        );
    }

    /// The key is only worth adding if it can say something `kind` could not — so this pins
    /// the pairing that had no spelling before: a HOSTED endpoint on the Responses surface.
    ///
    /// Under the old rule that model had to be declared `openai` to get the right wire, which
    /// also declared something false about where it lives; declaring it `hosted` got it the
    /// Anthropic surface and a turn that 404s. Neither was right, and there was no third
    /// option.
    #[test]
    fn an_explicit_wire_says_what_kind_alone_could_not() {
        let mut t = model_toml("hosted-on-responses", "hosted", None);
        t.harness = Some(CODEX_ID.to_string());
        t.wire = Some("responses".to_string());
        let m = registry_model_from_toml(&t, None, None).expect("it loads");
        assert!(matches!(m.kind, ModelKind::Hosted), "hosting is unchanged");
        assert_eq!(m.wire, Wire::Responses, "the surface is what moved");
        assert_eq!(
            m.health.path, DEFAULT_OPENAI_HEALTH_PATH,
            "and the probe follows the wire, not the kind"
        );
        assert!(Codex.supports_wire(m.wire), "codex drives it");
        assert!(!ClaudeCode.supports_wire(m.wire), "claude-code does not");

        // An unrecognised value is NOT a silent third meaning: it warns and takes the
        // kind's default, and the model still loads (the startup gate is what refuses a
        // pairing, and a config typo must not take the persona file down with it).
        let mut bad = model_toml("typo", "hosted", None);
        bad.wire = Some("responsez".to_string());
        assert_eq!(
            registry_model_from_toml(&bad, None, None)
                .expect("a typo'd wire still loads the model")
                .wire,
            Wire::Messages
        );
    }

    /// The `JESSE_MODEL_*` env-triple vars, cleared so a test's registry is deterministic.
    const MODEL_ENV_VARS: [&str; 30] = [
        // The subscription-login slugs: two arm `fable` and `sonnet`, the third pins `opus`.
        "JESSE_MODEL_FABLE_MODEL",
        "JESSE_MODEL_SONNET_MODEL",
        "JESSE_MODEL_OPUS_MODEL",
        "JESSE_MODEL_GLM_BASE_URL",
        "JESSE_MODEL_GLM_AUTH_TOKEN",
        "JESSE_MODEL_GLM_MODEL",
        "JESSE_MODEL_KIMI_BASE_URL",
        "JESSE_MODEL_KIMI_AUTH_TOKEN",
        "JESSE_MODEL_KIMI_MODEL",
        "JESSE_MODEL_QWEN_BASE_URL",
        "JESSE_MODEL_QWEN_AUTH_TOKEN",
        "JESSE_MODEL_QWEN_MODEL",
        "JESSE_MODEL_MUSE_BASE_URL",
        "JESSE_MODEL_MUSE_AUTH_TOKEN",
        "JESSE_MODEL_MUSE_MODEL",
        "JESSE_MODEL_MINIMAX_BASE_URL",
        "JESSE_MODEL_MINIMAX_AUTH_TOKEN",
        "JESSE_MODEL_MINIMAX_MODEL",
        "JESSE_MODEL_GEMINI_PRO_BASE_URL",
        "JESSE_MODEL_GEMINI_PRO_AUTH_TOKEN",
        "JESSE_MODEL_GEMINI_PRO_MODEL",
        "JESSE_MODEL_GEMINI_FLASH_BASE_URL",
        "JESSE_MODEL_GEMINI_FLASH_AUTH_TOKEN",
        "JESSE_MODEL_GEMINI_FLASH_MODEL",
        "JESSE_MODEL_GEMINI_FLASH_LITE_BASE_URL",
        "JESSE_MODEL_GEMINI_FLASH_LITE_AUTH_TOKEN",
        "JESSE_MODEL_GEMINI_FLASH_LITE_MODEL",
        "JESSE_MODEL_LOCAL_BASE_URL",
        "JESSE_MODEL_LOCAL_AUTH_TOKEN",
        "JESSE_MODEL_LOCAL_MODEL",
    ];

    #[test]
    fn declarative_model_arms_only_when_its_token_env_is_set() {
        // auth_token_env is the NAME of a var; the token is resolved from the process env at
        // build time. A set var arms the model (configured, backend resolved, subagent model
        // defaulting to the main model). An unset var (or none at all) yields a
        // configured-but-unarmed entry — present in the list, not selectable.
        let _g = ENV_LOCK.lock_ok();
        std::env::set_var("JESSE_TEST_DECL_TOKEN", "sk-abc");
        let armed = registry_model_from_toml(
            &model_toml("fireworks", "hosted", Some("JESSE_TEST_DECL_TOKEN")),
            None,
            None,
        )
        .expect("a full entry parses");
        assert!(armed.configured, "a set token env arms the model");
        assert_eq!(
            armed.backend,
            Some((
                "https://gw.example/inference".into(),
                "sk-abc".into(),
                "provider/model".into()
            ))
        );
        assert_eq!(armed.subagent_model.as_deref(), Some("provider/model"));
        assert!(matches!(armed.kind, ModelKind::Hosted));
        assert_eq!(
            armed.level, DEFAULT_MODEL_LEVEL,
            "non-ambient defaults to Read"
        );

        std::env::remove_var("JESSE_TEST_DECL_TOKEN");
        let unarmed = registry_model_from_toml(
            &model_toml("fireworks", "hosted", Some("JESSE_TEST_DECL_TOKEN")),
            None,
            None,
        )
        .expect("still parses, just unarmed");
        assert!(!unarmed.configured, "an unset token env → unarmed");
        assert!(unarmed.backend.is_none(), "no backend without a token");
        assert!(
            unarmed.subagent_model.is_none(),
            "no backend-derived subagent model"
        );

        let no_env =
            registry_model_from_toml(&model_toml("fireworks", "hosted", None), None, None).unwrap();
        assert!(!no_env.configured, "no auth_token_env at all → unarmed");
    }

    #[test]
    fn parse_vision_partners_reads_the_env_form() {
        // id[:role] items, comma-separated; missing role defaults to Any; blanks skipped.
        let ps = parse_vision_partners("paddleocr:doc, qwen3-vl:general ,, solo");
        assert_eq!(ps.len(), 3);
        assert_eq!(ps[0].id, "paddleocr");
        assert_eq!(ps[0].role, VisionRole::Doc);
        assert_eq!(ps[1].id, "qwen3-vl");
        assert_eq!(ps[1].role, VisionRole::General);
        assert_eq!(ps[2].id, "solo");
        assert_eq!(ps[2].role, VisionRole::Any, "no role → any");
        // An empty/blank spec is no partners (vision off).
        assert!(parse_vision_partners("").is_empty());
        assert!(parse_vision_partners("  , ").is_empty());
        // An unknown role token widens to Any rather than dropping.
        assert_eq!(parse_vision_partners("x:bogus")[0].role, VisionRole::Any);
    }

    #[test]
    fn declarative_model_parses_vision_pairing() {
        let _g = ENV_LOCK.lock_ok();
        std::env::set_var("JESSE_TEST_VIS_TOKEN", "tok");
        let t = ModelToml {
            family: None,
            version: None,
            aliases: None,
            harness: None,
            auth_scheme: None,
            quirks: None,
            thinking: None,
            default_writes: None,
            id: Some("glm".into()),
            kind: Some("hosted".into()),
            base_url: Some("http://b".into()),
            model: Some("m".into()),
            auth_token_env: Some("JESSE_TEST_VIS_TOKEN".into()),
            vision: Some(vec![
                VisionPartnerToml {
                    id: Some("paddle".into()),
                    role: Some("doc".into()),
                },
                VisionPartnerToml {
                    id: Some("qwen".into()),
                    role: None,
                },
                VisionPartnerToml {
                    id: Some("  ".into()),
                    role: Some("general".into()),
                },
            ]),
            vision_complementary: Some(true),
            ..Default::default()
        };
        let m = registry_model_from_toml(&t, None, None).unwrap();
        assert_eq!(m.vision.len(), 2, "the blank-id partner is skipped");
        assert_eq!(m.vision[0].id, "paddle");
        assert_eq!(m.vision[0].role, VisionRole::Doc);
        assert_eq!(m.vision[1].role, VisionRole::Any, "missing role → any");
        assert!(m.vision_complementary);
        std::env::remove_var("JESSE_TEST_VIS_TOKEN");
    }

    #[test]
    fn vision_enabled_requires_a_configured_partner() {
        // A text model paired to an unconfigured helper reports no vision; configuring the
        // helper flips it on.
        let helper_unarmed = RegistryModel {
            family: None,
            effort: None,
            login_model: None,
            version: None,
            aliases: Vec::new(),
            codex: Default::default(),
            id: "vl".into(),
            label: "VL".into(),
            kind: ModelKind::Hosted,
            wire: Wire::default_for_kind(ModelKind::Hosted),
            backend: None,
            subagent_model: None,
            configured: false,
            level: Capability::Read,
            harness: CLAUDE_CODE_ID.to_string(),
            auth_scheme: None,
            quirks: DirectQuirks::default(),
            thinking: None,
            price: PriceDeck::ZERO,
            health: HealthConfig::default(),
            vision: Vec::new(),
            vision_complementary: false,
            transcription: None,
        };
        let text = RegistryModel {
            family: None,
            effort: None,
            login_model: None,
            version: None,
            aliases: Vec::new(),
            codex: Default::default(),
            id: "glm".into(),
            label: "GLM".into(),
            kind: ModelKind::Hosted,
            wire: Wire::default_for_kind(ModelKind::Hosted),
            backend: Some(("http://b".into(), "t".into(), "m".into())),
            subagent_model: Some("m".into()),
            configured: true,
            level: Capability::Read,
            harness: CLAUDE_CODE_ID.to_string(),
            auth_scheme: None,
            quirks: DirectQuirks::default(),
            thinking: None,
            price: PriceDeck::ZERO,
            health: HealthConfig::default(),
            vision: vec![VisionPartner {
                id: "vl".into(),
                role: VisionRole::Any,
            }],
            vision_complementary: false,
            transcription: None,
        };
        let reg = ModelRegistry {
            models: vec![helper_unarmed.clone(), text.clone()],
        };
        assert!(
            !reg.vision_enabled(reg.get("glm").unwrap()),
            "partner unconfigured → no vision"
        );
        let helper_armed = RegistryModel {
            backend: Some(("http://b".into(), "t".into(), "m".into())),
            configured: true,
            ..helper_unarmed
        };
        let reg2 = ModelRegistry {
            models: vec![helper_armed, text],
        };
        assert!(
            reg2.vision_enabled(reg2.get("glm").unwrap()),
            "partner configured → vision on"
        );
        assert!(reg2.vision_partner("vl").is_some());
    }

    #[test]
    fn declarative_model_parses_price_subagent_and_health_overrides() {
        let _g = ENV_LOCK.lock_ok();
        std::env::set_var("JESSE_TEST_DECL_TOKEN2", "tok");
        let t = ModelToml {
            effort: None,
            read_only: None,
            family: None,
            version: None,
            aliases: None,
            reasoning_effort: None,
            auto_compact_token_limit: None,
            harness: None,
            auth_scheme: None,
            quirks: None,
            thinking: None,
            default_writes: None,
            id: Some("codex".into()),
            label: Some("Codex".into()),
            kind: Some("local".into()),
            wire: None,
            base_url: Some("http://127.0.0.1:8900".into()),
            model: Some("gpt-5-codex".into()),
            subagent_model: Some("gpt-5-mini".into()),
            auth_token_env: Some("JESSE_TEST_DECL_TOKEN2".into()),
            level: Some("write".to_string()),
            price: Some(PriceToml {
                in_per_m: Some(2.0),
                cached_per_m: Some(0.2),
                cache_write_per_m: None,
                out_per_m: Some(8.0),
            }),
            health: Some(HealthToml {
                path: Some("/v1/messages".into()),
                interval_secs: Some(30),
                timeout_secs: Some(2),
            }),
            vision: None,
            vision_complementary: None,
            transcription: None,
        };
        let m = registry_model_from_toml(&t, None, None).unwrap();
        assert!(matches!(m.kind, ModelKind::Local));
        assert_eq!(m.label, "Codex");
        assert_eq!(
            m.subagent_model.as_deref(),
            Some("gpt-5-mini"),
            "explicit subagent override"
        );
        assert_eq!(m.level, Capability::Write, "declarative level honored");
        assert_eq!(m.price.out_per_m, 8.0);
        assert_eq!(m.health.interval_secs, 30);
        assert_eq!(m.health.timeout_secs, 2);
        std::env::remove_var("JESSE_TEST_DECL_TOKEN2");
    }

    /// The two `codex` keys reach the registry entry, and both default to "emit nothing".
    ///
    /// The default is the load-bearing half: every model declared before these keys existed
    /// carries `None` for both, so [`codex_model_args`] contributes an empty list and those
    /// turns keep the argv they always had.
    #[test]
    fn declarative_codex_tuning_parses_and_defaults_to_nothing() {
        let _g = ENV_LOCK.lock_ok();
        std::env::set_var("JESSE_TEST_ASTRA_TOKEN", "tok");

        let bare = model_toml("gpt-6.3-astra", "hosted", Some("JESSE_TEST_ASTRA_TOKEN"));
        let m = registry_model_from_toml(&bare, None, None).unwrap();
        assert_eq!(m.codex, CodexTuning::default(), "the quiet default");

        let mut t = model_toml("gpt-6.3-astra", "hosted", Some("JESSE_TEST_ASTRA_TOKEN"));
        t.reasoning_effort = Some("  XHigh ".into());
        t.auto_compact_token_limit = Some(272_000);
        let m = registry_model_from_toml(&t, None, None).unwrap();
        assert_eq!(
            m.codex.reasoning_effort,
            Some(ReasoningEffort::XHigh),
            "trimmed and case-folded like every other declarative value"
        );
        assert_eq!(m.codex.auto_compact_token_limit, Some(272_000));

        std::env::remove_var("JESSE_TEST_ASTRA_TOKEN");
    }

    /// A BAD `reasoning_effort` DOES NOT TAKE THE MODEL OUT OF THE REGISTRY — the startup
    /// gate refuses it instead.
    ///
    /// The split is deliberate and matches `level` three fields up: this function's contract
    /// is that an optional tuning key with a typo in it must not silently delete a model from
    /// the picker, and `validate_model_config` is what turns the typo into a loud startup
    /// error naming the model and the value. A model that vanished here would be a config
    /// error reported as an absence.
    #[test]
    fn a_bad_reasoning_effort_keeps_the_model_and_emits_nothing() {
        let _g = ENV_LOCK.lock_ok();
        std::env::set_var("JESSE_TEST_ASTRA_TOKEN2", "tok");

        let mut t = model_toml("gpt-6.3-astra", "hosted", Some("JESSE_TEST_ASTRA_TOKEN2"));
        t.reasoning_effort = Some("ludicrous".into());
        let m = registry_model_from_toml(&t, None, None)
            .expect("a typo in an optional tuning key must not drop the entry");
        assert_eq!(m.id, "gpt-6.3-astra");
        assert_eq!(
            m.codex.reasoning_effort, None,
            "an unparsed effort asks for nothing rather than guessing"
        );

        // `none` is not a quiet synonym for the default either — same treatment, and the
        // gate is what explains the remedy.
        t.reasoning_effort = Some("none".into());
        let m = registry_model_from_toml(&t, None, None).unwrap();
        assert_eq!(m.codex.reasoning_effort, None);

        std::env::remove_var("JESSE_TEST_ASTRA_TOKEN2");
    }

    /// AN OPENAI-KIND ENTRY NEEDS NO `health` BLOCK TO BE PROBEABLE.
    ///
    /// The default probe path follows the KIND, because the default is a statement about
    /// which API the `base_url` serves and that is exactly what the kind names. Without this,
    /// an operator who declares an OpenAI-surface model and omits the health block gets
    /// `/v1/messages` posted at an OpenAI root, a 404, `unknown-model`, and a model that is
    /// configured, armed, correct — and permanently unselectable for a reason nothing in
    /// their config file mentions.
    #[test]
    fn an_openai_kind_model_defaults_its_probe_to_the_openai_path() {
        let _g = ENV_LOCK.lock_ok();
        std::env::set_var("JESSE_TEST_OPENAI_TOKEN", "tok");
        let mut t = model_toml("kimi-on-codex", "openai", Some("JESSE_TEST_OPENAI_TOKEN"));
        t.harness = Some("codex".into());

        let m = registry_model_from_toml(&t, None, None).expect("openai is a valid kind");
        assert!(matches!(m.kind, ModelKind::OpenAi));
        assert_eq!(m.harness, "codex");
        assert_eq!(m.health.path, "/chat/completions");

        // An explicit path still wins — the kind supplies a DEFAULT, not a policy.
        t.health = Some(HealthToml {
            path: Some("/responses".into()),
            interval_secs: None,
            timeout_secs: None,
        });
        let explicit = registry_model_from_toml(&t, None, None).expect("a model");
        assert_eq!(explicit.health.path, "/responses");

        // And an Anthropic-surface kind is untouched by any of it.
        let hosted = registry_model_from_toml(
            &model_toml("h", "hosted", Some("JESSE_TEST_OPENAI_TOKEN")),
            None,
            None,
        )
        .expect("a model");
        assert_eq!(hosted.health.path, "/v1/messages");
        std::env::remove_var("JESSE_TEST_OPENAI_TOKEN");
    }

    #[test]
    fn declarative_model_rejects_missing_fields_and_reserved_kind() {
        // A missing required field → the entry is skipped (None), never a partial model.
        let mut missing_model = model_toml("x", "hosted", Some("V"));
        missing_model.model = None;
        assert!(registry_model_from_toml(&missing_model, None, None).is_none());
        // `ambient` is reserved for the built-in opus; an unknown kind is invalid too.
        assert!(
            registry_model_from_toml(&model_toml("x", "ambient", Some("V")), None, None).is_none()
        );
        assert!(
            registry_model_from_toml(&model_toml("x", "banana", Some("V")), None, None).is_none()
        );
    }

    #[test]
    fn upsert_replaces_by_id_in_place_and_protects_the_ambient_default() {
        // The merge primitive: later overrides earlier BY ID (in place, stable order), a new
        // id appends, and the ambient `opus` is never replaceable.
        let mut models = vec![
            opus_entry(),
            glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None),
        ]; // glm unconfigured (no env)
        let mut decl_glm = model_toml("glm", "hosted", None);
        decl_glm.label = Some("Declared GLM".into());
        upsert_model(
            &mut models,
            registry_model_from_toml(&decl_glm, None, None).unwrap(),
        );
        assert_eq!(models.len(), 2, "same id replaces in place, not appends");
        assert_eq!(models[1].id, "glm");
        assert_eq!(models[1].label, "Declared GLM", "later source wins by id");

        upsert_model(
            &mut models,
            registry_model_from_toml(&model_toml("fw", "hosted", None), None, None).unwrap(),
        );
        assert_eq!(models.len(), 3, "a new id appends");

        // An entry that tries to redefine opus is refused; opus stays the built-in ambient.
        let fake_opus =
            registry_model_from_toml(&model_toml("opus", "hosted", None), None, None).unwrap();
        upsert_model(&mut models, fake_opus);
        assert_eq!(models.iter().filter(|m| m.id == "opus").count(), 1);
        assert!(
            matches!(models[0].kind, ModelKind::Ambient),
            "opus stays ambient"
        );
    }

    /// THE MIGRATION PROPERTY, from the direction that actually breaks: a device that
    /// persisted the OLD versioned id before the family rename.
    ///
    /// `model.json` holds a bare string, so a rename orphans it and
    /// `State::resolve_active_model` degrades silently to the ambient default — the operator
    /// finds themselves back on opus with nothing said. This starts from exactly that
    /// persisted string and asserts it still resolves to the family entry.
    #[test]
    fn a_selection_persisted_under_an_old_versioned_id_still_resolves() {
        let _g = ENV_LOCK.lock_ok();
        for var in [
            "JESSE_MODEL_GLM_AUTH_TOKEN",
            "JESSE_MODEL_KIMI_AUTH_TOKEN",
            "JESSE_MODEL_GLM_VERSION",
            "JESSE_MODEL_KIMI_VERSION",
        ] {
            std::env::remove_var(var);
        }
        let registry = ModelRegistry::from_env("/nonexistent-home");

        // What a pre-rename device wrote into `model.json`, verbatim. The two Codex-surface
        // Kimi ids land on the SURVIVING Kimi entry: that entry was retired (one model, one
        // harness), and a device that had selected it must not fall back to the default.
        for (persisted, family) in [
            ("glm-5.2", "glm"),
            ("kimi-k3", "kimi"),
            ("kimi-k3-codex", "kimi"),
            ("kimi-codex", "kimi"),
        ] {
            let resolved = registry
                .get(persisted)
                .unwrap_or_else(|| panic!("persisted id '{persisted}' resolves to nothing"));
            assert_eq!(
                resolved.id, family,
                "'{persisted}' must resolve to the family entry"
            );
            assert_eq!(registry.canonical_id(persisted), Some(family));
        }

        // ...and the new ids resolve to themselves, which is what the endpoints persist back.
        for family in ["glm", "kimi", "qwen", "local", "opus"] {
            assert_eq!(registry.canonical_id(family), Some(family));
        }
        // …and the surviving Kimi entry is the Anthropic-surface one, so the retired id
        // resolves to a claude-code turn rather than to a codex child.
        assert_eq!(
            registry.get("kimi-codex").map(|m| m.harness.as_str()),
            Some(CLAUDE_CODE_ID)
        );
    }

    /// THE KIMI ENTRY IS LABELLED FOR WHAT IT RUNS: K3.1 Pro since 0.195.0. With no
    /// `JESSE_MODEL_KIMI_VERSION` the picker must say "Kimi K3.1 Pro", or a K3.1 Pro reply
    /// would carry a K3 badge.
    #[test]
    fn the_kimi_entry_is_labelled_kimi_k3p1_pro() {
        let _g = ENV_LOCK.lock_ok();
        let saved = std::env::var("JESSE_MODEL_KIMI_VERSION").ok();
        std::env::remove_var("JESSE_MODEL_KIMI_VERSION");

        let m = kimi_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None);
        assert_eq!(m.label, "Kimi K3.1 Pro");
        assert_eq!(m.version.as_deref(), Some("K3.1 Pro"));

        if let Some(v) = saved {
            std::env::set_var("JESSE_MODEL_KIMI_VERSION", v);
        }
    }

    /// A device that stored `kimi-k3` lands on the UPGRADED entry: the alias resolves to
    /// `kimi`, and `kimi` now runs K3.1 Pro rather than the model the device chose by name.
    #[test]
    fn a_stored_kimi_k3_selection_resolves_to_the_k3p1_pro_entry() {
        let _g = ENV_LOCK.lock_ok();
        let vars = [
            "JESSE_CONFIG",
            "JESSE_MODEL_KIMI_AUTH_TOKEN",
            "JESSE_MODEL_KIMI_BASE_URL",
            "JESSE_MODEL_KIMI_MODEL",
            "JESSE_MODEL_KIMI_VERSION",
        ];
        let saved: Vec<(&str, Option<String>)> =
            vars.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        for k in vars {
            std::env::remove_var(k);
        }
        std::env::set_var("JESSE_CONFIG", "/nonexistent/jesse.local.toml");
        std::env::set_var("JESSE_MODEL_KIMI_AUTH_TOKEN", "fw-kimi");

        let registry = ModelRegistry::from_env("");
        let m = registry.get("kimi-k3").expect("'kimi-k3' resolves");
        assert_eq!(m.id, "kimi");
        assert_eq!(registry.canonical_id("kimi-k3"), Some("kimi"));
        assert_eq!(m.label, "Kimi K3.1 Pro");
        assert_eq!(
            m.backend.as_ref().map(|(_, _, slug)| slug.as_str()),
            Some("accounts/fireworks/models/kimi-k3p1-pro")
        );

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    /// THE FALLBACK REVIEWER SHARES NOTHING WITH CODEX. `kimi` is
    /// `[hostrun] fallback_reviewers`' default because a Codex outage cannot reach it: it runs
    /// on the Claude Code harness, not Codex; its turn and its probe go to Fireworks with its own
    /// key, not to the local gateway or the ChatGPT login; and its health is its own entry in the
    /// store. So with `codex-write` marked unhealthy, as it was all of 2026-11-28, `kimi` still
    /// passes the reviewer check.
    #[test]
    fn kimi_reviews_on_its_own_path_and_stays_healthy_when_codex_is_down() {
        use crate::health::{probe_targets, HealthStatus, HealthStore};
        let _g = ENV_LOCK.lock_ok();
        let vars = [
            "JESSE_CONFIG",
            "JESSE_MODEL_KIMI_AUTH_TOKEN",
            "JESSE_MODEL_KIMI_BASE_URL",
            "JESSE_MODEL_KIMI_MODEL",
            "JESSE_MODEL_KIMI_READ_ONLY",
        ];
        let saved: Vec<(&str, Option<String>)> =
            vars.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        for k in vars {
            std::env::remove_var(k);
        }
        std::env::set_var("JESSE_CONFIG", "/nonexistent/jesse.local.toml");
        std::env::set_var("JESSE_MODEL_KIMI_AUTH_TOKEN", "fw-kimi");
        let mut registry = ModelRegistry::from_env("");
        // `codex-write` exactly as the live config declares it.
        let mut codex = ModelRegistry::opus_only().default_model().clone();
        codex.id = "codex-write".into();
        codex.label = "Codex".into();
        codex.kind = ModelKind::Hosted;
        codex.harness = CODEX_ID.to_string();
        codex.backend = Some((
            "http://127.0.0.1:9100".into(),
            "gateway".into(),
            "gpt-6.3-astra".into(),
        ));
        codex.configured = true;
        registry.models.push(codex);

        let kimi = registry.get("kimi").unwrap();
        assert_eq!(kimi.harness, CLAUDE_CODE_ID, "not the Codex harness");
        let targets = probe_targets(&registry, Path::new("/codex-home"));
        let k = targets.iter().find(|t| t.id == "kimi").unwrap();
        let c = targets.iter().find(|t| t.id == "codex-write").unwrap();
        assert_eq!(k.base_url, FIREWORKS_ANTHROPIC_BASE_URL);
        assert_eq!(k.codex_login, None, "its health is not the ChatGPT login");
        assert!(c.codex_login.is_some());
        assert_ne!(k.base_url, c.base_url, "no shared route");
        assert_ne!(k.auth_token, c.auth_token, "no shared credential");

        let mut cfg = test_config();
        cfg.model_registry = registry;
        let health = HealthStore::seeded(&cfg.model_registry);
        health.set(
            "codex-write",
            HealthStatus {
                healthy: false,
                checked_at_ms: 1,
                latency_ms: Some(3),
                last_error_class: Some("not-logged-in".into()),
                tolerated_4xx_streak: 0,
                ever_passed: false,
            },
        );
        assert_eq!(
            crate::hostrun::check_reviewer(&cfg, &health, "codex-write").unwrap_err(),
            "reviewer \"codex-write\" is unhealthy right now"
        );
        let (info, cap) = crate::hostrun::check_reviewer(&cfg, &health, "kimi").unwrap();
        assert_eq!(
            (info.id.as_str(), info.label.as_str(), info.harness.as_str()),
            ("kimi", "Kimi K3.1 Pro", CLAUDE_CODE_ID)
        );
        assert_eq!(cap, Capability::Read, "read only, as every reviewer");

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    /// An exact id BEATS an alias, so a stale alias can never shadow a real entry and
    /// silently send a turn to another backend.
    #[test]
    fn an_exact_id_wins_over_another_entrys_alias() {
        let mut a = glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None);
        a.id = "shadow".to_string();
        a.aliases = vec!["kimi".to_string()];
        let b = kimi_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None);
        // Alias-holder FIRST, so an order-dependent single-pass lookup would pick it.
        let registry = ModelRegistry { models: vec![a, b] };
        assert_eq!(registry.get("kimi").map(|m| m.id.as_str()), Some("kimi"));
    }

    /// THE ACCEPTANCE, exercised end to end: repointing a family at a new backend version
    /// moves the slug, the version string and the picker label TOGETHER, from configuration
    /// alone — no code change, no release.
    #[test]
    fn repointing_a_family_moves_slug_version_and_label_together() {
        let _g = ENV_LOCK.lock_ok();
        std::env::set_var("JESSE_MODEL_GLM_AUTH_TOKEN", "tok");
        for var in [
            "JESSE_MODEL_GLM_MODEL",
            "JESSE_MODEL_GLM_VERSION",
            "JESSE_MODEL_GLM_PRICE_CACHED",
        ] {
            std::env::remove_var(var);
        }

        // The built-in default is GLM 5.4 now — the bump this whole mechanism was built for,
        // made in code once so an operator does not have to make it in every plist.
        let before = glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None);
        assert_eq!(before.label, "GLM 5.4");
        assert_eq!(before.version.as_deref(), Some("5.4"));
        assert_eq!(
            before.backend.as_ref().map(|(_, _, m)| m.as_str()),
            Some("accounts/fireworks/models/glm-5p4")
        );

        // The configuration change a version move costs, in the direction a deploy that is
        // not ready for 5.4 needs: pin back. Three lines, because 5.2's cached rate differs.
        std::env::set_var("JESSE_MODEL_GLM_MODEL", "accounts/fireworks/models/glm-5p2");
        std::env::set_var("JESSE_MODEL_GLM_VERSION", "5.2");
        std::env::set_var("JESSE_MODEL_GLM_PRICE_CACHED", "0.14");
        let after = glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None);

        assert_eq!(after.id, "glm", "the id does not move with the version");
        assert_eq!(after.label, "GLM 5.2");
        assert_eq!(after.version.as_deref(), Some("5.2"));
        assert_eq!(
            after.backend.as_ref().map(|(_, _, m)| m.as_str()),
            Some("accounts/fireworks/models/glm-5p2")
        );
        assert_eq!(
            after.price.cached_per_m, 0.14,
            "GLM's deck is env-overridable"
        );
        // The old id keeps resolving across the move — an alias is about the ID, not the
        // version it was named after.
        assert!(after.aliases.iter().any(|a| a == "glm-5.2"));

        for var in [
            "JESSE_MODEL_GLM_AUTH_TOKEN",
            "JESSE_MODEL_GLM_MODEL",
            "JESSE_MODEL_GLM_VERSION",
            "JESSE_MODEL_GLM_PRICE_CACHED",
        ] {
            std::env::remove_var(var);
        }
    }

    /// A blank `_VERSION` means "no version to show", not an empty version — so the label is
    /// the family alone and carries no trailing space.
    #[test]
    fn a_blank_version_override_renders_the_family_alone() {
        let _g = ENV_LOCK.lock_ok();
        std::env::set_var("JESSE_MODEL_GLM_VERSION", "   ");
        let m = glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None);
        assert_eq!(m.version, None);
        assert_eq!(m.label, "GLM");
        std::env::remove_var("JESSE_MODEL_GLM_VERSION");
    }

    /// The label derivation, including the parenthetical note that tells two entries of one
    /// family apart WITHOUT displacing the version.
    #[test]
    fn a_label_is_family_then_version_then_note() {
        assert_eq!(derive_model_label("GLM", Some("5.3"), None), "GLM 5.3");
        assert_eq!(derive_model_label("Local", None, None), "Local");
        assert_eq!(
            derive_model_label("Kimi", Some("K3"), Some("(Codex)")),
            "Kimi K3 (Codex)"
        );
        assert_eq!(derive_model_label("Qwen", Some("  "), None), "Qwen");
    }

    /// A declarative entry gets the same derivation, and an explicit `label` still wins
    /// outright (the operator asking for a fixed string).
    #[test]
    fn a_declarative_entry_derives_its_label_from_family_and_version() {
        let mut t = model_toml("qwen", "hosted", None);
        t.family = Some("Qwen".into());
        t.version = Some("3.5".into());
        t.aliases = Some(vec!["qwen-3".into(), "  ".into()]);
        let m = registry_model_from_toml(&t, None, None).unwrap();
        assert_eq!(m.label, "Qwen 3.5");
        assert_eq!(m.version.as_deref(), Some("3.5"));
        assert_eq!(m.aliases, vec!["qwen-3".to_string()], "blanks are dropped");

        // No `family`: the id stands in for it.
        let mut bare = model_toml("qwen", "hosted", None);
        bare.version = Some("3.5".into());
        assert_eq!(
            registry_model_from_toml(&bare, None, None).unwrap().label,
            "qwen 3.5"
        );

        // An explicit label wins.
        t.label = Some("Whatever I Say".into());
        assert_eq!(
            registry_model_from_toml(&t, None, None).unwrap().label,
            "Whatever I Say"
        );
    }

    /// A `[[models]]` entry written against an OLD versioned id still OVERRIDES the built-in
    /// it names, rather than appearing beside it as a second entry — and the replacement
    /// inherits every name its predecessor answered to.
    #[test]
    fn a_declarative_entry_naming_an_old_id_overrides_the_family_entry() {
        let mut models = vec![
            opus_entry(),
            glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None),
        ];
        let mut decl = model_toml("glm-5.2", "hosted", None);
        decl.label = Some("My GLM".into());
        upsert_model(
            &mut models,
            registry_model_from_toml(&decl, None, None).unwrap(),
        );
        assert_eq!(models.len(), 2, "an override, not a second GLM");
        assert_eq!(models[1].id, "glm-5.2", "the operator's id stands");
        assert_eq!(models[1].label, "My GLM");
        let registry = ModelRegistry { models };
        assert_eq!(
            registry.canonical_id("glm"),
            Some("glm-5.2"),
            "the replaced entry's own id keeps resolving"
        );
    }

    #[test]
    fn from_env_with_no_model_config_is_todays_behavior_opus_only_selectable() {
        // With no JESSE_MODEL_* and no [[models]], the ONLY selectable (configured) model is
        // opus — byte-for-byte today: opus present + configured, and the built-in env-triple
        // placeholders (glm/kimi/qwen/muse/minimax/local) present but UNCONFIGURED (not selectable). No
        // declarative entry appears.
        let _g = ENV_LOCK.lock_ok();
        let saved: Vec<(&str, Option<String>)> = MODEL_ENV_VARS
            .iter()
            .chain(["JESSE_CONFIG", "JESSE_STATE_DIR"].iter())
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        for k in MODEL_ENV_VARS {
            std::env::remove_var(k);
        }
        std::env::remove_var("JESSE_STATE_DIR");
        std::env::set_var("JESSE_CONFIG", "/nonexistent/jesse.local.toml");

        let r = ModelRegistry::from_env("");
        assert_eq!(r.models[0].id, "opus");
        assert!(matches!(r.models[0].kind, ModelKind::Ambient));
        assert!(r.is_configured("opus"), "opus is the only configured model");
        for id in [
            "glm",
            "glm-5.2",
            "kimi",
            "kimi-k3",
            "kimi-k3-codex",
            "kimi-codex",
            "qwen",
            "muse",
            // Borrows a Fireworks key when there is one; with none, unarmed like the rest.
            "minimax",
            // The three Gemini entries, present and — with no token set — unarmed, exactly
            // like the Fireworks families above them. Being on a different harness changes
            // nothing about this property.
            "gemini-pro",
            "gemini-flash",
            "gemini-flash-lite",
            // Registered on the subscription login, and — with no slug set — not armed. This is
            // the property the whole stage keeps: no model configuration means opus alone is
            // selectable.
            "fable",
            "sonnet",
            "local",
        ] {
            let m = r
                .get(id)
                .unwrap_or_else(|| panic!("{id} preserved as a placeholder"));
            assert!(
                !m.configured,
                "{id} is present but not configured with no env"
            );
        }
        // One entry per family: the retired `kimi-codex` is an alias above, not a row here.
        assert_eq!(
            r.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            [
                "opus",
                "fable",
                "sonnet",
                "glm",
                "kimi",
                "qwen",
                "muse",
                "minimax",
                "gemini-pro",
                "gemini-flash",
                "gemini-flash-lite",
                "local"
            ],
            "no declarative entries appear with no config"
        );

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    /// ONE MODEL, ONE HARNESS. Each built-in model is registered once, and every Fireworks
    /// family sits on the Anthropic surface because Fireworks serves all five there: Kimi was
    /// run through a resumed two-turn tool loop on the pinned CLI on 2026-09-10, Muse Spark Open
    /// through a `tool_use` round trip on 2026-10-15, MiniMax M4 and Qwen 4 Max on 2026-12-23,
    /// GLM 5.4 on 2027-01-02.
    ///
    /// What this replaces is a test asserting the opposite: two Kimi entries, one per surface,
    /// told apart by a parenthetical in the label. That was two containment postures behind one
    /// choice, and a person picking between them was being asked about transports, not models.
    #[test]
    fn each_built_in_model_is_registered_once_on_one_harness() {
        let _g = ENV_LOCK.lock_ok();
        let extra = [
            "JESSE_CONFIG",
            "JESSE_STATE_DIR",
            "JESSE_MODEL_GLM_VERSION",
            "JESSE_MODEL_KIMI_VERSION",
            "JESSE_MODEL_QWEN_VERSION",
            "JESSE_MODEL_MUSE_VERSION",
            "JESSE_MODEL_MINIMAX_VERSION",
        ];
        let saved: Vec<(&str, Option<String>)> = MODEL_ENV_VARS
            .iter()
            .chain(extra.iter())
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        for k in MODEL_ENV_VARS.iter().chain(extra.iter()) {
            std::env::remove_var(k);
        }
        std::env::set_var("JESSE_CONFIG", "/nonexistent/jesse.local.toml");
        // Each family is armed by ITS OWN variable, and the five are spelled the same way.
        std::env::set_var("JESSE_MODEL_GLM_AUTH_TOKEN", "fw-glm");
        std::env::set_var("JESSE_MODEL_KIMI_AUTH_TOKEN", "fw-kimi");
        std::env::set_var("JESSE_MODEL_QWEN_AUTH_TOKEN", "fw-qwen");
        std::env::set_var("JESSE_MODEL_MUSE_AUTH_TOKEN", "fw-muse");
        std::env::set_var("JESSE_MODEL_MINIMAX_AUTH_TOKEN", "fw-minimax");

        let r = ModelRegistry::from_env("");
        for (id, token, slug, label) in [
            (
                "glm",
                "fw-glm",
                "accounts/fireworks/models/glm-5p4",
                "GLM 5.4",
            ),
            (
                "kimi",
                "fw-kimi",
                "accounts/fireworks/models/kimi-k3p1-pro",
                "Kimi K3.1 Pro",
            ),
            (
                "qwen",
                "fw-qwen",
                "accounts/fireworks/models/qwen4-max",
                "Qwen 4 Max",
            ),
            (
                "muse",
                "fw-muse",
                "accounts/fireworks/models/muse-spark-open",
                "Muse Spark Open",
            ),
            (
                "minimax",
                "fw-minimax",
                "accounts/fireworks/models/minimax-m4",
                "MiniMax M4",
            ),
        ] {
            let m = r.get(id).unwrap_or_else(|| panic!("{id} is registered"));
            assert!(m.configured, "{id} arms from its own token");
            assert_eq!(m.harness, CLAUDE_CODE_ID, "{id} runs on claude-code");
            assert!(matches!(m.kind, ModelKind::Hosted), "{id}");
            assert_eq!(m.wire, Wire::Messages, "{id} speaks /v1/messages");
            assert_eq!(
                m.health.path, "/v1/messages",
                "{id} probes the surface it runs on"
            );
            assert_eq!(
                m.backend
                    .as_ref()
                    .map(|(b, t, s)| (b.as_str(), t.as_str(), s.as_str())),
                Some((FIREWORKS_ANTHROPIC_BASE_URL, token, slug)),
                "{id}'s triple"
            );
            assert_eq!(
                m.subagent_model.as_deref(),
                Some(slug),
                "{id}'s subagents follow the switch"
            );
            assert_eq!(m.label, label, "{id}'s label is derived from its version");
        }

        // ONCE each: no two entries run the same slug, and nothing built in is a codex entry.
        let slugs: Vec<&str> = r
            .models
            .iter()
            .filter_map(|m| m.backend.as_ref().map(|(_, _, s)| s.as_str()))
            .collect();
        let unique: std::collections::HashSet<&str> = slugs.iter().copied().collect();
        assert_eq!(
            slugs.len(),
            unique.len(),
            "a model registered twice: {slugs:?}"
        );
        // NARROWED FROM "every built-in entry is a claude-code entry", which is what this
        // assertion spelled when `direct` was not yet a harness a built-in model could name —
        // its own message says what it was protecting, and that was never claude-code as such.
        // The three Gemini entries run on `direct` out of necessity (Google serves no Messages
        // surface for a CLI harness to reach), so the old spelling would assert this change
        // away rather than catch a regression. What it guards is unchanged: nothing built in
        // is a codex entry, and each Fireworks family is asserted claude-code by id in the
        // loop above, which is the stronger check.
        assert!(
            r.models.iter().all(|m| m.harness != CODEX_ID),
            "no built-in entry runs on codex: {:?}",
            r.models
                .iter()
                .map(|m| (&m.id, &m.harness))
                .collect::<Vec<_>>()
        );

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    /// The retired Codex-surface Kimi entry's variables arm NOTHING, and the id still resolves.
    ///
    /// A deploy that gave the two Kimi entries separate keys exported
    /// `JESSE_MODEL_KIMI_CODEX_AUTH_TOKEN`. That variable must not quietly arm the surviving
    /// entry — `kimi` is armed by `JESSE_MODEL_KIMI_AUTH_TOKEN`, and a second name for the same
    /// switch is exactly the drift this retirement removes. It is named by the startup warning
    /// instead, so the operator learns it is dead rather than discovering it.
    #[test]
    fn the_retired_codex_kimi_variables_arm_nothing() {
        let _g = ENV_LOCK.lock_ok();
        let extra = [
            "JESSE_CONFIG",
            "JESSE_STATE_DIR",
            "JESSE_MODEL_KIMI_CODEX_AUTH_TOKEN",
        ];
        let saved: Vec<(&str, Option<String>)> = MODEL_ENV_VARS
            .iter()
            .chain(extra.iter())
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        for k in MODEL_ENV_VARS.iter().chain(extra.iter()) {
            std::env::remove_var(k);
        }
        std::env::set_var("JESSE_CONFIG", "/nonexistent/jesse.local.toml");
        std::env::set_var("JESSE_MODEL_KIMI_CODEX_AUTH_TOKEN", "fw-codex-only");

        let r = ModelRegistry::from_env("");
        let kimi = r.get("kimi-codex").expect("the retired id still resolves");
        assert_eq!(kimi.id, "kimi", "…to the surviving Kimi entry");
        assert!(!kimi.configured, "and the retired variable did not arm it");
        assert!(
            RETIRED_KIMI_CODEX_ENV.contains(&"JESSE_MODEL_KIMI_CODEX_AUTH_TOKEN"),
            "the startup warning names the variable a separate-keys deploy set"
        );

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    /// Each Fireworks deck is ITS OWN model's published deck, cached rate included.
    ///
    /// A missing field is read as ZERO, which does not mean "unknown", it means "free": every
    /// cache read on that model would be silently under-reported, and on a long conversation
    /// cache reads are most of the input. GLM is the trap — 5.3 and 5.4 kept 5.2's input and
    /// output rates but not its cached rate, so a deck copied forward would look right at a glance.
    #[test]
    fn each_fireworks_deck_is_its_own_models_published_deck() {
        let _g = ENV_LOCK.lock_ok();
        let price_vars: Vec<String> = ["GLM", "KIMI", "QWEN"]
            .iter()
            .flat_map(|id| {
                ["IN", "CACHED", "OUT", "CACHE_WRITE"]
                    .iter()
                    .map(move |f| format!("JESSE_MODEL_{id}_PRICE_{f}"))
            })
            .collect();
        let saved: Vec<(String, Option<String>)> = price_vars
            .iter()
            .map(|k| (k.clone(), std::env::var(k).ok()))
            .collect();
        for k in &price_vars {
            std::env::remove_var(k);
        }

        let deck = |m: RegistryModel| (m.price.in_per_m, m.price.cached_per_m, m.price.out_per_m);
        let glm = deck(glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None));
        let kimi = deck(kimi_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None));
        let qwen = deck(qwen_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None));
        assert_eq!(glm, (1.40, 0.26, 4.40), "GLM 5.4");
        assert_eq!(kimi, (2.00, 0.20, 10.00), "Kimi K3.1 Pro");
        assert_eq!(qwen, (1.50, 0.075, 4.50), "Qwen 4 Max");
        assert_ne!(
            glm.1, FW_GLM_CACHED_PER_M,
            "GLM 5.2's cached rate carried forward onto 5.4"
        );
        for (name, d) in [("glm", glm), ("kimi", kimi), ("qwen", qwen)] {
            assert!(d.1 > 0.0, "{name} ships with no cached rate: {d:?}");
        }

        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(&k, val),
                None => std::env::remove_var(&k),
            }
        }
    }

    /// GLM 5.3 IS ONE PIN AWAY: the slug, version and price variables bring back the old entry
    /// whole (label, deck, and the effort scale measured on 5.3), and the id does not move. The
    /// prices set here differ from both built-in decks, so the test proves each variable is
    /// read: 5.3 and 5.4 cost the same.
    #[test]
    fn glm_pins_back_to_5p3_from_the_environment() {
        let _g = ENV_LOCK.lock_ok();
        let vars = [
            ("JESSE_MODEL_GLM_BASE_URL", None),
            ("JESSE_MODEL_GLM_AUTH_TOKEN", Some("fw-glm")),
            (
                "JESSE_MODEL_GLM_MODEL",
                Some("accounts/fireworks/models/glm-5p3"),
            ),
            ("JESSE_MODEL_GLM_VERSION", Some("5.3")),
            ("JESSE_MODEL_GLM_PRICE_IN", Some("1.41")),
            ("JESSE_MODEL_GLM_PRICE_CACHED", Some("0.27")),
            ("JESSE_MODEL_GLM_PRICE_OUT", Some("4.41")),
            ("JESSE_MODEL_GLM_PRICE_CACHE_WRITE", None),
            ("JESSE_MODEL_GLM_EFFORT", None),
        ];
        let saved = vars.map(|(k, _)| (k, std::env::var(k).ok()));
        for (k, v) in vars {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        let m = glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None);
        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        assert_eq!((m.id.as_str(), m.label.as_str()), ("glm", "GLM 5.3"));
        let slug = "accounts/fireworks/models/glm-5p3";
        assert_eq!(m.backend.expect("armed").2, slug);
        assert_eq!(m.subagent_model.as_deref(), Some(slug));
        assert_eq!(
            (m.price.in_per_m, m.price.cached_per_m, m.price.out_per_m),
            (1.41, 0.27, 4.41)
        );
        assert_eq!(
            m.effort,
            Some(EffortScale::scale(&["low", "high", "max"], "high"))
        );
    }

    /// UNTIL FIREWORKS RETIRES IT, 3.8 MAX IS ONE PIN AWAY: the slug, version and price variables
    /// bring back the old entry whole (label, deck, and the effort scale measured on 3.8), and
    /// the id does not move.
    #[test]
    fn qwen_pins_back_to_3p8_max_from_the_environment() {
        let _g = ENV_LOCK.lock_ok();
        let vars = [
            ("JESSE_MODEL_QWEN_BASE_URL", None),
            ("JESSE_MODEL_QWEN_AUTH_TOKEN", Some("fw-qwen")),
            (
                "JESSE_MODEL_QWEN_MODEL",
                Some("accounts/fireworks/models/qwen3p8-max"),
            ),
            ("JESSE_MODEL_QWEN_VERSION", Some("3.8 Max")),
            ("JESSE_MODEL_QWEN_PRICE_IN", Some("2.00")),
            ("JESSE_MODEL_QWEN_PRICE_CACHED", Some("0.25")),
            ("JESSE_MODEL_QWEN_PRICE_OUT", Some("6.00")),
            ("JESSE_MODEL_QWEN_PRICE_CACHE_WRITE", None),
            ("JESSE_MODEL_QWEN_EFFORT", None),
        ];
        let saved = vars.map(|(k, _)| (k, std::env::var(k).ok()));
        for (k, v) in vars {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        let m = qwen_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None);
        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        assert_eq!((m.id.as_str(), m.label.as_str()), ("qwen", "Qwen 3.8 Max"));
        let slug = "accounts/fireworks/models/qwen3p8-max";
        assert_eq!(m.backend.expect("armed").2, slug);
        assert_eq!(m.subagent_model.as_deref(), Some(slug));
        assert_eq!(
            (m.price.in_per_m, m.price.cached_per_m, m.price.out_per_m),
            (2.00, 0.25, 6.00)
        );
        assert_eq!(
            m.effort,
            Some(EffortScale::scale(&["low", "high", "max"], "high"))
        );
    }

    // ---- Muse Spark Open ----------------------------------------------------------------
    //
    // Every Muse test reaches the entry through `ModelRegistry::from_env` and compares against
    // literal values, never through `muse_env_entry` or the deck constants, so it still
    // compiles — and fails — on a bridge that has no Muse entry at all.

    /// Every variable a Muse test touches, saved, cleared, and put back by [`muse_registry`].
    const MUSE_TEST_ENV: [&str; 17] = [
        "JESSE_CONFIG",
        "JESSE_STATE_DIR",
        "JESSE_HEALTH_TIMEOUT_SECS",
        "JESSE_HEALTH_INTERVAL_SECS",
        "JESSE_MODEL_MUSE_BASE_URL",
        "JESSE_MODEL_MUSE_AUTH_TOKEN",
        "JESSE_MODEL_MUSE_MODEL",
        "JESSE_MODEL_MUSE_VERSION",
        "JESSE_MODEL_MUSE_EFFORT",
        "JESSE_MODEL_MUSE_READ_ONLY",
        "JESSE_MODEL_MUSE_WIRE",
        "JESSE_MODEL_MUSE_VISION",
        "JESSE_MODEL_MUSE_VISION_COMPLEMENTARY",
        "JESSE_MODEL_MUSE_PRICE_IN",
        "JESSE_MODEL_MUSE_PRICE_CACHED",
        "JESSE_MODEL_MUSE_PRICE_OUT",
        "JESSE_MODEL_MUSE_PRICE_CACHE_WRITE",
    ];

    /// The registry an operator gets with exactly `set` in the launch environment (and no
    /// config file), with every variable it touched restored afterwards. The caller holds
    /// `ENV_LOCK`.
    fn muse_registry(set: &[(&str, &str)]) -> ModelRegistry {
        let saved: Vec<(&str, Option<String>)> = MUSE_TEST_ENV
            .iter()
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        for k in MUSE_TEST_ENV {
            std::env::remove_var(k);
        }
        std::env::set_var("JESSE_CONFIG", "/nonexistent/jesse.local.toml");
        for (k, v) in set {
            std::env::set_var(k, v);
        }
        let r = ModelRegistry::from_env("");
        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        r
    }

    /// No token, no Muse: the entry is registered, so the id resolves and a selection of it
    /// is refused rather than unknown, but it is unconfigured, which is what keeps it out of
    /// the picker (the app lists configured models only). Nothing arms it by itself.
    #[test]
    fn muse_is_present_but_unconfigured_and_hidden_without_its_token() {
        let _g = ENV_LOCK.lock_ok();
        let r = muse_registry(&[]);
        let m = r.get("muse").expect("muse is registered with no env");
        assert!(!m.configured, "unarmed with no token");
        assert!(m.backend.is_none(), "no backend without a token");
        assert!(!r.is_configured("muse"), "not selectable, so not offered");
        // Registered right after Qwen, and nowhere else.
        let ids: Vec<&str> = r.models.iter().map(|m| m.id.as_str()).collect();
        let qwen = ids.iter().position(|id| *id == "qwen").expect("qwen");
        assert_eq!(ids.get(qwen + 1), Some(&"muse"), "{ids:?}");
        // The base URL or slug alone arms nothing: the token is the switch.
        let r = muse_registry(&[
            (
                "JESSE_MODEL_MUSE_BASE_URL",
                "https://api.fireworks.ai/inference",
            ),
            (
                "JESSE_MODEL_MUSE_MODEL",
                "accounts/fireworks/models/muse-spark-open",
            ),
        ]);
        assert!(!r.is_configured("muse"));
    }

    /// The token arms it, and every default is the measured one: Fireworks' Anthropic surface,
    /// the verified slug, claude-code, the reasoning probe budget, the measured effort scale,
    /// no vision helper, and a label that is the model's name, not its slug.
    #[test]
    fn muse_arms_from_its_own_token_on_the_fireworks_anthropic_surface() {
        let _g = ENV_LOCK.lock_ok();
        let r = muse_registry(&[("JESSE_MODEL_MUSE_AUTH_TOKEN", "fw-muse")]);
        let m = r.get("muse").expect("muse is registered");
        assert!(m.configured, "armed by JESSE_MODEL_MUSE_AUTH_TOKEN alone");
        assert_eq!(
            m.backend
                .as_ref()
                .map(|(b, t, s)| (b.as_str(), t.as_str(), s.as_str())),
            Some((
                "https://api.fireworks.ai/inference",
                "fw-muse",
                "accounts/fireworks/models/muse-spark-open"
            ))
        );
        assert_eq!(
            m.subagent_model.as_deref(),
            Some("accounts/fireworks/models/muse-spark-open"),
            "its subagents follow the switch"
        );
        assert_eq!(m.harness, CLAUDE_CODE_ID, "one harness, claude-code");
        assert!(matches!(m.kind, ModelKind::Hosted));
        assert_eq!(m.wire, Wire::Messages, "it speaks /v1/messages");
        assert_eq!(
            m.health.path, "/v1/messages",
            "probed on the surface it runs on"
        );
        assert_eq!(
            m.health.timeout_secs, 15,
            "the reasoning probe budget, as wide as Kimi's"
        );
        assert_eq!(
            m.health.timeout_secs,
            r.get("kimi").expect("kimi").health.timeout_secs
        );
        assert_eq!(m.family.as_deref(), Some("Muse Spark Open"));
        assert_eq!(
            m.version, None,
            "Meta publishes no version for the open weights"
        );
        assert_eq!(m.label, "Muse Spark Open");
        assert_eq!(m.level, Capability::Write, "read-write, like every model");
        assert!(
            m.vision.is_empty(),
            "natively multimodal: no helper by default"
        );
        assert!(!m.vision_complementary);
        assert_eq!(
            m.effort
                .as_ref()
                .map(|s| (s.values.clone(), s.default.clone())),
            Some((
                vec!["low".to_string(), "medium".into(), "high".into()],
                "high".to_string()
            )),
            "the measured scale, defaulting to what the CLI sends"
        );

        // A version, when Meta publishes one, extends the label rather than replacing it.
        let r = muse_registry(&[
            ("JESSE_MODEL_MUSE_AUTH_TOKEN", "fw-muse"),
            ("JESSE_MODEL_MUSE_VERSION", "1.3"),
        ]);
        assert_eq!(r.get("muse").expect("muse").label, "Muse Spark Open 1.3");
    }

    /// The deck is populated. An absent deck reads as ZERO, which is "free", and every Muse
    /// turn would badge `$0.00` and under-report spend — cache reads most of all.
    #[test]
    fn muse_ships_the_model_pages_price_deck_and_env_overrides_it() {
        let _g = ENV_LOCK.lock_ok();
        let r = muse_registry(&[("JESSE_MODEL_MUSE_AUTH_TOKEN", "fw-muse")]);
        let p = &r.get("muse").expect("muse").price;
        assert_eq!(
            (p.in_per_m, p.cached_per_m, p.out_per_m, p.cache_write_per_m),
            (1.25, 0.15, 4.25, None),
            "Fireworks' model page, 2026-10-15"
        );
        let r = muse_registry(&[
            ("JESSE_MODEL_MUSE_AUTH_TOKEN", "fw-muse"),
            ("JESSE_MODEL_MUSE_PRICE_IN", "2.5"),
            ("JESSE_MODEL_MUSE_PRICE_CACHED", "0.3"),
            ("JESSE_MODEL_MUSE_PRICE_OUT", "9"),
        ]);
        let p = &r.get("muse").expect("muse").price;
        assert_eq!((p.in_per_m, p.cached_per_m, p.out_per_m), (2.5, 0.3, 9.0));
    }

    /// `JESSE_MODEL_MUSE_READ_ONLY` narrows it to read, exactly as Kimi's variable does.
    #[test]
    fn muse_read_only_drops_its_level_to_read() {
        let _g = ENV_LOCK.lock_ok();
        let r = muse_registry(&[
            ("JESSE_MODEL_MUSE_AUTH_TOKEN", "fw-muse"),
            ("JESSE_MODEL_MUSE_READ_ONLY", "1"),
        ]);
        let m = r.get("muse").expect("muse");
        assert!(m.configured, "still armed");
        assert_eq!(m.level, Capability::Read);
    }

    // ---- MiniMax M4 ---------------------------------------------------------------------
    //
    // Like the Muse tests: through `ModelRegistry::from_env` and literal values only, so they
    // compile, and fail, on a bridge with no MiniMax entry.

    /// The registry an operator gets with exactly `set` in the launch environment, every other
    /// model variable cleared, and `toml` as the config file. The caller holds `ENV_LOCK`.
    fn minimax_registry(set: &[(&str, &str)], toml: &str) -> ModelRegistry {
        let extra = [
            "JESSE_CONFIG",
            "JESSE_STATE_DIR",
            "JESSE_HEALTH_TIMEOUT_SECS",
            "JESSE_HEALTH_INTERVAL_SECS",
            "JESSE_MODEL_MINIMAX_VERSION",
            "JESSE_MODEL_MINIMAX_EFFORT",
            "JESSE_MODEL_MINIMAX_READ_ONLY",
            "JESSE_MODEL_MINIMAX_WIRE",
            "JESSE_MODEL_MINIMAX_VISION",
            "JESSE_MODEL_MINIMAX_VISION_COMPLEMENTARY",
            "JESSE_MODEL_MINIMAX_TRANSCRIPTION",
            "JESSE_MODEL_MINIMAX_TRANSCRIPTION_MODEL",
            "JESSE_MODEL_MINIMAX_TRANSCRIPTION_BASE_URL",
            // The borrowing test checks that Kimi keeps its own speech.
            "JESSE_MODEL_KIMI_TRANSCRIPTION",
            "JESSE_MODEL_KIMI_TRANSCRIPTION_MODEL",
            "JESSE_MODEL_KIMI_TRANSCRIPTION_BASE_URL",
            "JESSE_MODEL_MINIMAX_PRICE_IN",
            "JESSE_MODEL_MINIMAX_PRICE_CACHED",
            "JESSE_MODEL_MINIMAX_PRICE_OUT",
            "JESSE_MODEL_MINIMAX_PRICE_CACHE_WRITE",
        ];
        let saved: Vec<(&str, Option<String>)> = MODEL_ENV_VARS
            .iter()
            .chain(extra.iter())
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        for (k, _) in &saved {
            std::env::remove_var(k);
        }
        let dir = std::env::temp_dir().join(format!("jesse-minimax-{}", random_hex()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("jesse.local.toml");
        std::fs::write(&file, toml).expect("write config");
        std::env::set_var("JESSE_CONFIG", &file);
        for (k, v) in set {
            std::env::set_var(k, v);
        }
        let r = ModelRegistry::from_env("");
        let _ = std::fs::remove_dir_all(&dir);
        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        r
    }

    /// The `(base_url, token, slug)` MiniMax would run on, or `None` when it is unarmed.
    fn minimax_triple(set: &[(&str, &str)], toml: &str) -> Option<(String, String, String)> {
        let r = minimax_registry(set, toml);
        let m = r.get("minimax").expect("minimax is registered");
        assert_eq!(m.configured, m.backend.is_some());
        m.backend.clone()
    }

    /// The token half of [`minimax_triple`].
    fn minimax_token(set: &[(&str, &str)], toml: &str) -> Option<String> {
        minimax_triple(set, toml).map(|(_, token, _)| token)
    }

    /// With NO Fireworks key anywhere the entry is registered but unconfigured, which is what
    /// keeps it out of the picker, and no other entry is armed either. A key for another
    /// provider, or MiniMax's own slug and base URL without a key, change nothing.
    #[test]
    fn minimax_is_hidden_when_the_bridge_has_no_fireworks_key() {
        let _g = ENV_LOCK.lock_ok();
        let r = minimax_registry(&[], "");
        let m = r.get("minimax").expect("minimax is registered with no env");
        assert!(!m.configured, "unarmed with no key to use or borrow");
        assert!(m.backend.is_none());
        let armed: Vec<&str> = r
            .models
            .iter()
            .filter(|m| m.configured)
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(armed, ["opus"], "today's no-config registry");
        // Registered right after Muse, and nowhere else.
        let ids: Vec<&str> = r.models.iter().map(|m| m.id.as_str()).collect();
        let muse = ids.iter().position(|id| *id == "muse").expect("muse");
        assert_eq!(ids.get(muse + 1), Some(&"minimax"), "{ids:?}");

        assert_eq!(
            minimax_token(
                &[
                    ("JESSE_MODEL_GEMINI_PRO_AUTH_TOKEN", "google"),
                    (
                        "JESSE_MODEL_MINIMAX_BASE_URL",
                        "https://api.fireworks.ai/inference"
                    ),
                    (
                        "JESSE_MODEL_MINIMAX_MODEL",
                        "accounts/fireworks/models/minimax-m4"
                    ),
                ],
                ""
            ),
            None
        );
    }

    /// Armed, every default is the measured one: Fireworks' Anthropic surface, the verified
    /// slug, claude-code, the reasoning probe budget, the measured effort, no vision helper.
    #[test]
    fn minimax_arms_on_the_fireworks_anthropic_surface() {
        let _g = ENV_LOCK.lock_ok();
        let r = minimax_registry(&[("JESSE_MODEL_MINIMAX_AUTH_TOKEN", "fw-minimax")], "");
        let m = r.get("minimax").expect("minimax is registered");
        assert!(m.configured, "armed by its own token alone");
        assert_eq!(
            m.backend
                .as_ref()
                .map(|(b, t, s)| (b.as_str(), t.as_str(), s.as_str())),
            Some((
                "https://api.fireworks.ai/inference",
                "fw-minimax",
                "accounts/fireworks/models/minimax-m4"
            ))
        );
        assert_eq!(
            m.subagent_model.as_deref(),
            Some("accounts/fireworks/models/minimax-m4"),
            "its subagents follow the switch"
        );
        assert_eq!(m.harness, CLAUDE_CODE_ID, "one harness, claude-code");
        assert!(matches!(m.kind, ModelKind::Hosted));
        assert_eq!(m.wire, Wire::Messages, "it speaks /v1/messages");
        assert_eq!(m.health.path, "/v1/messages");
        assert_eq!(m.health.timeout_secs, 15, "the reasoning probe budget");
        assert_eq!(
            m.health.timeout_secs,
            r.get("kimi").expect("kimi").health.timeout_secs,
            "as wide as Kimi's"
        );
        assert_eq!(m.family.as_deref(), Some("MiniMax"));
        assert_eq!(m.version.as_deref(), Some("M4"));
        assert_eq!(m.label, "MiniMax M4");
        assert_eq!(m.level, Capability::Write, "read-write, like every model");
        assert!(m.vision.is_empty(), "it reads images itself: no helper");
        assert_eq!(
            m.effort
                .as_ref()
                .map(|s| (s.values.clone(), s.default.clone())),
            Some((
                vec!["low".to_string(), "high".into(), "max".into()],
                "high".to_string()
            )),
            "the measured scale"
        );
    }

    /// Its own token wins over every key it could borrow, and a blank one counts as unset.
    #[test]
    fn minimax_prefers_its_own_token_to_a_borrowed_one() {
        let _g = ENV_LOCK.lock_ok();
        let kimi = ("JESSE_MODEL_KIMI_AUTH_TOKEN", "fw-kimi");
        let own = |t| ("JESSE_MODEL_MINIMAX_AUTH_TOKEN", t);
        assert_eq!(
            minimax_token(&[kimi, own("fw-minimax")], "").as_deref(),
            Some("fw-minimax")
        );
        assert_eq!(
            minimax_token(&[kimi, own("  ")], "").as_deref(),
            Some("fw-kimi")
        );
    }

    /// NO CONFIGURATION EDIT: a bridge that already runs Kimi offers MiniMax on the same key,
    /// and the lender is untouched. The borrowed key arms no transcription, because Fireworks'
    /// speech is on another host.
    #[test]
    fn minimax_borrows_the_kimi_key_when_it_has_none() {
        let _g = ENV_LOCK.lock_ok();
        let r = minimax_registry(&[("JESSE_MODEL_KIMI_AUTH_TOKEN", "fw-kimi")], "");
        let m = r.get("minimax").expect("minimax");
        assert!(m.configured, "offered with no variable of its own");
        assert_eq!(
            m.backend,
            Some((
                "https://api.fireworks.ai/inference".to_string(),
                "fw-kimi".to_string(),
                "accounts/fireworks/models/minimax-m4".to_string()
            ))
        );
        assert_eq!(
            m.subagent_model.as_deref(),
            Some("accounts/fireworks/models/minimax-m4")
        );
        assert!(
            m.transcription.is_none(),
            "a borrowed key never goes to the audio host"
        );
        let kimi = r.get("kimi").expect("kimi");
        assert_eq!(
            kimi.backend.as_ref().map(|(_, t, _)| t.as_str()),
            Some("fw-kimi")
        );
        assert!(kimi.transcription.is_some(), "Kimi keeps its own");
        for id in ["glm", "qwen", "muse"] {
            assert!(!r.is_configured(id), "{id} borrows nothing");
        }
    }

    /// Kimi, then GLM, then Qwen, then Muse: the first of them that is configured lends.
    #[test]
    fn minimax_borrows_in_the_order_kimi_glm_qwen_muse() {
        let _g = ENV_LOCK.lock_ok();
        let keys = [
            ("JESSE_MODEL_KIMI_AUTH_TOKEN", "fw-kimi"),
            ("JESSE_MODEL_GLM_AUTH_TOKEN", "fw-glm"),
            ("JESSE_MODEL_QWEN_AUTH_TOKEN", "fw-qwen"),
            ("JESSE_MODEL_MUSE_AUTH_TOKEN", "fw-muse"),
        ];
        for first in 0..keys.len() {
            assert_eq!(
                minimax_token(&keys[first..], "").as_deref(),
                Some(keys[first].1)
            );
        }
        assert_eq!(minimax_token(&[], ""), None);
    }

    /// A KEY IS BORROWED ONLY FROM FIREWORKS AND ONLY FOR FIREWORKS. A lender on any other
    /// host, by variable or by a `[[models]]` override, is passed over; a MiniMax pointed at
    /// any other host borrows nothing, though its own token still arms it there.
    #[test]
    fn minimax_never_borrows_across_hosts() {
        let _g = ENV_LOCK.lock_ok();
        let kimi = ("JESSE_MODEL_KIMI_AUTH_TOKEN", "some-key");
        for elsewhere in [
            "http://127.0.0.1:9100",
            "https://gateway.example.com/inference",
            "http://api.fireworks.ai/inference",
            "https://api.fireworks.ai:8443/inference",
            "https://api.fireworks.ai.example.com/inference",
            "https://api.fireworks.ai@example.com/inference",
            "not a url",
        ] {
            let lender_at = ("JESSE_MODEL_KIMI_BASE_URL", elsewhere);
            assert_eq!(minimax_token(&[kimi, lender_at], ""), None, "{elsewhere}");
            assert_eq!(
                minimax_token(
                    &[kimi, lender_at, ("JESSE_MODEL_GLM_AUTH_TOKEN", "fw-glm")],
                    ""
                )
                .as_deref(),
                Some("fw-glm"),
                "{elsewhere}: the next lender is asked"
            );
            let minimax_at = ("JESSE_MODEL_MINIMAX_BASE_URL", elsewhere);
            assert_eq!(minimax_token(&[kimi, minimax_at], ""), None, "{elsewhere}");
            assert_eq!(
                minimax_triple(
                    &[
                        kimi,
                        minimax_at,
                        ("JESSE_MODEL_MINIMAX_AUTH_TOKEN", "own-key")
                    ],
                    ""
                )
                .map(|(base, token, _)| (base, token)),
                Some((elsewhere.to_string(), "own-key".to_string()))
            );
        }

        // The config file moved `kimi` to a gateway under the same variable: that key is the
        // gateway's now, whatever the variable is called.
        let moved = r#"
[[models]]
id = "kimi"
label = "Kimi via gateway"
kind = "hosted"
base_url = "https://gateway.example.com"
model = "kimi"
auth_token_env = "JESSE_MODEL_KIMI_AUTH_TOKEN"
"#;
        assert_eq!(minimax_token(&[kimi], moved), None);
        // A declared `minimax` whose own variable is unset stays unarmed: it named its key.
        let declared = r#"
[[models]]
id = "minimax"
label = "Mine"
kind = "hosted"
base_url = "https://api.fireworks.ai/inference"
model = "accounts/fireworks/models/minimax-m4"
auth_token_env = "JESSE_MODEL_MINIMAX_AUTH_TOKEN"
"#;
        assert_eq!(minimax_token(&[kimi], declared), None);
    }

    /// The explicit `[[models]]` entry `jesse.example.toml` calls equivalent IS the built-in on
    /// its own key: pasting it changes nothing, speech included.
    #[test]
    fn minimax_example_entry_matches_the_built_in() {
        let _g = ENV_LOCK.lock_ok();
        let example = include_str!("../../jesse.example.toml");
        let start = example
            .find("# [[models]]\n# id = \"minimax\"")
            .expect("the example shows an explicit minimax entry");
        let block: String = example[start..]
            .lines()
            .take_while(|l| *l != "#")
            .map(|l| format!("{}\n", l.trim_start_matches("# ")))
            .collect();
        let token = [("JESSE_MODEL_MINIMAX_AUTH_TOKEN", "fw-minimax")];
        let shape = |toml: &str| {
            let r = minimax_registry(&token, toml);
            let m = r.get("minimax").expect("minimax");
            assert!(m.configured);
            format!(
                "{:?}",
                (
                    (&m.label, &m.version, &m.backend, &m.subagent_model),
                    (&m.harness, m.wire, m.level, &m.effort, &m.price),
                    (&m.health, &m.transcription),
                )
            )
        };
        assert_eq!(shape(&block), shape(""));
    }

    /// The deck is populated (an absent one reads as ZERO, which is "free") and overridable.
    #[test]
    fn minimax_ships_the_pricing_pages_deck_and_env_overrides_it() {
        let _g = ENV_LOCK.lock_ok();
        let token = ("JESSE_MODEL_MINIMAX_AUTH_TOKEN", "fw-minimax");
        let r = minimax_registry(&[token], "");
        let p = &r.get("minimax").expect("minimax").price;
        assert_eq!(
            (p.in_per_m, p.cached_per_m, p.out_per_m, p.cache_write_per_m),
            (0.80, 0.05, 3.10, None),
            "Fireworks' pricing page, 2026-12-23"
        );
        let r = minimax_registry(
            &[
                token,
                ("JESSE_MODEL_MINIMAX_PRICE_IN", "1.2"),
                ("JESSE_MODEL_MINIMAX_PRICE_CACHED", "0.075"),
                ("JESSE_MODEL_MINIMAX_PRICE_OUT", "4.65"),
            ],
            "",
        );
        let p = &r.get("minimax").expect("minimax").price;
        assert_eq!(
            (p.in_per_m, p.cached_per_m, p.out_per_m),
            (1.2, 0.075, 4.65)
        );
    }

    /// `JESSE_MODEL_MINIMAX_READ_ONLY` narrows it to read, on a borrowed key too.
    #[test]
    fn minimax_read_only_drops_its_level_to_read() {
        let _g = ENV_LOCK.lock_ok();
        for key in [
            "JESSE_MODEL_MINIMAX_AUTH_TOKEN",
            "JESSE_MODEL_KIMI_AUTH_TOKEN",
        ] {
            let r = minimax_registry(&[(key, "fw"), ("JESSE_MODEL_MINIMAX_READ_ONLY", "1")], "");
            let m = r.get("minimax").expect("minimax");
            assert!(m.configured, "still armed");
            assert_eq!(m.level, Capability::Read);
        }
    }

    #[test]
    fn every_fireworks_model_gets_the_reasoning_probe_budget_and_yields_to_the_override() {
        // The three Fireworks families here think before they answer (Kimi K3.1 Pro runs with
        // reasoning always on, and GLM 5.4 and Qwen 4 Max returned thinking blocks on the live calls),
        // and a `max_tokens: 1` probe does not bound thinking time. So each gets the reasoning
        // budget rather than the 3 s default, which would mark a reachable model unhealthy and
        // keep it out of the picker. GLM used to be the exception (5.2 answered in under a
        // second); it is not one any more. `local` keeps the default: nothing is known about
        // what an operator loads there. `JESSE_HEALTH_TIMEOUT_SECS` overrides every one.
        for entry in [
            glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None),
            kimi_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None),
            qwen_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None),
        ] {
            assert_eq!(
                entry.health.timeout_secs, REASONING_HEALTH_TIMEOUT_SECS,
                "{} is a reasoning model",
                entry.id
            );
        }
        assert_eq!(
            local_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, None)
                .health
                .timeout_secs,
            DEFAULT_HEALTH_TIMEOUT_SECS
        );
        // (That REASONING_HEALTH_TIMEOUT_SECS exceeds the default is an invariant of the two
        // constants, not of this wiring — it is asserted at compile time where they are
        // defined, in health.rs.)
        for entry in [
            kimi_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, Some(25)),
            glm_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, Some(25)),
            qwen_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, Some(25)),
            local_env_entry(DEFAULT_HEALTH_INTERVAL_SECS, Some(25)),
        ] {
            assert_eq!(
                entry.health.timeout_secs, 25,
                "{} honors the override",
                entry.id
            );
        }
    }

    #[test]
    fn global_health_interval_override_applies_unless_a_model_sets_its_own() {
        // `JESSE_HEALTH_INTERVAL_SECS` lengthens the DEFAULT probe interval: env-triple models
        // (no explicit interval) and a declarative model with no `health.interval_secs` pick it
        // up, while a declarative model that sets its own interval still wins.
        let _g = ENV_LOCK.lock_ok();
        let saved: Vec<(&str, Option<String>)> = MODEL_ENV_VARS
            .iter()
            .chain(
                [
                    "JESSE_CONFIG",
                    "JESSE_STATE_DIR",
                    "JESSE_HEALTH_INTERVAL_SECS",
                ]
                .iter(),
            )
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        for k in MODEL_ENV_VARS {
            std::env::remove_var(k);
        }
        std::env::remove_var("JESSE_STATE_DIR");
        std::env::set_var("JESSE_HEALTH_INTERVAL_SECS", "600");
        std::env::set_var("JESSE_TEST_HI_TOKEN", "sk-fw");

        let dir = std::env::temp_dir().join(format!("jesse-hi-{}", random_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("jesse.local.toml");
        std::fs::write(
            &file,
            r#"
[[models]]
id = "fireworks"
kind = "hosted"
base_url = "https://gw.example/inference"
model = "m"
auth_token_env = "JESSE_TEST_HI_TOKEN"
health = { interval_secs = 30 }

[[models]]
id = "codex"
kind = "hosted"
base_url = "http://127.0.0.1:8900"
model = "m"
auth_token_env = "JESSE_TEST_HI_TOKEN"
"#,
        )
        .unwrap();
        std::env::set_var("JESSE_CONFIG", &file);

        let r = ModelRegistry::from_env("");
        // Env-triple models carry no explicit interval → they pick up the global override.
        for id in ["glm", "kimi", "qwen", "local"] {
            assert_eq!(
                r.get(id).unwrap().health.interval_secs,
                600,
                "{id} (no explicit interval) uses the global override"
            );
        }
        // A declarative model with no health.interval_secs also uses the global override.
        assert_eq!(r.get("codex").unwrap().health.interval_secs, 600);
        // A declarative model that sets its own interval still wins over the global override.
        assert_eq!(r.get("fireworks").unwrap().health.interval_secs, 30);

        std::fs::remove_dir_all(&dir).ok();
        std::env::remove_var("JESSE_TEST_HI_TOKEN");
        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    #[test]
    fn from_env_merges_a_declarative_models_file_and_overrides_env_by_id() {
        // Source 3: a [[models]] file. An armed declarative entry becomes configured; an
        // unarmed one (missing token var) is present-but-unconfigured; and a declarative entry
        // with an env-triple's id OVERRIDES it (later source wins).
        let _g = ENV_LOCK.lock_ok();
        let saved: Vec<(&str, Option<String>)> = MODEL_ENV_VARS
            .iter()
            .chain(["JESSE_CONFIG", "JESSE_STATE_DIR"].iter())
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        for k in MODEL_ENV_VARS {
            std::env::remove_var(k);
        }
        std::env::remove_var("JESSE_STATE_DIR");
        // Arm the env glm so we can prove the declarative override REPLACES it.
        std::env::set_var("JESSE_MODEL_GLM_AUTH_TOKEN", "env-glm-tok");
        std::env::set_var("JESSE_TEST_FW_TOKEN", "sk-fw");

        let dir = std::env::temp_dir().join(format!("jesse-decl-{}", random_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("jesse.local.toml");
        std::fs::write(
            &file,
            r#"
[[models]]
id = "fireworks"
label = "Fireworks GLM"
kind = "hosted"
base_url = "https://gw.example/inference"
model = "accounts/fireworks/models/glm"
auth_token_env = "JESSE_TEST_FW_TOKEN"
price = { in_per_m = 1.4, cached_per_m = 0.14, out_per_m = 4.4 }
health = { interval_secs = 30, timeout_secs = 2 }

[[models]]
id = "codex"
kind = "hosted"
base_url = "http://127.0.0.1:8900"
model = "gpt-5-codex"
auth_token_env = "JESSE_TEST_MISSING_TOKEN"

[[models]]
id = "glm-5.2"
label = "Override GLM"
kind = "hosted"
base_url = "http://override"
model = "override-model"
auth_token_env = "JESSE_TEST_FW_TOKEN"
"#,
        )
        .unwrap();
        std::env::set_var("JESSE_CONFIG", &file);

        let r = ModelRegistry::from_env("");
        assert_eq!(r.models[0].id, "opus", "opus stays first");

        // Armed declarative model → configured, price + health parsed, token held only in backend.
        let fw = r.get("fireworks").expect("fireworks appears");
        assert!(fw.configured);
        assert_eq!(fw.backend.as_ref().unwrap().1, "sk-fw");
        assert_eq!(fw.price.out_per_m, 4.4);
        assert_eq!(fw.health.interval_secs, 30);
        assert_eq!(fw.health.timeout_secs, 2);

        // Unarmed declarative model (missing token var) → present but not configured.
        let codex = r.get("codex").expect("codex appears");
        assert!(!codex.configured);
        assert!(codex.backend.is_none());

        // Declarative glm-5.2 OVERRODE the env glm (later source wins), exactly one entry.
        let glm = r.get("glm-5.2").unwrap();
        assert_eq!(glm.label, "Override GLM");
        assert_eq!(glm.backend.as_ref().unwrap().0, "http://override");
        assert_eq!(r.models.iter().filter(|m| m.id == "glm-5.2").count(), 1);

        std::env::remove_var("JESSE_TEST_FW_TOKEN");
        let _ = std::fs::remove_dir_all(&dir);
        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }

    // ---- The transcription capability ---------------------------------------------------

    /// Every built-in whose provider takes audio declares it, with the wire shape verified
    /// live; the Anthropic-surface entries, the local entry and the ambient login do not.
    #[test]
    fn the_built_ins_whose_providers_take_audio_declare_it() {
        use crate::speech::hosted::TranscriptionWire;
        for m in [
            glm_env_entry(300, None),
            kimi_env_entry(300, None),
            qwen_env_entry(300, None),
        ] {
            let cap = m.transcription.expect("a Fireworks entry takes audio");
            assert_eq!(cap.wire, TranscriptionWire::AudioTranscriptions);
            assert_eq!(cap.model, "whisper-v3-turbo");
            assert_eq!(cap.endpoint.as_deref(), Some(FIREWORKS_AUDIO_BASE_URL));
            assert!(cap.timestamps);
        }
        let g = gemini_transcription("gemini-4-hydrogen");
        assert_eq!(g.wire, TranscriptionWire::ChatInputAudio);
        assert_eq!(g.model, "gemini-4-hydrogen", "the entry's own slug");
        assert_eq!(g.endpoint, None, "the entry's own host");
        assert!(!g.timestamps);
        assert!(opus_entry().transcription.is_none());
        assert!(local_env_entry(300, None).transcription.is_none());
    }

    #[test]
    fn a_declared_capability_parses_with_defaults_and_a_bad_one_is_dropped() {
        use crate::speech::hosted::TranscriptionWire;
        let mut t = model_toml("openai-speech", "openai", Some("JESSE_TEST_DECL_TOKEN"));
        t.transcription = Some(TranscriptionToml {
            model: Some("gpt-4o-transcribe".into()),
            timestamps: Some(false),
            ..Default::default()
        });
        let cap = transcription_from_toml("x", t.transcription.as_ref().unwrap()).unwrap();
        assert_eq!(cap.wire, TranscriptionWire::AudioTranscriptions);
        assert_eq!(cap.max_chunk_bytes, OPENAI_TRANSCRIPTION_MAX_BYTES);
        assert_eq!(cap.max_chunk_secs, DEFAULT_TRANSCRIPTION_CHUNK_SECS);
        assert!(!cap.timestamps);
        let m = registry_model_from_toml(&t, None, None).unwrap();
        assert_eq!(m.transcription.unwrap().model, "gpt-4o-transcribe");

        let no_model = TranscriptionToml::default();
        assert!(transcription_from_toml("x", &no_model).is_none());
        let bad_wire = TranscriptionToml {
            wire: Some("carrier-pigeon".into()),
            model: Some("m".into()),
            ..Default::default()
        };
        assert!(transcription_from_toml("x", &bad_wire).is_none());
        let chat = TranscriptionToml {
            wire: Some("chat_input_audio".into()),
            model: Some("m".into()),
            max_chunk_secs: Some(1),
            ..Default::default()
        };
        let cap = transcription_from_toml("x", &chat).unwrap();
        assert!(!cap.timestamps, "a chat answer is text");
        assert_eq!(cap.max_chunk_secs, 10, "clamped");

        let parsed: ModelsFileProbe = toml::from_str(
            "[[models]]\nid = \"s\"\nkind = \"openai\"\nbase_url = \"https://x/v1\"\n\
             model = \"m\"\ntranscription = { model = \"whisper-1\", max_chunk_secs = 300 }\n",
        )
        .unwrap();
        let tr = parsed.models[0].transcription.as_ref().unwrap();
        assert_eq!(tr.model.as_deref(), Some("whisper-1"));
        assert_eq!(tr.max_chunk_secs, Some(300));
    }

    #[derive(Deserialize)]
    struct ModelsFileProbe {
        models: Vec<ModelToml>,
    }

    #[test]
    fn the_environment_can_withdraw_or_move_a_built_in_capability() {
        let p = "JESSE_TEST_TRX_ENTRY";
        let keys = [
            format!("{p}_TRANSCRIPTION"),
            format!("{p}_TRANSCRIPTION_MODEL"),
            format!("{p}_TRANSCRIPTION_BASE_URL"),
        ];
        std::env::set_var(&keys[1], "whisper-v4");
        std::env::set_var(&keys[2], "https://audio.example/v1");
        let cap = transcription_from_env(p, Some(fireworks_transcription())).unwrap();
        assert_eq!(cap.model, "whisper-v4");
        assert_eq!(cap.endpoint.as_deref(), Some("https://audio.example/v1"));
        std::env::set_var(&keys[0], "off");
        assert!(transcription_from_env(p, Some(fireworks_transcription())).is_none());
        assert!(transcription_from_env("JESSE_TEST_TRX_NONE", None).is_none());
        for k in &keys {
            std::env::remove_var(k);
        }
    }
}
