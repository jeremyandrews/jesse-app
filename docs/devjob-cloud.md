# Dev jobs in the cloud: `host: "cloud"`

Two cloud slots on kc1 beside the Studio's slot, so a queue of Studio runs on one repository
(44 `jeremyandrews/trovato` runs behind one on 2026-11-23) can drain. The k3s side is
`cloud/infrastructure/jesse-dev/` and `images/dev-agent/` in `jeremyandrews/k3s`; the bridge side
is `bridge/src/devjob/cloud.rs`.

## Host routing

`devjob_start` takes `host`: absent or `cluster` is the home cluster, unchanged byte for byte;
`studio` is a Studio run, unchanged; `cloud` is a Job in `jesse-dev` on kc1. A cloud start takes
the Studio's three shapes (`strand` + `item_id`, `draft`, or `prompt` + `branch_slug` with
`repo`) plus the cluster's `agent` and `test_command`, `merge`, and (since 0.226.0) the
Studio's `priority`. `timeout_minutes` is capped
at `[devjob.cloud] max_timeout_minutes` (default 1275 since 0.255.0, was 555), not the cluster's 720 — or less, live,
when kc-burst's own `max_ttl` leaves less room (see "How long a run may take"); a reduction is
named in the reply's `timeout_note`. Since 0.254.0 a cloud start (or draft) that names no
`timeout_minutes` gets that whole effective cap, not the cluster's 120 minute default of the
time, which a Trovato prompt routinely overran. Since 0.255.0 (DJ68) a cluster run that names
none gets the cluster's whole cap too, 720 minutes; a Studio run still has no clock.

A draft is **cloud capable** only when its front matter says so, because Studio prompts use
Studio only things (LAN addresses, the keychain, `kc-burst`, `local/<name>` repositories):

| `devjob-host:` | Studio start | Cloud start | Queued on the Studio |
| --- | --- | --- | --- |
| absent | yes | refused | waits for a Studio slot, as today |
| `studio` | yes | refused | waits for a Studio slot |
| `cloud` | yes | yes | waits for a Studio slot |
| `any` | yes | yes | starts on whichever slot frees first |

A free prompt with `host: "cloud"` is opted in by the asking. `local/<name>` is always refused in
the cloud.

## Slots

`[devjob.cloud] max_concurrent` (default 2, the namespace quota's 2 pods). A cloud run is a Job
created suspended when the slots are full or something is already waiting, as on the home
cluster. A suspended Job is resumed only when a **ready dev job worker with no dev job pod**
exists, not merely when a slot is free, because Kubernetes starts `activeDeadlineSeconds` on
resume: a Job resumed onto no worker would spend its clock waiting for a droplet. It is further
resumed only onto a worker whose **remaining life covers its own deadline**
(`worker_life_minutes` minus the worker's age, from kc-burst's `age_seconds`; with no age
reported, the worker's current `expires` stands in), and the resume pins the Job's pod to that
worker by a required node affinity on its name, so the scheduler cannot pick another idle worker
too old for it ([`cloud_resumable`], [`pin_to_worker`]). An idle worker too old for every queued
Job that found none is spent: it does not count as the queue's capacity, so `plan_pass` starts
the Job a fresh worker in the same pass, and the spent one is stopped once idle `idle_minutes`.

**One queue (0.226.0).** A cloud run is a run record like a Studio run's
(`<root>/runs/<run_id>/run.json`, `host: "cloud"`), created by the Studio's own start
(`HostRuns::create_on`) with the Studio's checks plus the cloud's two (no `local/<name>`
repository; a draft must say `devjob-host: cloud` or `any`), its id from the Studio's
`allocate_run_id`, and its priority from `priority` or the draft's `devjob-priority:`. It waits
in the one queue with `waiting_for: cloud`. Each cloud pass, while a cloud slot is free (active
plus queued cloud Jobs under `max_concurrent`) and a worker can be had, the cloud takes the
first queued run in `queue_order` (resumed rounds, then priority, then oldest first; see
"Priority" in `bridge/README.md`) whose host allows the cloud: a run asked for the cloud, or a
run whose draft says `devjob-host: any` that waits for a Studio slot and never started
(`HostRuns::take_for_cloud`). The take is atomic under the queue's gate: the record becomes
`running`, on the cloud (`cloud.taken_at`), then its Job is created from the record
(`DevJobs::record_run`: its `section.md`, wrapped by `cloud_paragraph`) and named on it
(`cloud.job_name`). The run keeps its id, its record, its priority and its place on the Runs
page; nothing is closed. If the Job cannot be created the record goes back to `queued`; if the
cloud can never run it (its prompt is gone) a cloud run fails with the reason and an `any` run
goes back to the queue as a Studio run. A run taken whose Job was never named (the bridge
stopped between the two) is adopted at the next cloud pass by the Job carrying its run id made
since the take, else queued again. A new run never takes the run id of a Job kc1 lists. A
cloud start is reviewed as a Studio one is (0.227.0), and since 0.240.0 `devjob-reviewer: none`
is refused for a repository with pull requests. The Studio's pump only starts runs whose host allows
the Studio, and never counts a run on the cloud against its slots. `devjob_priority` changes a
queued cloud run's place exactly as a Studio run's.

Two runs on one repository may now run at once (two cloud runs, or a cloud run beside a Studio
run). Each cuts its branch from a freshly fetched `origin/main`; the Job rebases onto
`origin/main` again (and re-runs its test command) before its first push and before merging.
The text the cloud agent receives says so (`cloud_paragraph`).

## Burst workers

Each cloud slot is one `g-4vcpu-16gb` worker (4 vCPU, 16 GB), started by the bridge with `kc-burst up 1 --ttl <burst_ttl_minutes>m --size <burst_size>
--label kc.pozza/pool=devjob --json`. kc1's admission policy keeps `jesse-dev` pods on workers
with that label, so a dev job never lands on kc1 or a load test's worker.

The Job's resources come from config, sized to `burst_size`: `job_memory_request_gi` /
`job_memory_gi` (default 12 / 14 Gi) and `job_cpu_request` / `job_cpu` (default 3 / 4). Absent
keys follow `burst_size`: on an 8 GB worker they are the former 6 / 7 Gi and 3 / 4 CPU. A request
the named worker cannot hold (its GB and vCPUs read from the size's name) refuses to boot. A
required pod anti-affinity on the hostname keeps two cloud Jobs off one worker whatever the
requests. `CARGO_BUILD_JOBS` is set to the agent's share of `job_cpu` (see "Postgres and Redis
beside the agent"), so cargo never runs more parallel rustc processes than the agent has CPUs: the parallel rustcs, not the CPU count, set a build's
peak memory. A bigger `burst_size` needs these raised with it. Until 0.219.0 the pod was fixed at
3 CPU / 6Gi request, 7Gi limit for the 8 GB worker, and trovato's builds were `OOMKilled` there.

A cloud run's agent time is capped at `max_timeout_minutes` (default 1275, sized so the whole
Job fits a worker's 24 hour life; see "How long a run may take"), not the cluster's 720. Bridge
0.219.0 called this key `max_agent_minutes`, and a config that still says so keeps working.

Each cloud pass ([`plan_burst`]):

- **Start** `min(active + queued, max_concurrent) - (workers + starts in flight)` workers, one
  `up` each, never two in flight for one slot.
- **Stop** a worker (`kc-burst down --run <run>`) that has had no dev job pod for
  `idle_minutes` (default 10) while there are more workers than wanted. A worker a released,
  unfinished Job is pinned to counts as busy whether or not its pod is bound yet (0.234.0,
  [`busy_workers`]): a pod can wait minutes on the quota or the scheduler after a resume, and
  the worker, idle since it joined, used to be stopped under it.
- **Extend** (`kc-burst extend --run <run> --ttl 60m`) a busy worker within 30 minutes of its
  expiry, so a running Job is not reaped. The burst system's own cap still holds — kc-burst's
  `max_ttl` and the reaper's `--max-age`: 12 hours as of 2026-12-15, 24 hours once the DJ68
  companion change in `jeremyandrews/k3s` lands and the Studio's live config is raised to match.

**How long a run may take.** `[devjob.cloud] max_timeout_minutes` (default 1275) caps
`timeout_minutes` on this host — higher than the cluster's 720, because a cloud Job's own
deadline (`activeDeadlineSeconds`) is sized to fit a single worker's whole life, not doubled the
way the cluster's is. The deadline is the agent timeout, plus a 30 minute finish allowance (the
entrypoint's own rebase, test command, push and pull request after the agent exits), plus the
merge path's full wait (`MERGE_WAIT_SECONDS x MERGE_ATTEMPTS`, 120 minutes)
([`cloud_deadline_secs`]) — and this same number is also passed to the agent container as
`JOB_DEADLINE_SECONDS`, so the entrypoint knows its own wall-clock budget rather than guessing
one from `AGENT_TIMEOUT_SECONDS` alone. `worker_life_minutes` (default 1440, the ceiling
`MAX_WORKER_LIFE_MINUTES`) is the burst system's own hard limit on a worker's age — kc-burst's
`max_ttl` and the reaper's `--max-age`; `CloudSettings::problems` refuses a config where
`max_timeout_minutes` plus the finish allowance plus the merge waits plus a 15 minute boot
allowance (the time from `kc-burst up` to a worker being ready, before a Job can resume onto it)
would exceed it, and refuses `worker_life_minutes` above 1440 outright (the burst system's own
limits must be raised first). At the defaults these four add up to exactly 1440:
`1275 + 30 + 120 + 15`.

**Limits catch hangs, not long work (DJ68, 0.255.0).** None of these limits is an estimate of how
long a run should take: each is the most its host can really support, and a run that has stopped
working is ended by the entrypoint's idle watchdog (`agent_idle_minutes`, below), not by a wall
clock. The 24 hour worker life is a setting, not a limit of kc-burst or DigitalOcean: neither
limits a droplet's age, and kc-burst's `max_run_cost_eur` (25 EUR a run) leaves room for a day on
any size the bridge uses. Until the Studio's `~/.config/kc-burst/config.toml` says
`max_ttl = "24h"`, the live cap below keeps every cloud run at the 12 hour numbers (555 minutes).
The daily cost cap reserves a fresh run's worst case for the whole deadline, so a day long worker
reserves more: at the live config (0.23 EUR an hour, a 45 EUR cap, a 240 minute first TTL) a fresh
run's worst case rises from 3.02 to 5.78 EUR, and the cap still admits every run `max_concurrent`
allows (seven fit under it where `max_concurrent` allows two). Inside a run, the agent's own limit
on one shell command is raised too (the dev-agent entrypoint's `BASH_MAX_TIMEOUT_MS` for Claude
Code, the shell inactivity timeout for Gemini CLI; Codex has none to raise), so a long `cargo
clippy` is never stopped at Claude Code's 10 minute default.

That boot-time check is on the *configured* `worker_life_minutes` — it never stops the bridge
booting. The *live* ceiling follows whatever kc-burst's own config actually says: `[devjob.cloud]
kc_burst_config` (default `~/.config/kc-burst/config.toml` under the bridge's home directory) is
read once at boot for its top level `max_ttl` (parsed with the `humantime` crate kc-burst itself
uses — `"8h"`, `"12h"`, `"11h 30m"`), giving `CloudSettings::effective_worker_life_minutes`
(`worker_life_minutes` capped at that `max_ttl` when it was read) and
`CloudSettings::effective_max_timeout_minutes` (`max_timeout_minutes` capped at what the
effective worker life leaves once the boot, finish and merge allowances are taken out). Every
live decision — the granted `timeout_minutes`, which worker a queued Job may resume onto, and the
`devjob_start` tool description — reads the effective values, not the configured ones, so a
worker that still only lives 12 hours never gets promised a 1275 minute agent run. The file is
never logged; only its path, the parsed `max_ttl` in minutes, or why it could not be read. When a
request is reduced, either host's reply names the requested and the granted value in
`timeout_note`.

**Daily cost cap.** `daily_cost_cap_eur` (default 5) gates starts only: it decides whether a new
run may begin, and a run that has begun is always extended to its deadline (0.235.0). Spend is
kept against today's total in a ledger file (`ledger`, default
`~/.jesse-bridge/devjob-cloud-ledger.json`). Each `up` commits its whole TTL (`hourly_cost_eur` x
TTL) when it is made. A worker a Job holds is extended once within 30 minutes of its expiry
([`EXTEND_WITHIN`]), and `kc-burst extend` moves its expiry to now plus an hour, so each extend
records the time it actually added (an hour less what the worker had left) at `hourly_cost_eur`,
with no cap check, even when that takes the day past the cap (the log says `extended (over the
daily cap)`). When the ledger file cannot be written, that spend is kept in memory, counted by
every admission, and written with the next extension. A worker with no Job on it is never
extended: neither an idle one nor one busy only with a pod that outlived its Job (a node gone bad
can keep such a pod running for ever).

Admission counts the worst case of what is already running. Each pass works out the **reserve**
([`reserve_secs`]): for every Job running on or pinned to a worker, the worker time extensions
can still add before the Job ends ([`extension_secs`]: the time to its deadline plus the pod's 2
minute termination grace and a 5 minute margin for pass lag ([`EXTEND_MARGIN`]), plus the hour
the last extension adds, less the worker's remaining TTL; nothing when the worker already
outlives that end by 30 minutes), at `hourly_cost_eur`, plus a fresh worker's worst case for
each `up` still starting. It is computed fresh from the Jobs and workers each pass and never
stored, so a run that ends early frees its reserve in the next pass. It is not rounded, so once a
Job's deadline clock runs, each extension lowers its reserve by exactly what it charges and the
reserve does not grow. (In the seconds between a resume and Kubernetes starting the Job's clock,
the whole deadline counts while the worker's TTL runs down, so it can grow by those seconds.)

Starting a worker, or resuming a queued Job onto an idle one, is allowed only when the day's
spend, the reserve and the run's own worst case fit within the cap. A resume's worst case is its
own extensions to its deadline on that worker. An `up`'s is its cost plus a fresh worker's
extensions (its TTL less the 15 minute boot allowance) to the longest deadline among the queued
Jobs, so a short run is not priced as the longest possible one; a worker still starting is held
to the same. A worker that boots within the allowance therefore still takes its Job at a tight
cap; one that boots slower may find its Job's resume refused, which leaves the worker idle but
never passes the cap. A refused run stays queued and its `waiting_reason` says the cap is
reached, naming the EUR committed today and the EUR reserved. The Studio drain takes a run into
the cloud queue when an idle worker is free for it, or when a fresh worker's worst case for the
longest possible run fits; the run's resume is then admitted, or not, as above. A new day starts
the ledger at zero; extensions made after midnight count against the new day, and the reserve is
worked out against it.

So spend stays within the cap. It can pass it only when runs already going outgrow it (a cap
lowered in the config, runs started before 0.235.0, a day whose ledger already held 0.234.0's
prepaid hours), and then by at most the reserve of the runs that were admitted, since their
extensions are never refused. With `max_concurrent = 2` and the 1425 minute longest deadline of a
day long worker that reserve is at most 1492 minutes a run (a Job resumed onto a worker about to
expire; 1267 minutes on a freshly booted 240 minute worker), at `hourly_cost_eur`; with a 12 hour
worker (705 minute deadline) it is 772 and 547 minutes.

## A run that stops making progress (0.234.0)

Until 0.234.0 a cloud run could sit for hours and then fail `DeadlineExceeded` with "the Job has
no pod left to read a log from" and nothing else. B347, B348, B326's continuation, B292, B349 and
B350 (2026-11-28 to 30) all did, and none of them was a hung agent: each lost its worker. The
first three were resumed onto a fresh worker whose pod was not bound yet, and the next pass
stopped that worker as idle; the other three ran for their worker's 240 minute TTL, every hourly
extension was refused by the daily cost cap, and kc-burst reaped the worker mid run. Either way
the replacement pod was pinned to a node that no longer existed and waited, Pending, for the
Job's 705 minute deadline. Four rules now hold:

- **A pinned worker is busy** (see "Burst workers"), and **a running Job's worker is always
  extended**, past the daily cap if need be (see "Daily cost cap", 0.235.0).
- **A Job whose worker is gone ends now.** A released Job pinned to a worker that is no longer a
  node, with no pod running, for 3 minutes ([`LOST_WORKER_GRACE`], [`lost_worker_jobs`]), is
  marked `jesse.dev/lost-worker: <node>` and stopped through its deadline, as a cancel is. Its
  report's failure begins `its worker <node> is gone (stopped or reaped by kc-burst)`. It is not
  continued or retried.
- **The whole log is kept.** Every watcher pass, the bridge reads each running cloud pod's whole
  agent log and, when it has grown, writes it to the run record's directory as
  `<root>/runs/<run_id>/agent-<pod>.log`, with anything shaped like a credential masked
  ([`mask_credentials`]). If the log the API serves ever comes back shorter than the copy (the
  kubelet rotated it at 10 MiB, or a restarted bridge reads less than the file on disk holds),
  the copy is set aside as `agent-<pod>.log.<n>` first, so nothing already kept is overwritten.
  The finished pod's log is read once more when the Job is reported, so the copy holds its last
  lines too. When the pod is gone by then, the report shows the last 200 lines of that file: the
  entrypoint's own report when the copy caught it (a SIGTERM's), else a failure that names the
  path. The tail a report shows is masked the same way. This, not a longer
  `ttlSecondsAfterFinished`, is what keeps the log: Kubernetes deletes a Job's pods the moment
  its `activeDeadlineSeconds` passes, and a pod lost with its worker is gone whatever the Job's
  retention, so only a copy taken while the pod ran survives both. A restart keeps it too, which
  the in-memory tail did not.
- **An idle run ends.** `[devjob.cloud] agent_idle_minutes` (default 45; 0 turns it off) reaches
  the entrypoint as `IDLE_WATCHDOG_SECONDS`. Beside every agent turn and every test command the
  entrypoint samples once a minute: the run is active while the turn's or the test's output
  grows (for an agent turn, its session transcripts too), while a new checkpoint is pushed, or while its whole process tree uses at least 10% of
  one CPU (`IDLE_CPU_PERCENT`, from `/proc`), so a long `cargo build` or test that prints
  nothing but works is never ended. When none of the three has happened for the whole window it
  writes the reason, the process tree and every process in the pod (command names only, never
  arguments, which hold the prompt) to the log and to the report's final message,
  stops that tree, takes the final checkpoint, and ends the run as `failed`, the failure
  beginning `idle 45 min:`; the report's log section is the last 200 lines of the pod's log, as
  always. This half is in `images/dev-agent/run.sh` in `jeremyandrews/k3s`; an image without it
  ignores the variable.

## Postgres and Redis beside the agent

Since bridge 0.223.0 every cloud pod also runs Postgres 16 and Redis 7, so a run's database and
cache integration tests run on the worker, not only in GitHub CI. They are native sidecars
(`initContainers` with `restartPolicy: Always`, Kubernetes 1.29 or later; kc1 is 1.36): each
passes its startup probe before the agent starts, and both stop when the agent exits.

- `postgres`: `postgres:16`, user / password / database `trovato` / `trovato` / `trovato_test`,
  `PGDATA` on its own 4Gi `emptyDir`, started once `pg_isready -h 127.0.0.1 -U trovato -d
  trovato_test` answers (over TCP: the image's first-boot server answers on the socket alone,
  then restarts).
- `redis`: `redis:7 --save "" --appendonly no`, no persistence, started once `redis-cli ping`
  answers.

Both run as their image's own non-root user (uid and gid 999), with no privilege escalation, no
capabilities and the runtime's default seccomp profile, and both listen on the pod's loopback
only: no Service, no port. The agent's environment gains exactly what trovato's CI sets:

```
DATABASE_URL=postgres://trovato:trovato@localhost:5432/trovato_test
REDIS_URL=redis://127.0.0.1:6379
```

**The pod's total is unchanged.** The sidecars have fixed sizes, taken out of the agent's
requests and limits, so the agent plus the sidecars is exactly `job_memory_request_gi` /
`job_memory_gi` and `job_cpu_request` / `job_cpu`, and the `jesse-dev` ResourceQuota needs no
edit:

| container | memory request / limit | CPU request / limit |
|-----------|------------------------|---------------------|
| postgres  | 512Mi / 1Gi            | 500m / 500m         |
| redis     | 128Mi / 256Mi          | 250m / 250m         |
| agent     | configured − 640Mi / configured − 1.25Gi | configured − 750m |

On the live 28Gi / 8 CPU pod (26Gi / 7 CPU requests) the agent keeps 25984Mi / 27392Mi and
6250m / 7250m. `CARGO_BUILD_JOBS` is the agent's CPU limit rounded down (7 there; 3 on the 4 CPU
default). The bridge refuses to boot when the configured sizes leave the agent under 2Gi or
1 CPU, request or limit, or when `job_memory_request_gi` is not below `job_memory_gi` (the
sidecars' memory requests sit under their limits, so equal totals would give the agent a request
above its limit).

`[devjob.cloud] services = false` builds the single-container pod of 0.222.0, byte for byte, with
the agent holding the whole pod.

The k3s Job template (`cloud/infrastructure/jesse-dev/job-template.yaml`) should mirror this:
the two sidecars, the `pgdata` volume, the two URLs and the agent's reduced share.

## Merging

A cloud run merges when it is asked to (`merge: true`, or `devjob-merge: true` in its draft) and
its repository matches nothing on the deny list (`[devjob.cloud] merge_deny`, always including
`tag1consulting/scolta*` and `tag1consulting/goose`). The bridge then sets `AUTO_MERGE=true` and
passes the deny list as `MERGE_DENY`, which the entrypoint checks again.

The Job, not the agent, merges. The agent runs with no `GH_TOKEN` and no git credential store
(`AGENT_GITHUB=none`) and is told to commit only. After it exits the entrypoint rebases, runs the
test command, pushes `jesse/<slug>`, opens the pull request (`[<run id>] <title>`), then waits for
every workflow run whose `headSha` is the exact head to finish: merge only when all concluded
success or skipped; pending, red or no run at all is not merged. If `origin/main` moved it
rebases, tests, pushes with a lease and waits again (three attempts). The merge is `gh pr merge
--squash --delete-branch --admin --match-head-commit <head>`, read back with `gh pr view`. It never
pushes to `main`. The rule is `merge-guard.sh` in k3s, tested there; the bridge's half (when to
ask, the deny list) is tested in `devjob/tests.rs`.

The credential is `GH_TOKEN` in the Secret `jesse-dev-agent-keys` in `jesse-dev`. The agent and
the entrypoint are the same user, so hiding the token stops an agent following a Studio style
"merge it" sentence, not one that goes looking; the token's own reach is the wall. The bridge's
kubeconfig is the ServiceAccount `jesse:devjob`, which can create Jobs in `jesse-dev` (and so,
through a pod, read its Secret) and nothing else; chat turns use `jesse:jesse`, which cannot.

## Several pull requests in order

A cloud run may ship several pull requests, in order, each merged once CI is green before the
next is cut, as a Studio run does with a prompt that says "Part 1, then Part 2, each merged before
the next is cut" (since bridge 0.229.0, with the dev-agent image of k3s DJ31). The agent commits
each finished part but the last on a branch of its own, cut from `origin/main`, and asks for it
in `part.txt`; the entrypoint ships it as `jesse/<slug>-part-<n>`, titled
`[<run id>] Part <n>: <title>`, through the same test, push, CI wait and merge guard, then resumes
the agent on the new `main` in the same session. The last part is the run's own pull request.
The prerequisite path (`prerequisite.txt`, a fix outside the task shipped first) is the same
mechanism. The agent still holds no credential: it asks, and the entrypoint ships.

A part the run may not merge (no `merge`, a repository on the deny list, a reviewed run's held
first Job, whose `AUTO_MERGE` is empty) is opened as a draft and stops the run with a
`NEEDS YOU:` line naming it, since the next part cannot be cut on an unmerged one. A reviewed
cloud run therefore does not yet ship parts the way a reviewed Studio run does (its first part
held for the review, the rest shipped by the answering round): that needs the entrypoint to hold
at a part and the answering Job to continue it, which it does not do yet.

The report lists them all: `pull_request:` stays the run's own, and a run that shipped any part
or prerequisite adds `pull_requests:`, every pull request in order, its own last, each
`<url> <squash commit>` (the URL alone when it did not merge). The bridge reads `pull_requests`
when it is there and falls back to `pull_request` (`DevJobReport::pull_requests`); the Inbox
report lists them in order under its title, and the push ends `· pull requests #4, #5, #6`.

## Lifecycle

The Studio's, on the run's record: strand and item launch (the start turn, sent once when the Job first runs on a worker: its pod seen
running, or its agent container started in a pod that has since ended; never when the run is
queued or its Job made, 0.245.0; the Job carrying the
strand labels and the report the strand keys), `queued → running → reported / failed /
cancelled`, `devjob_status` by run id (or Job name), `devjob_list` (the record under `studio`,
with `host: "cloud"` and `job_name`, once: its Jobs are not listed again under `cloud`, 0.227.0),
`devjob_priority`, `devjob_cancel`
and `devjob_close`, and the Studio's own settling and archiving. The report is
`Inbox/<date>-run-<run_id>.md` with `host: cloud` and `run: <run_id>` in its front matter, the
agent's own report (it writes `$JESSE_RUN_REPORT`) as the report's final message, and a push.
`DevJobs::finalize` writes it from the pod's log, then ends the record's round with its path and
outcome (`HostRuns::cloud_ended`). A continuation (see "Continuing a capped run") is the same
record's next round: the record stays `running`, its `cloud.job_name` moves to the new Job and
`cloud.jobs` lists every link.

Cancel (`devjob_cancel`, or the Runs page) goes through the record (`HostRuns::cancel`): a
queued run is cancelled; a run on the cloud asks its Job to stop (`CloudJobs::cancel`, the
cloud host's `DevJobs`): a Job not yet released onto a worker is deleted and the run is
cancelled at once; a running one is stopped through `activeDeadlineSeconds` and reported, and
its report ends the run as cancelled. A cancel that lands while the Job is being made stops the
Job as soon as it is named.

## Review, and a further round (0.227.0)

A cloud run is reviewed as a Studio run is, by the same code (`docs/design/one-run-pipeline.md`).

- **Who reviews.** `reviewer`, `reviewers` and `review_focus` on `devjob_start` with `host:
  "cloud"`, else the draft's `devjob-reviewer:`, else `[hostrun] default_reviewers`, checked and
  refused by the same words (`HostRuns::resolve_reviewers`). `none` is no review.
- **The implementing Job is held.** Its Job carries `REVIEW=hold` (and the annotation
  `jesse.dev/review: hold`): the entrypoint pushes `jesse/<slug>` and opens the pull request as a
  draft, then stops. No CI wait, never ready, never merged, whatever the run's merge decision (its
  `AUTO_MERGE` is empty too; the merge annotation keeps the decision for the answer); the agent
  is told the run does not merge. Its checkpoint stays, taken again on the pushed head, so
  the progress file survives. Nothing is pushed to the phone for it.
- **The review.** When that Job reports, the record goes `reviewing` (`RunRecord::starts_review`,
  the Studio's rule) and the watcher runs the Studio's review: the pushed branch is fetched read
  only into the bridge's bare clone, the range and diff are read from a scratch checkout
  (`<run dir>/review-range`, removed at once), and every reviewer reads its own detached checkout
  of the head with the same prompt (`perform_review`). The note and the hand off are the Studio's.
- **The answer.** The hand off queues the run's next round with `handoff_reply`'s text, as on the
  Studio, but for the cloud: no Studio slot takes a run already on the cloud. A cloud slot takes
  it in queue order and makes the next link of the run's chain, `<run_id>-c<n>` (DJ29's naming,
  `RUN_ID` still the run's own, so the pull request keeps its title), with `REVIEW=answer`. Its
  prompt is the run's prompt, then the round's text under `### Next round`, then the cloud
  paragraph. The entrypoint checks out the run's branch as pushed, with its open pull request,
  restores the kept checkpoint and progress file, pushes to the same branch with a lease, and
  waits, marks ready and merges under the run's merge decision (`merge` or `devjob-merge`, the
  deny list, CI green on the exact head). Its report gets the Studio's marks: `PARTLY
  REVIEWED:` when one review could not run (a run recorded before 0.240.0 may still get
  `UNREVIEWED:`), and `REVIEW LEAK:` from the leak check of its
  new commits (the pull request's head, fetched read only into a scratch checkout,
  `<run dir>/review-answer`, removed at once) and of the run's pull requests. The reviews are
  marked answered, their notes archived and linked.
- **No merge before the review (0.240.0).** The review starts when the first Job with work
  reports, whether it ended reported, `NEEDS YOU:` or awaiting merge. A `NEEDS YOU:` Job is
  reported and pushed at once and its review runs in the background; a reply before the hand off
  is held and goes with the findings in one round. A further round while the run is held (a
  reply, a continuation) runs as `REVIEW=continue-hold`: it continues the branch like `answer`
  but `AUTO_MERGE` is empty, so it never merges. **It needs the dev-agent image that accepts
  `continue-hold` before this bridge is deployed** (since 0.247.0 the image channel chooses
  it; see "The image channel"). When the
  run would merge at green, the held paragraph says the pull request is left open as a draft for
  a further round of this run, which merges it once every CI run on its head is green.
- **When the review cannot run** the Studio's rule holds: one retry by a fallback, then the run
  goes `needs_you` with `NEEDS YOU: the review of this run could not run (<reason>). Nothing was
  merged. Reply to run the review again.`, and no Job is made until a reply runs the review again.
- **Unreviewed.** Only a `local/` repository can run with `none`, and the cloud has none; a start
  that would leave a run unreviewed is refused (0.240.0). A cloud run with no `REVIEW` merges as
  before 0.227.0 only when it was recorded before 0.240.0.
- **Reply and `devjob_review`.** `devjob_reply` on a finished cloud run queues the same kind of
  round, answered by the next link on the same branch and open pull request; a run whose branch
  is gone (merged and deleted) has nothing to continue from and is refused, as on the Studio.
  `devjob_review` reviews a finished cloud run's pushed branch the same way.

A link is a link: an answer counts against `max_continuations` like a capped Job's continuation.

**Jobs from before 0.226.0.** A Job an earlier bridge created has no record that owns it (its
run either had none, or was closed `moved to the cloud`). It finishes under the old path: it is
released, reported and continued as before, listed read only on the Runs page, and
`devjob_cancel` and `devjob_status` still reach it by run id or Job name. It counts against the
cloud's slots.

## A message to a running run (0.230.0)

`devjob_reply` on a running cloud run queues a message, exactly as on the Studio (`bridge/README.md`,
"A message to a running run"). It is the same `jesse-hook steer` after every tool call, the same
message files and the same text. Only two things differ, how the mailbox gets its files and how
delivery is read back. The mailbox is the ConfigMap `steer-<run id>` (lowercased) in
`jesse-dev`: one key per message, named and filled like the Studio's file. The bridge creates it
before each Job of the run is made, with every message still waiting, and patches in each new
one. Every Job of the run mounts it read only with `optional: true` at `/jesse/steer`, which the
agent's `JESSE_RUN_MAILBOX` names. Kubernetes refreshes a mounted ConfigMap within about a minute,
so that is when the pod sees a new message. A ConfigMap mount takes no markers, so the image's
`run.sh` gives the hook a writable marker directory (`JESSE_RUN_MAILBOX_MARKS`) and the pod's own
log (`JESSE_RUN_DELIVERY_LOG`). There it prints `JESSE_MESSAGE_DELIVERED <id> <time>` per
delivery. The watcher reads those lines from the running pod's log (and `finalize` from the final
one) into `delivered_at`. It reads the log from two minutes before the oldest waiting message
(up to 64 MiB), not a fixed tail, so a chatty agent cannot push a delivery line out of reach.
It takes the delivered keys out of the ConfigMap so a continuation's pod never hands them over
again. `finalize` does that before it decides on a continuation; when the ConfigMap cannot be
trimmed, it stops and the next pass tries again. The ConfigMap is deleted when the run's last Job
ends, unless that Job continues from its checkpoint, and when a Job cannot be made at all. Claude Code and Codex take the hook's context (Codex
checked live on codex-cli 0.169.0). For a Gemini run, or when kc1 refuses the patch, the answer
says "queued for the next round only", and the message goes at the head of the next round.

## The Claude usage limit (0.236.0)

The cloud's agent runs on a Claude account of its own, with its own session, weekly, per model
and spend limits. When that account refuses the agent, the pod exits about 3 seconds in with
`failure: agent exited 1` and a last message such as `You've hit your individual spend limit ·
… · your weekly limit resets Dec 3, 9am (UTC)` or `You've hit your session limit · your
session limit resets 8pm (UTC)`. Before 0.236.0 the run failed and the next queued run started
on the same exhausted account, and died the same way.

**Detection.** `devjob::cloud::limit_refusal` reads the report: it failed, its agent is Claude,
the agent itself exited non zero, the Job did not hit its own deadline, and the agent's last
message opens with the CLI's refusal (its first line starts `You've hit your` and names a
`limit`). The entrypoint's own lines ahead of it, matched exactly as it writes them
(`github: hidden from the agent`, `steer: messages from …`, `checkpoint: …`, `version: <n>
(Claude Code)`, `agent turn limit: …`), are passed over; an agent's heading that only resembles
one is not: every refused run's message
on 2026-11-30 opened with `github: hidden from the agent`, and before 0.237.0 that line was read
as the first, so BG4cc, BG4cd and B90ab were reported failed instead of held. Text that only quotes those words, another agent's failure and any other failure are
reported as before, and so is a cancelled run or one whose worker was lost. A further round on a
run whose pull request is already open is held like any other. The reset is read from the
message's `resets …` (`Dec 3, 9am (UTC)`, `8pm (UTC)`, `6pm`; with no zone the bridge's own, as
the Studio assumes); a message that names none waits an hour, as the Studio's pause does.

**The hold.** A refused run is held, never failed. Its round ends with outcome `held` and no
Inbox report; the run goes back to `queued`, `waiting_for: cloud limit`, `resume_at` the reset,
its place in the queue, its branch, its checkpoint `-wip` ref and its prompt as they were. The
refused Job is kept aside on the record (`cloud.limit_refused`), so the next attempt is the Job
a fresh launch of the same round would make. The record's `cloud.limit` marks the hold
(`since`, and `probe` while it is the probe). One push goes out for the whole pause, the first
time a run is held: **Cloud paused**, `<n> cloud run(s) held for the Claude usage limit until
<local time>`. A Job already running when the hold began that is refused too joins it, with no
second push, and the hold waits for the later of the two resets.

While the hold is on the cloud starts no new Job. Every queued run only the cloud may start
shows `waiting_for: cloud limit`; a queued run whose draft says `devjob-host: any` and never
started on the cloud may still start on a Studio slot. A Job already running is left alone. A
Job made before the refusal and still suspended, waiting for a worker, stays suspended and
holds no slot until the hold lifts: only the probe's Job is released or asks for a worker.

**The release.** At `resume_at` exactly one held run starts, the first in the queue's order, as
the probe; nothing else starts while it is out. Once its agent has been running for 5 minutes
(the refusal comes seconds in), or its Job reports (or reaches its time limit and continues),
the hold lifts: every held
run waits for a cloud slot again (`waiting_for: cloud`) and starts under the usual slot rules
and daily cost cap. A probe refused again goes back to the queue and the hold moves to the new
reset, with no new push. A probe that fails for another reason (its clone, a lost worker) or is
cancelled says nothing of the limit: the hold stays, and the next held run due is the probe. A
`devjob_reply` on a held run (Jeremy raised the limit) releases it at once as the next probe,
ahead of any other held run already due; its round stays the one the limit held, so the reply
text adds no round. A bridge that stops between taking a probe and naming its Job never adopts
the refused Job as the probe's.

**Apart from the Studio.** The Studio's own pause (`paused`, its `limit` wait) counts only
Studio runs, and the cloud's hold counts only the cloud's: a cloud refusal never holds a Studio
run, and a Studio pause never holds a cloud run.

| The run | `status` | `waiting_for` | `resume_at` |
| --- | --- | --- | --- |
| Held, waiting for the reset | `queued` | `cloud limit` | the reset |
| Held, the reset passed, no probe out yet | `queued` | `cloud limit` | the reset |
| The probe | `running` | none | none |
| Another queued cloud run during the hold | `queued` | `cloud limit` | none |
| After the hold lifts | `queued` | `cloud` | none |
| Held by pacing on the cloud's account | `queued` | `limit (pacing)` | the reset |

`devjob_list`, `devjob_status` and the Runs JSON show these as they are; the app needs no change.

When the hold lifts with held runs still queued, one **Runs resumed** push says how many start
again (0.237.0).

### Pacing (0.237.0)

Pacing (`bridge/README.md`, "The usage limit: the pause, and pacing") is per Claude account.
Before the cloud's pass takes a run for a Job it decides on the cloud account's latest windows,
with the same keys (`[devjob] pace_five_hour_pct`, default 85; `pace_seven_day_pct`, default
95), the same freshness rule and the same override (a reply, a start with `again`). A held run
only the cloud may start shows `waiting_for: limit (pacing)` and `resume_at` the reset, and goes
back to `waiting_for: cloud` at the reset. A run the reactive hold holds keeps `cloud limit`.

**The cloud's account is not paced today.** Its agent signs in with `CLAUDE_CODE_OAUTH_TOKEN`
from the cluster Secret `jesse-dev-agent-keys`, which this bridge never reads; it is a different
account from the Studio's own `claude` login (on 2026-11-30 it hit its weekly spend limit, due
to reset Dec 3 9am UTC, while the Studio's seven day window stood at 4%). With no reader for it
pacing is blind for the cloud (logged once an hour) and the reactive hold above is its one
guard. The Studio's pacing never holds a cloud run, and the cloud's never holds a Studio run.

## Who writes the code (0.239.0)

A cloud run chooses its author exactly as a Studio run does (`bridge/README.md`, "Who writes the
code: the author, and overflow"). The only difference is where the credentials come from: the
cluster Secret `jesse-dev-agent-keys`, never the bridge.

- **Asking for one.** `devjob_start` with `host: "cloud"` takes `agent`: `claude`, `codex`,
  `kimi` or `any`, as on the Studio, and `gemini`, which only the cloud runs. A draft may say the
  same as `devjob-agent:`. The start wins over the draft; with neither, `any` (or the agent
  `[devjob] default_agent` names, when it names one other than Claude). The cluster refuses
  `kimi` and `any`.
- **Overflow.** An `any` cloud run whose round would wait only because Claude
  is held in the cloud (the usage limit hold, or pacing on the cloud's account), runs that round on its
  current overflow agent while that agent is available (see below), else on the first
  available agent of `[devjob.cloud] overflow_agents` (default `[devjob] overflow_agents`,
  itself `["codex", "kimi"]`; `[]` turns it off). Available means a cloud credential for it has
  not failed in the last `[devjob.cloud] credential_retry_minutes` (default 60); the Studio's
  own health checks of its Codex and Kimi never apply to the cloud. With none available the run
  waits as a Claude run does. With `[devjob] default_agent` set to an agent other than Claude, a
  cloud run that names none runs that agent, as it always has; with the default (Claude) it is
  `any`, as on the Studio. Slots, the per repository cap, priority, the cost cap and
  continuations are unchanged.
- **Picked again at every round (0.243.0).** As on the Studio, an `any` run's author is picked
  each time a cloud slot takes a round of it: Claude whenever Claude is not held in the cloud,
  else its current author while available, else the first available overflow agent, else it
  waits. It is recorded as on the Studio (`author`, `author_launch` with the image's program and
  the model, `overflow`, and `rounds[].author` with `rounds[].author_reason` when it changed). A
  round on a new author is a fresh Job given the task, what the previous round reported and the
  reply. A continuation (a capped Job going on as the next) is the same round: same agent and
  model. A run named for one agent keeps it. A round the limit refused waits for its reset and is
  the hold's probe, on Claude. Only a Claude round waits on the hold: a Codex, Kimi or Gemini
  round is taken while it is on, its Job is released onto a worker, and it is never the hold's
  probe, never lifts it and is never held by it.
- **The Job.** `AGENT` is the author (`claude`, `codex`, `kimi`, or `gemini`). A Codex Job gets
  `CODEX_MODEL` and a Kimi Job `KIMI_MODEL`, the model the Studio's author resolution names (the
  `codex-write` and `kimi` registry entries), so one setting names the model on both hosts;
  `MODEL` stays the Claude run's own and is empty for them. A Claude or Gemini Job is what it
  was. The image needs the `AGENT=kimi` and `CODEX_AUTH_JSON` support of `images/dev-agent` in
  `jeremyandrews/k3s` (DJ45).
- **A failed credential.** The entrypoint reports `failure_kind: credential` with `agent: codex`
  or `agent: kimi` when the agent's key is absent or the provider refuses it on the first call.
  The bridge reads those two fields only. The agent is passed over in the cloud for
  `credential_retry_minutes` (the failure is kept on the run's record, so a restarted bridge
  keeps it out too), with one push, **Cloud Codex credential failed** (or Kimi), naming
  the Secret keys (`CODEX_AUTH_JSON or OPENAI_API_KEY`, `FIREWORKS_API_KEY`). An overflow run
  whose first Job failed so goes back to the queue with its author open (its Job set aside as
  `credential_refused`, outcome `credential`, no report) for the next overflow agent, or to wait.
  The run's reviewers go back to what it asked for, since a reviewer stood down for the failed
  author may suit the next one. A run that asked for the agent by name, or that ran already, is
  reported as its report says. A report naming an agent other than the run's own author puts
  no agent out of use.
- **Who reviews.** As on the Studio: an author never reviews its own run; a Codex run is
  reviewed by Claude (`opus`) when the Studio's Claude is not held, else by Kimi; a Kimi run by
  Codex. The Studio's reviewers review cloud runs, so it is the Studio's Claude that counts.
  Naming the author is refused at the start, in a later `devjob_review` and as a review time
  fallback.
- **Visibility.** `devjob_list`, `devjob_status` and the Runs JSON carry `agent`, `author` and
  `author_model` as for a Studio run; `devjob_start`'s answer carries `agent` as an object,
  `{asked, author, model, overflow}`, as the Studio's start does; the Inbox report's front matter adds
  `author:`, `author-model:` and `overflow:` after `run:` for a Codex or Kimi run; the **Run
  started on Codex** (or Kimi) push is sent once the run's Job is made, saying `Claude is held
  in the cloud for the usage limit` or `Claude is paced in the cloud (…)` for an overflow.

### Which Claude model a cloud run gets (0.260.0)

Every Claude Job names its model in `MODEL`. A run's own model wins: a draft's `devjob-model:`
or a start's `model`. A run that names none gets its pool's `[devjob.cloud] model`, default
`opus` (Claude Code's alias for the newest Opus); a model id such as `claude-opus-5-5` works too.
A pool table may set its own `model`, which applies to that pool's Jobs only.

The setting is read when the Job is built, not when the run is queued, so a run queued before
the setting changed, a capped run's continuation (`-c2`, `-c3`), an answer to a review and a land
round all get the setting in force at that moment. Before 0.260.0 the bridge sent an empty
`MODEL` for such a run and the result depended on the image and the account default (Sonnet).
An empty or blank `model`, or one that is not a model id (at most 200 of `a-z`, `A-Z`, `0-9`
and `. _ - : / @`, the bounds a start's own `model` has), refuses to boot, named under its own
table. Codex, Kimi and Gemini Jobs are unchanged: Codex and Kimi take their author's model (`CODEX_MODEL`, `KIMI_MODEL`),
Gemini its run's own or none.

The record keeps the model its newest Job was given as `cloud.job_model`, written with the Job's
name in one write, read back from the Job itself for an adopted Job and for a continuation, and
cleared by a Job given none (a round that moves to Codex or Kimi). `devjob_list` and
`devjob_status` show it as `author_model`; `devjob_status` and the Runs JSON also show it as
`model` for a run with no model of its own. `devjob_status` asked for a cloud Job by its name
shows the `model` that Job was given. Before its first Job a Claude run with no model shows
none.

## On the app's Runs page

`GET /jesse/runs` lists a cloud run as the run it is: its record's row, with `host: "cloud"`
and `job_name`, counted under `counts.cloud`, not the Studio's tallies. `GET /jesse/runs/:id`
(with or without `?host=cloud`) serves the record, with the Job's current `waiting_for`,
`last_line` and `elapsed_secs` while it runs; `/log` is the Job's log. `cancel`, `close`,
`archive` and `unarchive` act on the record as for a Studio run; `reply` and `review` are
refused by it until Part B. The app still hides the action buttons on a cloud row (it decides
by `host`); that is an app change of its own.

A Job no record owns (from before 0.226.0) is still merged in read only (0.216.0's behavior):
`cloud_available` (false, with `cloud_unavailable`, when there is no cloud host or kc1 does not
answer within 3 s), its detail and log by `?host=cloud` (503 when kc1 fails or does not answer
in 6 s, 404 only when it answers without the run), and every action refused with "cloud runs are
managed through Jesse". `src/hostrun/cloud.rs` has the details. Its status:

| The Job | Status |
| --- | --- |
| Suspended, waiting for a slot | `queued` |
| Released, not finished (scheduling, running, being cancelled) | `running` |
| Finished, cancelled | `cancelled` |
| Finished, outcome `pull request opened` or `no changes` | `reported` |
| Finished, outcome `failed` | `failed` |
| Finished, not yet reported | `failed` if the Job failed; `running` if it completed |
| Finished, an outcome this build does not know | `reported` if the Job completed, else `failed` |
| Finished, outcome `held` (refused by the usage limit) | never listed alone: only a run record's Job is held, and its run shows `queued`, `waiting_for: cloud limit` |

## A run that merges and ends with its pull request open (0.250.0)

`pull request opened` maps to `reported` whether or not the Job merged it, and `reported` is
terminal: before 0.250.0 nothing watched it, so a run whose three CI waits ran out (flaky checks,
a moving `main`) sat with its pull request open until someone replied. In December 2026 about 25
trovato runs did, for up to five days, blocking the runs that depended on them.

The bridge now lands such a pull request itself (`src/hostrun/land.rs`). A round that ends
`reported` on a run that merges (a cloud run whose merge decision is at green; a Studio run whose
recorded `merges` is true; never a `local/` repository or one on the merge deny list), whose report
names its pull request and which is not held for its review, marks the run due. The watcher's land
step, after the merge watch, reads that pull request (`gh pr view --json state,isDraft,mergeable,
headRefOid,headRefName,isCrossRepository,baseRefName,statusCheckRollup,mergedAt,mergeCommit`) and its base branch's head on a
task of its own, never on a round's finish path or under the record lock (each `gh` read is
stopped after 120 seconds, so a hung call never holds a check), and decides in this order:

| The pull request | What the sweep does |
| --- | --- |
| Its head is not the run's branch, or is a branch of that name in another repository (a fork) | The landing ends; nothing is rounded |
| Merged or closed | The landing ends; nothing more |
| CI pending | Waits and reads it again in 10 minutes (pending on one head for 6 hours counts as red) |
| Conflicting | A land round: merge `origin/main` and resolve |
| Green and mergeable | A land round: merge |
| Red, or no CI | A land round: fix and re-trigger. When the last land round started from the same `main` and still ended red, only once 6 hours have passed |
| 4 land rounds in a row already | `needs_you`, first line `NEEDS YOU: <url> is still open (<verdict>) after 4 automatic land rounds.`, hourly reminders, nothing queued |

A land round is a round like a reply, `auto: "land"`, at the run's own priority, with its author
rules and review mode: a cloud land round runs as `ReviewMode::Answer`, so its Job merges at green.
Its text tells the agent to `git fetch origin` and merge `origin/main` first (never rebase, never
force push; a cloud Job's own rebase onto `origin/main` before it pushes is kept), then the
verdict's task, to fix what the change broke, to name a failing check in code the change did not
touch that passes on `main` and re-trigger CI with an empty commit without editing that test, its
weight or any time budget, and then to merge by the run's own rule (a Studio run: `gh pr merge <n>
--squash --delete-branch --admin` once CI is green on the head; a cloud run: the Job merges).
Any round other than a land round, a continuation, a limit round or a restart round (Jeremy's
reply, a review hand off) resets the count. A land round that cannot be prepared (its branch
cannot be fetched or merged locally) is tried at the next check; 4 such checks in a row send the
run to `needs_you` the same way. The cap reopens a run that was archived or closed with its report
as a question. At most
3 land rounds of one repository are queued or running at once, oldest pull request first. A run
Jeremy closed or archived, one superseded by a newer run of its item, one whose item is ticked, one
held for its review, and one queued, running, reviewing or awaiting a merge are never swept; a run
closed only because its report was archived, or archived only for its age, still is.

**A land round only lands (0.263.0).** A land round has its own agent budget,
`[devjob] land_round_agent_minutes` (default 60), stamped on the round when the land sweep queues
it (`rounds[].agent_budget_minutes`): a later change of the key never touches a round already
queued, and a land round queued by an older bridge (no stamp) keeps the run's own limit and is
never stopped or handed off for it, so a deploy stops nothing that is running. On the cloud the
budget is the land round's Job's agent time limit (`AGENT_TIMEOUT_SECONDS`; the Job's CI waits and
merge come after it, outside it, as for any Job; a run that asked for less keeps its own). On the
Studio the watcher stops a land round whose agent has run that long (SIGTERM, then SIGKILL after
the cancel grace). A usage limit resume or a restart of a land round is the land round going on
and keeps its budget. Its text says so: the round only resolves conflicts with `main` and fixes
failures the merge caused, within about an hour; if it needs more, the agent commits what is
done, starts a line of its report with `needs a normal round` and says why, and stops. Only a
line that starts with the phrase (past list marks, quote marks, emphasis or backticks) counts:
the phrase quoted or denied inside a sentence does not.

A land round that ends unmerged because its agent ran out of that budget, or whose agent asks
that way, hands its work off: the bridge queues the next round at once as a normal round
(`auto: "handoff"`), never as another land round. A cloud Job whose own pull request merged hands
nothing off. A cloud land round's Job at its limit is never continued (a continuation would hold
the reserved slot again); its report leads with `HANDED OFF: the land round ran out of its 60
minute agent budget; its next round is a normal round, not a land round.` and the checkpoint the
bridge checked (`Its work is saved on jesse/<slug>-wip at <sha>.`). The normal round is told to
start from that commit and no other; with no checked checkpoint it names none. The report of a
land round whose agent asked leads with the same line, its reason `the land round's agent said it
needs a normal round`. A retried report pass reads the line back, so the handoff is never lost.
One push, `Run <id> handed off`, carries the line; nothing goes on the attention list, since the
run is moving. What the normal round needs from origin is read outside the queue's lock; if the
round cannot be queued (its branch gone from origin, say), the run goes `needs_you` with why.

The normal round is ordinary work: it waits in the queue by the run's own priority (not ahead of
other work, as the bridge's resumed rounds and land rounds do), may take any pool but a
`land_rounds_only` one (it is not a round that pool takes, nor is a continuation or retry of it),
and runs with the run's full time; the pool trial counts its Job as `reply`. The land round's
record keeps why (`rounds[].handed_off`; a Studio round stopped at its budget also has
`budget_stopped_at`). The cap still counts only land rounds: a handoff round neither counts nor
resets it, so land rounds that keep handing off still reach the 4 before Needs me. Once the normal
round reports, the land sweep reads its pull request as after any round.

### Stuck runs

The first unresolved run sends **Run stuck**. Every hour after that the bridge sends
one **Stuck runs** notification covering all unresolved runs. Urgent runs come first,
then high priority runs, then the rest, oldest first within each group. Each line gives
the plain item description, run id, reason, age, live work and full pull request URL
when available. The clock lives in the records and survives a restart. A run that
becomes stuck while others already are gets its own **Run stuck** at once, then joins
the hourly digest without moving its deadline. Runs that become stuck in the same
watcher pass share one alert.

After the land cap, a reply can queue more work. The reminder keeps naming the pull
request while that work is queued or running. If that work stops again with a new
question or failure, its reason replaces the cap line and is sent at once; the alert
still belongs to the pull request. A merge or close on GitHub clears it,
as does closing, archiving or superseding the run or ticking its item. A regular
`needs_you` question clears on a reply or close. Failed and interrupted runs show
the failure and whether work was saved until continued or closed. The existing
stall detector adds a quiet run until activity resumes. Waiting for capacity alone
never qualifies. Usage limit notifications and the daily merge reminder are unchanged.

`devjob_list.stuck` covers the whole run store, including runs outside the recent
finished list. Each entry contains `run_id`, nullable strand `item_id`, plain `title`
(first sentence, at most 180 characters), `status`, `reason`, `since` (RFC 3339),
`age_ms`, `host`, `priority`, nullable `pull_request_url`, `round_live` (queued,
running or reviewing), and `last_push_at` (RFC 3339, null until included).
`devjob_status` includes the run's `attention` while unresolved. Sweeps can report
this list directly. The bridge sends the notifications.

### Landing after a fix

How a fix on `main` reaches the waiting pull requests, now and later:

- Every land round starts from the newest `main`, so a fix merged there reaches the pull request on
  its next round.
- A base head newer than the one the last land round started from rounds a red pull request at
  once: when a CI fix merges, every red pull request of a merging run is rounded at its next check.
- A run still queued or running is cut from, or rebased onto, `main` already, and is swept when it
  ends.
- On the first pass after the bridge starts, every eligible record already on disk, however old (a run archived
  only for its age included), is read for its pull request and swept, so pull requests left idle by an older
  bridge are picked up with no hand reply, 3 per repository at a time, oldest first.

`GET /jesse/runs/:id`, `devjob_list` and `devjob_status` carry `landing` on a run the sweep looked
at: its `url`, `rounds_used` of `round_cap`, the last `verdict`, `checked_at` and `next_check_at`,
`main_red` while it waits for a red `main`, and `ended` or `stopped` once it is over.

### A red main holds runs at CI (0.264.0)

Before 0.264.0 the scheduler and the land step treated every red pull request as the run's own
failure. With `main` itself red, a land round tried to fix breakage the run did not cause, often
up to the cap; a normal round saw red CI with no word that `main` was red; and the queue kept
starting work that would hit the same failure. Now (code: `bridge/src/hostrun/mainhealth.rs`):

- **Main health, per repository.** For every GitHub repository with a queued, running, reviewing
  or landing run, and (0.271.0) every one whose record is red or names a `pending_head`, live run or
  not, the watcher reads the check runs of its default branch's head every 10 minutes (the land
  check's cadence): `gh api repos/<repo>/git/ref/heads/<branch>`, then
  `gh api repos/<repo>/commits/<sha>/check-runs`, and the annotations of up to five failing check
  runs. It records the head, green or red, the failing checks, and the failing tests and files
  their output summary or failure annotations name (`test <name> ... FAILED`, nextest's
  `FAIL [..] <name>`, `--- FAIL: <name>`, the names under `failures:`, an annotation title that
  reads as a test name, an annotation's path). A failed, timed out, action required or startup
  failure conclusion is red; a cancelled or stale run is not counted. Jobs that share a check name
  are one check, failing all their tests. A head with any check still running (or with no check
  yet) keeps the last concluded state, whatever has already failed on it; a branch whose head or
  checks cannot be read counts as green, as before, and so does an answer with more check runs
  than one page holds (more than 100), which is never read in part. Reads of one repository never
  overlap: callers that find the state stale together share one read. Check and test names are
  kept as data: backticks and control characters dropped, cut to 120 characters. The state lives
  in `main-health.json` under the runs root, so a restart keeps it.
- **Until it is green (0.271.0).** Reading stopped with a repository's last live run, so a record
  left red then stayed red after `main` had recovered. An idle repository is now read, at the same
  10 minutes, until its record is green with nothing pending; the branch is the one the record
  names. An idle repository that is green with nothing pending is not read, and a `local/` one
  never is.
- **An old red record is no evidence (0.271.0).** One last read more than 30 minutes ago (three
  times the cadence; after a restart, say) puts no sentence in a prompt, moves nothing in the queue
  and starts no CI pause until `main` is read again. A run that reports `Blocked by main red:`
  while the record is that old is held on what a new read finds. Landing uses a read at most 10
  minutes old, and a merge past the failure reads `main` again. Age alone
  never lets a held run go: that takes a read of `main`, or the hold turned off.
- **Inherited red waits at landing.** When a pull request's CI is red and every failing check on
  its head is failing on `main`'s newest concluded head too (the same check name; where both sides
  name tests, the pull request's failing tests are among `main`'s), the land step waits with the
  verdict `main red: <checks>` instead of a land round. The wait is no land round: it never counts
  toward the cap and never sends the run to Jeremy. A failure `main` does not have is still the
  run's own and gets its land round as before. When `main` is green on those checks (a new head or
  a re-run), the held landing is due at once and gets its land round at that check, whatever the
  red wait would say.
- **A round may stop on it.** While `main` is red, every round that starts (Studio and cloud) is
  told so in one sentence: `` `main` is currently red on <checks/tests> since <time>; if your pull
  request's only CI failures are these, do not fix them in this branch: commit, push, end the report
  with the line `Blocked by main red: <checks>` naming those of these checks that fail on your pull
  request, and stop.`` (at most 8 checks and 5 tests each are named; the rest are counted). A
  report whose last line starts `Blocked by main red:` (on a round that reported; an earlier or
  quoted line does not count) makes the run wait: its next round
  (`auto: "main-green"`) is queued at once and held, `status` `queued`, `waiting_for`
  `main red <owner>/<repo>`, `main_red` `{checks, since}`. It is not Needs me and sends no alert,
  only one push: `<run> is waiting: main of <repo> is red on <checks>; it starts again by itself
  once main is green.` It holds no slot. It waits only on the named checks (or tests) that `main`
  is still red on, case ignored; a name `main` is no longer red on holds nothing, and a line that
  names nothing waits on every check `main` is red on. With the hold off the line is ordinary
  text and the report is pushed as usual. Once `main` is no longer red on those checks, the hold is
  cleared and the round waits by the run's own priority; it merges `origin/main`, pushes so CI
  reruns, and carries on.
- **The queue avoids known red.** While a repository's `main` is red and names failing tests, a
  queued run whose draft (`section.md`) or queued round text names a failing test (the whole name,
  or a last part of eight characters or more) or a failing test's file goes behind the other queued
  runs of the same priority, and one that names a failing test and the word fix, flake or root cause
  goes ahead of them. Priority order across levels, resumed rounds first, is unchanged.
- **Visible.** `devjob_list` has `main_health`: per repository, `branch`, `head`, `state` (`green`
  or `red`), `failing_checks`, `failing_tests`, `since`, `pending_head` and `checked_at`. A held
  run's brief has `waiting_for` `main red <repo>` and `main_red`.
- **`[devjob] main_red_hold`** (default `true`) turns it all off with `false`: no landing waits,
  no prompt sentence, no reordering, and a run already held goes at the next pass.

Never touched: a round already running (the hold applies at a round's end and at landing only),
priorities, pools, caps, and the land round budget and hand off.

### A known red main (0.270.0)

Three things still went wrong with a broken `main`. A head with any check running kept the last
known state, so with busy runners a broken `main` stayed listed as green. A pull request red only
on `main`'s own failure waited even with the fix open and nothing else wrong with it. And the fix's
CI queued behind the CI of pull requests that would fail on the same thing. Now (code:
`bridge/src/hostrun/knownred.rs`), **only on the repositories in `[devjob] main_red_repos`**
(default `jeremyandrews/trovato`, `jeremyandrews/trovato-site`, `jeremyandrews/ritrovo`; compared by
the full name, so `tag1consulting/tag1-trovato` is not one; `[]` is off). Every other repository
keeps the section above exactly. Each listed repository has its own failure, fix and pause.

- **Red at the first failed check.** One failed, finished check makes `main` red at the next read,
  whatever else is running; later failures are added as they come, and one from the head before
  stays until its check has finished on the new head (`pending_head` names the head still running).
  Green needs every check finished. A cancelled check is no failure.
- **Failing tests come from the logs too.** These repositories' check output says only `Process
  completed with exit code 1`, so job logs are read, each once while the bridge runs:
  `test <name> ... FAILED`, nextest's failing statuses, `--- FAIL: <name>`, and the `a::b` names in
  an `##[error]` line. Cargo's and nextest's tests are named with their binary. On `main` five jobs
  are read at each check, the rest at the next ones; a pull request with more than five failed jobs
  is not read, and waits.
- **The fix.** While `main` is red each read also looks for its fix: an open, non draft pull request
  against `main` from a branch of the same repository, with the label `main-fix`, or whose title or
  description names a failing test and a fix. A labelled one wins, then the oldest. It is forgotten
  when it is no longer open or `main` is green.
- **Merged past the known failure** (`main_red_merge`, default `true`). Before the `main red` wait,
  the bridge squash merges the pull request itself when all of this holds, and otherwise it waits as
  before:
  - `main` is red, its fix is open, and this is not the fix;
  - every check on its head has finished, and each failed one fails on `main` too. While `main`'s
    newest head still runs a check, what is known of that check stands; once it has finished there
    without failing, or is not listed there yet, it no longer counts;
  - for each failed check both sides name failing tests, and the pull request's are among `main`'s.
    Its logs must name every failure they report: an `##[error]` line, a build that does not
    compile, a failed step, or a count of failures that no test name explains means it waits. (A
    script that goes on after a named failure and then fails on something else without an
    `##[error]` line cannot be told apart.);
  - GitHub says it merges without a conflict, and it is not a draft;
  - the run is one that merges (who may is unchanged: never `local/`,
    Scolta or the deny list, and here never any Goose repository), and has no review or round
    queued or running. A run that stopped with `Blocked by main red:` has a round queued, so it
    still waits for `main`.

  `main`, the pull request and the fix (still labelled, or still naming the test) are read again
  just before, one merge at a time per
  repository, and `--match-head-commit` names the commit that was checked. The run's `landing` gets
  `past_main_red` (`checks`, `tests`, `fix`, `at`), and one push says what it was merged past.
- **The fix's CI goes first** (`main_red_ci_pause`, default `true`). When the fix has unfinished CI,
  one pause starts for that failure. It cancels the workflow runs of the other open pull requests
  that belong to the bridge's runs (the one a run recorded, or the one on the branch of a run at
  work that has recorded none), only where fewer than half of the jobs have started
  (skipped jobs aside); never on `main`, on the fix, on a pull request no run owns, or a workflow
  whose name, file or a job of it says deploy, release or publish. The cancelling stops when the
  pause is over. No land round starts meanwhile but the fix's own, which is what merges a finished
  fix and so ends the pause; agents at work go on. A queued land round says `waiting_for`
  `ci pause <repo>`. The pause and each workflow run are in `main-health.json` before the cancel is
  asked for.
- **It ends** when the fix merges or closes, when its CI has finished red, when `main` is green
  again, or after 90 minutes. Each cancelled workflow run whose head is still its pull request's is
  then run again, once. One GitHub refuses is tried at every pass, reported after an hour
  and then tried every minute; a new commit, or starting that CI by hand, settles it too. Until the
  rerun has finished the pull request reads as pending: no land round, one already queued included,
  nothing toward the cap, no alert. One push goes out when a pause
  starts and one when it ends.
- **Visible.** `main_health` of a listed repository gains `fix` (its URL) and `ci_pause` (`since`,
  `until`, `fix`, `held_runs`; `null` when there is none), and the round prompt's sentence names the
  fix and says the bridge may merge past the failure or may have cancelled the CI.

A read of GitHub that fails neither merges nor cancels. A pause found with its setting off, or its
repository off the list, is ended and its CI run again.

### Every round merges the base first (0.266.0)

Until 0.266.0 only land rounds merged the base branch, so a run that worked for a day met a day of
`main` in its land round. Now a run's branch takes the base in early (`src/hostrun/mergebase.rs`):

- **At the start of every round.** The text of every round after a run's first starts, once, with
  ``First run `git fetch origin` and merge `origin/<base>` into this branch: never rebase, never
  force push.`` That covers a reply, a review's hand off, the usage limit's and an interruption's
  resume, the round after Jeremy's merge, the normal round after a land round, the round a red
  `main` held, and a land round. Messages carried into the round follow the sentence. A cloud
  continuation's section starts with it too, says to commit the restored changes first, and is then
  the only place in the prompt that says it. A round that starts while `main` is red still gets
  that note after its text. `<base>` is the repository's default branch. A cloud agent has no
  GitHub credential: its prompt says that merging `origin/main` into its own branch is its to do,
  and to use the `origin/main` the clone has when the fetch is refused.
- **While a round runs.** Once `[devjob] merge_base_every_hours` (default 3; 0 turns this off) have
  passed since the round started, or since it was last told, and the base has commits the branch
  does not, the agent gets one message through its mailbox: commit, fetch, merge `origin/<base>`,
  resolve the conflicts, regenerate generated files rather than merge them by hand, run the tests
  the change touches, commit, and carry on, without pushing only for that. While `main` is red the
  message ends with the same note a round gets. The watcher looks every 10 minutes, and no second message
  goes while one waits to be read.
- **Whether the base moved.** The base's head is read from GitHub. On the Studio it is looked for in
  the worktree's history. On the cloud it is looked for in what the Job pushed, its checkpoint
  (`jesse/<slug>-wip`) and its branch; for a Job that has pushed neither, it moved when it has a
  commit from after the round started or was last told.
- **Who is not told.** Land rounds and `local/` repositories, and agents that take no message mid
  round (Codex on the Studio, Gemini), which merge when their next round starts.
- **One a cloud Job never read** leaves the run's ConfigMap before a continuation that would mount
  it is made: the continuation starts with the merge.
- **Visible.** Each message is in `devjob_status`'s `messages` with `merge_base: true`, `queued_at`
  and `delivered_at`, in the run's `runner.log`, and on the report's line `Told to merge
  `origin/<base>` while it ran: …`. One the cloud refused goes on no record and is tried again.

The cloud Job's own rebase onto `origin/main` before it pushes is unchanged, as are the land round's
budget, cap and sweep.

## Continuing a capped run

When the agent hits its `AGENT_TIMEOUT_SECONDS` wall, the entrypoint pushes its last checkpoint
to `jesse/<slug>-wip` (a commit whose subject is `checkpoint of jesse/<slug> at <UTC time> [skip
ci]`, exactly one parent) and fails the Job. `DevJobs::finalize`, in its `None` branch (before the
finished run's own report is written), reads that ref back from GitHub and decides whether to
continue it ([`cloud::continuation_decision`]), first match wins:

1. The run was cancelled: stop.
2. The pod was killed for memory: stop.
3. The run did not fail by hitting its time limit (a missing report, a test failure, an
   unexplained `BackoffLimitExceeded`): stop — only a capped run ever continues.
4. The agent's final message began `NEEDS YOU`: stop.
5. The checkpoint could not be read, none was found, or the one found does not look like the
   entrypoint's own: stop, naming why.
6. This link is already at `max_continuations` (the first run is link 0): stop.
7. The checkpoint's tree is the same as the one this run itself resumed from (no progress): stop.

Rules 5 to 7 stop a run whose report names a pull request with `needs_you` and a reply line
(`StopForReply`); every other stop is a plain one.
8. Otherwise, continue as the next link: **on the existing pull request** when the report names
   one, else as before.

**A capped run with its pull request open (0.254.0).** Until 0.254.0 a report that named a pull
request was rule 3 of its own, a stop ("the work is already on GitHub"), because a new Job with
no `REVIEW` refuses to start while `jesse/<slug>` exists on origin. The run ended `failed` and its
cloud slot stayed empty until someone replied (B419f and B419h, 2026-12-12: four hours). Now such
a link continues with the same kind of Job a reply to the run makes (`devjob_reply` queues a round
that `cloud::record_job` builds as the chain's next link on the same branch and pull request).
`plan_capped` builds it directly from the capped Job and `finalize` creates it through
`create_cloud_run`, as every continuation is created: its Job runs with `REVIEW=continue-hold` while the run's review is
not answered and `REVIEW=answer` otherwise (`cloud::pull_request_continuation_review`), so the
entrypoint checks out the pushed branch with its open pull request and restores the `-wip`
checkpoint on top of it. Its prompt is the continuation prompt (resume from the checkpoint, read
`JESSE_PROGRESS_FILE`) followed by the pull request's own paragraph: get CI green on its head,
answer the review, and leave the merge to the run, which merges only when it merges
(`cloud::pull_request_continuation_prompt`). The cap and the no progress check apply as to any
link; its run id is `<root>-c<n>` and the chain table, the "Cloud run continuing" push and the
record's continuation round are the same. Its report starts `Hit its N minute time limit with its
pull request <url> open; ... continues as <id> on the same branch and pull request`.

A capped chain on a pull request that does stop (rules 5 to 7, or a continuation that could not
be created) ends **`needs_you`**, not `failed`: its report starts `NEEDS YOU: Hit its N minute
time limit with its pull request <url> open and was not continued: <reason>; reply to continue it
on the same branch and pull request.`, it is in the Needs me list, and the push is `Run <id>
needs you` with that line. A plain `Continue where you left off.` is accepted for such a run (a
`needs_you` run that asked a question still refuses it). Only the report's lead lines, between its front matter and its title, are
read for that line, so the same text in the prompt, the agent's final message or the log counts
for nothing. A retried watcher pass reads the line back from the written report, so the record
still ends `needs_you`, with its pull request and its start review as on the first pass. The line
leads the report above an undelivered message or a review mark; only a disk eviction comes
first. kc1's Jobs are listed only for a link that continues, to reuse one a retried pass already
made. Any other failed cloud run
keeps its status.

A continuation is created (or, on a retried watcher pass, reused —
[`cloud::continuation_create_or_reuse`]) through the same `create_cloud_run` path a fresh start
uses, so it is created suspended and the slots, the worker life check and the daily cost cap all
apply unchanged, on a new worker once one is idle. Its run id is `<chain root>-c<link+1>` (`B248`
continuing once is `B248-c2`), but its pod's `RUN_ID` env — and so the pull request's title —
stays the chain's **root** run id, whichever link eventually opens it; `CONTINUATION` names the
new link. Its prompt is the finished Job's own `prompt.md`, with any earlier `### Continuation`
section stripped and a new one appended naming the link, the checkpoint and where to find
`JESSE_PROGRESS_FILE`. Chain bookkeeping (the root, this link's number, the previous link's run
id, and every earlier link's run id, report path, outcome, wall time and checkpoint sha) rides as
annotations on the continuation Job alone; a Job with none of them is link 0 of a chain rooted at
its own run id.

The capped link's own report starts with one line naming the checkpoint and the run it continues
as, or why it did not continue; each continuation's report has a `## Chain` section listing every
link in order. A capped run that continues pushes "Cloud run continuing" instead of "Failed".
Any other failed cloud run whose report does not already name a checkpoint still gets a line
pointing at `jesse/<slug>-wip`, when one is found, so a run's saved work is never invisible.

`max_continuations` (default 3, [`cloud::DEFAULT_MAX_CONTINUATIONS`]) caps a chain's length; `0`
turns continuations off outright. `CloudSettings::problems` refuses a value over 10. Raising the
cap does not raise `max_timeout_minutes` or `worker_life_minutes`: each link is its own fresh
worker, with its own deadline, from its own `kc-burst up`.

The Job's `JOB_DEADLINE_SECONDS` env now always equals its own `activeDeadlineSeconds`, so the
entrypoint's own wall-clock checks never disagree with the Job's real deadline (before this, the
entrypoint fell back to twice the agent timeout plus the merge waits, far more generous than the
cloud Job's actual deadline). `terminationGracePeriodSeconds` is 120s
([`cloud::CHECKPOINT_GRACE_SECS`]), not Kubernetes' default 30s, so the entrypoint's SIGTERM
checkpoint push and its report have time to complete between the deadline's SIGTERM and the
SIGKILL.

This half (the bridge's) is in `bridge/src/devjob/cloud.rs` and `bridge/src/devjob.rs`
(`continuation_decision`, `ChainInfo`, `build_cloud_job`, `DevJobs::finalize`,
`DevJobs::plan_continuation`, `plan_capped`). The entrypoint's half — restoring
a checkpoint onto a fresh clone, the SIGTERM checkpoint push, `JESSE_PROGRESS_FILE`, the
`stopped_at_limit` and `checkpoint:` report keys — lives in `jeremyandrews/k3s`, out of this
repository's reach.

## A killed pod retries once

The Job's `backoffLimit` is 1, with a `podFailurePolicy` that fails it at once (`FailJob`) on
any exit of the agent container other than 137 (out of memory) or 143 (SIGTERM: eviction or
drain) — the kc1 template's own contract
(`cloud/infrastructure/jesse-dev/job-template.yaml` in `jeremyandrews/k3s`). Only a pod killed
from outside gets the one retry: a run that fails on its own merit (a test failure, an
unhandled panic, anything else the agent itself ends with) fails the Job at once, exactly as
before. A pod lost with its node leaves no exit code, so the policy's rule does not match it
either, and it too counts against `backoffLimit` and is retried.

The retried pod resumes from the companion entrypoint's own checkpoint push
(`jesse/<slug>-wip`), the same push a capped run's continuation reads, but as the *same* run: no
new Job, no new run id, no `-c2` link. `JOB_UID` (the pod's own
`batch.kubernetes.io/controller-uid` label, set from the downward API) lets the retried pod
count `JOB_DEADLINE_SECONDS` from the Job's own start, not from its own later one.

The bridge reads a Job's pods by creation time and always reports from the newest, so a Job with
two pods — the one it killed, and the one that replaced it — is read, finished or failed, from
the second. A Job that still fails after its one retry is explained by both pods' own ends, not
just the newest's. A retried pod that itself goes on to hit the Job's own time limit is a capped
run exactly as if it had never retried (see "Continuing a capped run"): it may continue as
`<run_id>-c2`.

## Cloud pools (0.242.0)

The cloud may have any number of named **pools** on kc1. Each pool is its own namespace, its own
Kubernetes Secret (so its own Claude account), its own slots (`max_concurrent`), its own usage
limit hold and its own daily cost cap and ledger. `[devjob.cloud]` is the base table and pool
`main`; each `[devjob.cloud.pools.<name>]` is a partial table overlaid on it. With only
`[devjob.cloud]` the bridge has the one pool it always had: the same Job (a test compares it
with the Job built before pools existed), the same placement, the same ledger file and the same
pushes, refusals and log lines. The tools' JSON gains keys only: `pool` on each cloud run
(`cloud:main`), `cloud.pools` in `devjob_list` (one line), and `cloud.pool` and `rounds[].pool`
in new run records. The code is `bridge/src/devjob/cloud/pools.rs`.

**The tables.** A pool table takes every `[devjob.cloud]` key and one more, `secret` (default
`jesse-dev-agent-keys`), which `[devjob.cloud]` takes too. A key the pool does not set is the
base's, with two exceptions: `ledger`, which defaults to
`~/.jesse-bridge/devjob-cloud-ledger-<name>.json` so each cap counts only its pool's spend (pool
`main` keeps `devjob-cloud-ledger.json`, so its history carries over), and a pool table inside a
pool table, which is refused. A pool that omits `kubeconfig` uses the base's (the same cluster
and the same `jesse:devjob` ServiceAccount, which needs the same Role in the pool's namespace).
Pools are on whenever `[devjob.cloud]` is. The bridge refuses to boot when:

- a pool name is not a lowercase DNS label (`a-z`, `0-9` and `-`, at most 63), or is `main`;
- two pools share a namespace, or a Secret in one namespace (one account would be two pools);
- two pools share a ledger file;
- a pool has `max_concurrent = 0`, or any other problem `[devjob.cloud]` itself would be refused
  for, named under the pool's own table (`[devjob.cloud.pools.b] ...`);
- a pool sets a worker key differently from the base: `kc_burst`, `kc_burst_config`,
  `burst_size`, `burst_ttl_minutes`, `idle_minutes`, `worker_life_minutes`, `hourly_cost_eur`.
  The burst workers are shared by every pool (one kc-burst, one node pool, one Job per worker
  whatever its namespace), so they are sized, priced and timed once;
- a pool sets a key that applies to every run differently from the base: `merge_deny` and
  `max_timeout_minutes` (a start is told its merge decision and granted timeout before any pool
  takes it), `overflow_agents` and `credential_retry_minutes` (read for the whole cloud);
- `secret` is not a Kubernetes Secret name (a DNS subdomain: lowercase `a-z`, `0-9`, `-` and
  `.`, at most 253).
- `model` is empty or only spaces, or not a model id, in `[devjob.cloud]` or a pool table
  (named under its own table).

**Placement.** `host: "cloud"` means any pool. Each pass, a queued cloud run goes to a pool with
a free slot (its active and queued Jobs under its `max_concurrent`), not on a usage limit hold,
and under its cost cap (an idle worker is free for it, or a new one fits its own cap); with
several, the one with the most free slots, ties in config order (`main` first, then the pool
tables as written). With several pools, an idle worker counts for a pool only while its cap
still lets it resume a Job, so a pool past its cap never takes a run another pool could start.
With none it stays queued. A held pool still takes its own hold's probe,
after every pool that is not held. `host: "cloud:<pool>"` pins a run to one pool; a pool the
bridge does not have is refused with the list of the pools it has. The run record says which
pool its Job runs on (`cloud.pool`) and which pool each round ran on (`rounds[].pool`); a record
written before pools reads as pool `main`. Total cloud slots are the sum of the pools'.

**Holds and credentials are per pool.** A usage limit refusal holds the pool whose account
refused it, alone (`cloud.limit.pool`; absent is `main`): its push is `Cloud paused` for `main`,
as before, and `Cloud pool <name> paused` for another. A held, retried or answered run (a limit
hold's resume, a credential retry, a review's answer round, a reply) may go to any eligible pool,
because its state is its `-wip` branch, not the pool: another pool takes it at once, and the
pool that held it stays held until its own `resume_at`, then takes runs again (its next Job is
its probe). That hold is written on the run that left (`cloud.left_holds`), so a restart keeps
it. A run pinned to a held pool waits for that pool's limit (`waiting_for`), whatever the other
pools do. A credential that fails puts its agent out of overflow on that pool alone, for
`credential_retry_minutes`; the push names the pool, its namespace and its Secret when there are
several pools. A capped run's continuation (`-c2`) stays in its pool's namespace, as its Job
chain does.

**Workers and costs.** Pool `main`'s server runs the one watcher: it reports every pool's Jobs,
places runs, and plans the shared workers from every pool's pods and Jobs, so a worker another
pool's Job holds is never seen idle. If any pool's pods or Jobs cannot be listed (its namespace
missing, say) the whole pass waits and says why in the log, as `main`'s own failure always did:
a worker is never stopped or given away on a partial view. Each `up` is admitted against the cap
of the pool whose queued Job needs it (a pool whose cap refuses it gets none, and no other pool
buys one for it), each resume against its Job's pool (a resume a pool's cap refuses leaves the
idle worker to the pools after it), and each extension is charged to the pool whose Job holds
the worker. Steering a run whose pool the bridge no longer has is refused: its message is
written in no other pool's namespace.

**`devjob_list` and `devjob_status`.** Each cloud run carries `pool` (`cloud:b`), and
`devjob_list`'s `cloud.pools` has a line per pool: `pool`, `namespace`, `slots`, `running`,
`queued` (Jobs made and waiting for a worker), `pinned_waiting` (runs pinned to it, still in the
queue with no Job), `held`, and `resume_at` while held. `devjob_status` asked by a Job's name
names its pool too.

### A pool reserved for land rounds (0.262.0)

A round that finishes work on an open pull request (a land round, or a reply to such a run) is
queued like any other run, so with every slot busy it waits hours while the pull request meets a
new conflict on each pass. `land_rounds_only = true` in one pool table reserves that pool for
those rounds. It is a trial: the reserved slot sits empty when no round waits, and `devjob_list`
shows whether the faster rounds are worth that.

```toml
[devjob.cloud.pools.b]
# ... the pool's other keys ...
land_rounds_only = true
```

- **What it takes.** Only a later round of a run with an open pull request: an automatic land
  round (`auto: land`), a reply, a capped Job's continuation, or a limit hold's or credential's
  retry of one of those. The run has an open pull request when the land sweep watches one that
  has not merged or closed (`landing`), when it waits on one in `awaiting_merge` (`merge_wait`),
  or when the last cloud Job to end a round reported one (`cloud.pull_request`: each such Job's
  report replaces it, and one naming none clears it; recorded whether or not the key is on, so a
  run that reported before the key went on qualifies). GitHub is not asked: a pull request
  merged or closed by hand on a run the land sweep does not watch still counts as open until a
  later Job reports otherwise. Never a run's first Job, and never a round of a run with no open
  pull request.
- **Rounds still go anywhere.** A round may take a free slot of any other pool as before; the
  reserved pool only adds room. Each pass offers the reserved pools first (in config order), so a
  queued round takes the reserved slot when it is free, ahead of any new run of any priority
  waiting for the other pools. A new run passes the reserved pool over even when it is the only
  pool with a free slot.
- **Pinning.** `host: "cloud:<pool>"` naming a reserved pool is refused at start, naming the
  reason: a start is always a run's first Job. A run pinned there before the key went on, still
  queued and not a round as above, loses its pin (the log says so) and goes to any other pool.
- **Waiting.** A new run waits for the usage limit (`cloud limit`) once every pool it may use is
  held; a reserved pool does not count.
- **Continuations.** A capped Job's continuation is the same round going on as the next Job of
  its chain, in its own pool's namespace: it is never queued, so it stays on its pool whichever
  pool is reserved. A land round's Job is never continued (0.263.0): at its agent budget it hands
  its work to a normal round, which the reserved pool never takes ("A land round only lands").
- **Only a pool table.** `land_rounds_only` on `[devjob.cloud]` itself refuses to boot (pool
  `main` takes every new run), and a pool table never inherits it.
- **Absent or false changes nothing.** Placement, priority, caps, Jobs and `devjob_list` are
  what they were; a run record gains only `cloud.pull_request` when a Job reports one. Nothing
  running is ever stopped or preempted.

**The trial's numbers.** While any pool sets the key, each cloud Job a slot takes records its
kind on its round (`rounds[].kind`: `new` for a run's first Job, `round` for a round as above,
`reply` for any other later round, `continuation` for a capped Job's next Job) beside its
`pool`, `queued_at` and `started_at`. A round a hold, a failed credential or a struck image sent
back to the queue keeps each earlier Job (`rounds[].attempts`: pool, kind, queued, started,
ended), so every Job counts on the pool it ran on, and a retry's wait runs from when it was
queued again. A run the cloud refuses before its Job is made counts no Job. Each reserved pool's
ledger keeps when its key was first seen on (`land_rounds_since`; read once per bridge start,
and cleared when the key is seen off, so turning it on again starts a new trial). Every line of
`devjob_list`'s `cloud.pools` then has `trial`: `land_rounds_only`, `since` (a reserved pool's
own; any other pool's is the earliest reserved pool's), and two windows, `last_24h` (from
`since` while the trial is younger) and `since_on`, each with `jobs_started`, `rounds_started`,
`median_round_wait_secs` and `longest_round_wait_secs` (from a round's queuing to a slot taking
it), and on the reserved pool `idle_minutes`: the slot minutes no Job held in the window. Read
it as: a round's wait on the reserved pool should be minutes where it was hours, and
`idle_minutes` is what that costs. To end the trial, remove the key (or set it `false`) and
restart; the pool takes every run again and the `trial` lines go.

### Adding pool `b`

Pool `b`: namespace `jesse-dev-b`, its own Claude account in Secret `jesse-dev-agent-keys` in
that namespace, 2 slots, its own 4 EUR a day. In this order:

1. **The namespace.** Merge the `jeremyandrews/k3s` change that declares `jesse-dev-b` (the
   namespace, the `jesse:devjob` ServiceAccount's Role and RoleBinding there, its ResourceQuota,
   LimitRange and NetworkPolicy) and let Flux apply it.
2. **The Secret.** Mint the new account's token and seal it as
   `cloud/infrastructure/jesse-dev-b/jesse-dev-agent-keys.secret.sops.yaml` (the steps are in
   that repository's README), merge, and reconcile Flux on kc1.
3. **The table.** Add to the bridge TOML, beside `[devjob.cloud]`:

   ```toml
   [devjob.cloud.pools.b]
   namespace = "jesse-dev-b"
   secret = "jesse-dev-agent-keys"
   max_concurrent = 2
   daily_cost_cap_eur = 4.0
   ```

4. **Restart** the bridge. Its log says `devjob cloud pool b ON (namespace jesse-dev-b, ...)`,
   and `devjob_list` shows a `cloud:b` line.

The table never comes first: a pool whose namespace does not exist yet stops every cloud pass
(the bridge cannot tell an empty namespace from a missing one), until the namespace exists or
the table goes. A third pool is `jesse-dev-c`, the same way.

## The image channel (0.247.0)

Cloud Jobs run the newest dev-agent image that has passed a smoke check. Nobody edits the config
or restarts the bridge for a new image. The code is `bridge/src/devjob/cloud/channel.rs`.

**Where images come from.** `jeremyandrews/k3s` builds `ghcr.io/jeremyandrews/jesse-dev-agent`
on every push to `main` (`.github/workflows/dev-agent-image.yaml`), tagged `amd64-<k3s sha>`.
Every `image_poll_minutes` (default 10) the bridge asks GitHub (through `gh`) for the newest
successful run of that workflow on `main`, and the registry for its tag's digest.

**Smoke, then promote.** A build newer than `current` and not `bad` becomes the `candidate`: the
bridge makes one smoke Job on the first pool without a pin, the same template as a real run (its
pool's Secret, resources and services) with `RUN_MODE=smoke` and a 20 minute deadline. It takes a
slot and a worker like any Job, never merges and counts against no repository. The image prints a
`JESSE-SMOKE-REPORT` block (`status: pass|fail`, `failed_check`, `detail`); an image with no smoke
mode prints none, which is a fail, as is a block cut off before `JESSE-SMOKE-REPORT-END` or a
pass from a Job that then failed. A smoke whose log cannot be read gives no verdict: it is given
up, and the image is tried again at the next poll. A pass makes it `current` (the old one becomes `last_good`) and
pushes "Cloud runs now on dev-agent <short sha>". A fail marks it `bad` with the report's
`failed_check` and `detail`, pushes once, and starts a repair (below). Runs keep using `current`
throughout. A Job keeps its image for its whole life, and its continuations keep it too, unless it
was rolled back meanwhile: then they take `current`, as a new Job of an existing run does. An image
whose digest is `bad` is never chosen again, under any tag. `devjob_status` of a run lists each of
its Jobs' images (`job_images`).

**The first smoke.** With no state yet the bridge smoke tests the newest successful build before
any run uses it, and queued cloud runs say `waiting_for: image smoke` meanwhile (this wait only).
A fail tries the next older successful build, up to 5, then pushes one "Cloud image needs you" and
keeps the runs waiting. After that only a build newer than every `bad` one (a repair's) is smoke
tested, so the channel recovers by itself once a repair merges.

**Rollback.** After a promotion the bridge watches the first 6 real Jobs, or the first 24 hours,
on the new image. A Job strikes when it ends with `failure_kind` `runner` or `image`, with no
report, or with a pod that never started (an image its `agent` container could not pull, ended
after 5 minutes; a sidecar's pull failure is not the image's, or a crash before the runner's first
phase). "Before the agent phase" compares the first word of `phase_reached` whole against the
agent's and later phases (`agent`, `test`, `push`, `pr`, `review`, `ci`, `merge` and so on), so a
`prepare` phase is not `pr`. `credential`, `git`, `github`, `agent` and `task` never
strike. A struck Job is set aside unreported (outcome `image`) and its run goes back to the queue,
as a usage limit hold puts it back: the same round, not charged, its branch and checkpoint as they
were. Two strikes, or one whose `phase_reached` is before the agent phase, roll back: `current`
becomes `last_good`, the image goes to `bad` with the struck Jobs' report fields and last 100 log
lines, one push, and a repair. A rollback never goes to a `bad` image; with no good image left,
runs wait and one "needs you" push goes.

**Repair.** On a smoke fail or a rollback the bridge starts one Studio run on `image_source_repo`
through the usual start: priority high, merged on green, the default review, no strand item, and a
self contained prompt (the bad tag and its k3s commit, the evidence, the instruction to find the
root cause under `images/dev-agent/` with a regression test in its own test scripts, and the
delivery rules). The evidence is masked for credentials, each line is cut at 400 characters and the
whole at 32 KiB, and it sits in a fence its content cannot close, introduced as data to diagnose
rather than instructions. A repair that cannot start frees its slot and pushes once. Its merge builds a new image, which reaches runs only through a smoke. At most 2
repairs start in 24 hours across all images; past that, one "needs you" push names the `bad`
images.

**A pin.** `image_pin` (a digest reference) in `[devjob.cloud]` or a pool table freezes that pool
on exactly that image; the channel never changes it. `image_auto = false` stops the polling and the
smoke: pools without a pin stay on the channel's `current`. `image` is ignored since 0.247.0: it
still parses, and the bridge logs one warning at startup and shows it in `devjob_list`
(`cloud.warnings`).

**State.** `~/.jesse-bridge/devjob-image-channel.json`, written whole and atomically after every
change: `current`, `last_good`, `candidate`, `bad` (with reason and time), the watch, the repairs
and the last 20 transitions. A restart picks up where it was; a smoke Job still running is
judged when it ends, and one that never ends is given up after 3 hours (nothing is marked bad).

**What you see.** `devjob_list` has an `image` object on each line of `cloud.pools`: `in_use`,
`why` (`pin`, `current`, `last_good_after_rollback`, or `waiting for image smoke`), `current`,
`last_good`, `candidate` and `smoke`, the watch and its strikes, `bad` and `repairs` with their run
ids. `devjob_status` of a cloud Job carries the same as `image_channel`; a cloud run's status has
`image` (its newest Job's), and its Inbox report's front matter has `image:`.

## Failure modes

| What | What happens |
| --- | --- |
| `kc-burst up` refused (caps, fra1 out of the size, Tailscale) | The Jobs stay queued; `waiting_reason` names the error; the next `up` is tried after 5 minutes |
| Daily cost cap reached | No `up`, and no resume onto an idle worker; queued Jobs wait, with that reason and the EUR committed and reserved. A running Job's worker is still extended |
| Quota (2 pods) | Cannot bite: a Job is resumed only onto an idle ready worker, at most `max_concurrent` |
| Secret missing | The pod stops at `CreateContainerConfigError` (`secret "jesse-dev-agent-keys" not found`, or the pool's own `secret`), which `devjob_status` shows as its waiting reason; the Job fails at its deadline and is reported, or is cancelled sooner |
| kubeconfig missing or unreadable | The bridge refuses to boot with `[devjob.cloud] enabled` |
| Worker reaped mid run | The pod leaves no exit code, so it retries once (see "A killed pod retries once"); the retry is pinned to the same worker, so with that worker gone the Job is ended within minutes, `its worker <node> is gone`, with the end of the full log the bridge kept (see "A run that stops making progress") |
| Agent or test idle (no output, no checkpoint, idle CPU) for `agent_idle_minutes` | The entrypoint ends the run as `failed`, `idle 45 min: …`, with the process tree in the report |
| Out of memory | The pod is `OOMKilled`; it retries once; a Job still `OOMKilled` after its retry has a failure line saying `killed at the N Gi memory limit (OOMKilled)` before the Job's `BackoffLimitExceeded` |
| Rebase conflict, red CI, CI timeout | Pull request left open, not merged; the report's `merge:` line says why |

## Config

```toml
[devjob.cloud]
enabled = true
kubeconfig = "~/.kube/kc1-devjob.yaml"
# image_pin = "ghcr.io/jeremyandrews/jesse-dev-agent@sha256:<amd64 digest>"  # freeze; see "The image channel"
# image_repository = "ghcr.io/jeremyandrews/jesse-dev-agent"
# image_source_repo = "jeremyandrews/k3s"
# image_workflow = "dev-agent-image.yaml"
# image_poll_minutes = 10
# image_auto = true
# namespace = "jesse-dev"
# max_concurrent = 2
# kc_burst = "/usr/local/bin/kc-burst"
# burst_size = "g-4vcpu-16gb"
# burst_ttl_minutes = 240
# idle_minutes = 10
# agent_idle_minutes = 45    # the entrypoint's idle watchdog; 0 turns it off
# daily_cost_cap_eur = 5.0
# hourly_cost_eur = 0.0767
# job_memory_gi = 14          # the pod's memory limit; size it to burst_size
# job_memory_request_gi = 12  # at most job_memory_gi
# job_cpu = 4                 # the CPU limit; CARGO_BUILD_JOBS is the agent's share of it
# job_cpu_request = 3         # at most job_cpu
# services = true             # Postgres 16 + Redis 7 sidecars, their share out of the agent's;
                              # false is the single-container pod
# merge_deny = []            # added to the seed list, never replacing it
# ledger = "~/.jesse-bridge/devjob-cloud-ledger.json"
# max_timeout_minutes = 1275 # this host's timeout_minutes cap; see "How long a run may take"
# worker_life_minutes = 1440 # the burst system's own ceiling; raise that first to go higher, at most 1440
# kc_burst_config = "~/.config/kc-burst/config.toml"  # read once at boot for its live max_ttl
# max_continuations = 3      # a capped run's chain length (<run_id>-c2, -c3, …); 0 turns it off
# secret = "jesse-dev-agent-keys"  # the Secret, in namespace, the agent's credentials come from
# model = "opus"            # a Claude Job's MODEL when its run names no model of its own;
                            # a model id such as "claude-opus-5-5" works too. Never empty.

# Further pools (0.242.0), each overlaid on the table above; see "Cloud pools".
# [devjob.cloud.pools.b]
# namespace = "jesse-dev-b"
# secret = "jesse-dev-agent-keys"
# max_concurrent = 2
# daily_cost_cap_eur = 4.0
# land_rounds_only = false   # true: only rounds finishing work on an open pull request
                             # (0.262.0); a pool table's own key, see "A pool reserved for land rounds"
```

`[devjob.cloud]` needs `[devjob] enabled` (the server it is part of). A strand schedule entry (`kind = "devjob"`) still takes `devjob-host` `studio` or the cluster only: scheduling cloud runs is not part of this change.
