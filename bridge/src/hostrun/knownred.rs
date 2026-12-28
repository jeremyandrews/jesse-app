//! **THE KNOWN RED MAIN** (DJ87): on a few repositories a broken `main` is spotted at its first
//! failed check, finished pull requests are merged past it, and its fix gets the CI runners first.
//!
//! Root causes it answers. A head of `main` with any check still running kept the last known
//! state, so with busy runners a broken `main` stayed listed as green for as long as its slowest
//! check ran. A pull request red only on `main`'s own failures waited even with the fix open and
//! nothing else wrong with it. And the fix's CI queued behind the CI of pull requests that were
//! going to fail on the same thing.
//!
//! ONLY THE REPOSITORIES ON `[devjob] main_red_repos` ([`HostRuns::known_red_repo`]), matched by
//! their full name ([`DEFAULT_MAIN_RED_REPOS`]). Every other one keeps what [`super::mainhealth`]
//! did before. Each repository has its own record, so one's failure, fix or pause never touches
//! another.
//!
//! 1. **Red at the first failed check** ([`spot_early`]). Green still needs every check finished.
//! 2. **The fix is found** ([`find_fix`]): an open, non draft pull request of the same repository
//!    with the label [`FIX_LABEL`], or one that names a failing test and says it fixes it.
//! 3. **Merged past** ([`HostRuns::merge_past_known`]): a pull request whose every failed check
//!    names its failing tests, all of them failing on `main` in the same check, is squash merged by
//!    the bridge while the fix is open. `[devjob] main_red_merge`.
//! 4. **The fix's CI goes first** ([`HostRuns::drive_pause`]): once per failure, the CI of the
//!    runs' other pull requests that has barely started is cancelled, no land round starts, and
//!    when the fix merges, closes or ends red, or after [`PAUSE_MAX_MS`], each cancelled workflow
//!    run is run again, once. `[devjob] main_red_ci_pause`.
//!
//! NOTHING IS WRITTEN ON A GUESS: a read of GitHub that fails neither merges nor cancels, and the fix
//! is looked for again right before either. The pause
//! and each workflow run it holds are in `main-health.json` before the cancel is asked for.

use serde::{Deserialize, Serialize};

use super::land::{pull_of_repo, Landing};
use super::mainhealth::{names_fix, names_test, MainHealth};
use super::sys::{
    CiVerdict, CommitCi, FailingCheck, LogFailures, Mergeable, OpenPull, PullLanding, SquashMerge,
    WorkflowJobs, WorkflowRun, MAX_NAME_CHARS,
};
use super::*;

/// `[devjob] main_red_repos` when unset.
pub const DEFAULT_MAIN_RED_REPOS: [&str; 3] = [
    "jeremyandrews/trovato",
    "jeremyandrews/trovato-site",
    "jeremyandrews/ritrovo",
];
/// The label that names a pull request as the fix of a red `main`.
pub const FIX_LABEL: &str = "main-fix";
/// The longest a CI pause lasts.
pub const PAUSE_MAX_MS: u64 = 90 * 60 * 1000;
/// How long a rerun GitHub refuses is tried at every pass before it is reported. It is then tried
/// every [`PAUSE_POLL_MS`].
pub const RERUN_REPORT_MS: u64 = 60 * 60 * 1000;
/// How often the fix (during a pause) and a rerun under way are read.
pub const PAUSE_POLL_MS: u64 = 60 * 1000;
/// The most failing jobs of one commit whose logs are read, whatever checks they belong to. A pull
/// request with more is not merged past `main`'s failure.
pub const MAX_LOGS: usize = 5;
/// The job logs kept in memory, parsed: a finished job's log never changes.
const LOGS_KEPT: usize = 500;
/// `waiting_for` of a queued land round a CI pause holds: this, then the repository.
pub const WAITING_CI_PAUSE: &str = "ci pause";
/// The landing's verdict while a CI pause keeps its land round from starting.
pub const PAUSED_VERDICT: &str = "ci pause: main's fix goes first";

/// The open pull request that fixes a red `main`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixPull {
    pub number: u64,
    pub url: String,
    pub head: String,
    pub head_ref: String,
}

/// A CI pause under way.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiPause {
    /// When it began (RFC 3339).
    pub since: String,
    /// When it ends at the latest.
    pub until: String,
    /// The fix it lets through.
    pub fix: String,
    /// When the fix was last read for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
}

/// One workflow run a pause cancelled, until its rerun has finished.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldCi {
    /// The workflow run's id.
    pub id: u64,
    pub name: String,
    /// The pull request it ran for, and that pull request's head then.
    pub pull: String,
    pub head: String,
    /// The bridge's run that owns the pull request.
    pub run_id: String,
    /// The attempt that was cancelled: a higher one is the rerun.
    pub attempt: u64,
    /// GitHub took the cancel. `false` when it was never asked (a restart in between) or did not
    /// say so: then only a run that did end cancelled is run again.
    #[serde(default)]
    pub cancelled: bool,
    /// When its rerun was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rerun_at: Option<String>,
    /// Since when its rerun has been failing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_since: Option<String>,
    /// That it keeps failing has been pushed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
}

/// A merge past `main`'s known failure, kept in the run's landing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastMainRed {
    /// The checks that were red on the pull request and on `main`.
    pub checks: Vec<String>,
    /// The failing tests they named.
    pub tests: Vec<String>,
    /// The fix that was open.
    pub fix: String,
    pub at: String,
}

// ---- THE RULES -----------------------------------------------------------------------------------

/// `ci` of `main`'s head, red as soon as one finished check failed: with others still running, the
/// failures known so far, and those of the state before (`prev`) whose check has not finished on
/// this head yet. One with no failed check is as it was (a cancelled check is none,
/// [`super::sys::parse_check_runs`]).
pub fn spot_early(prev: Option<&MainHealth>, ci: CommitCi) -> CommitCi {
    if ci.verdict != CiVerdict::Pending || ci.failing.is_empty() {
        return ci;
    }
    let mut failing = ci.failing;
    for f in prev.filter(|p| p.red).iter().flat_map(|p| &p.failing) {
        if ci.unfinished.contains(&f.name) && !failing.iter().any(|x| x.name == f.name) {
            failing.push(f.clone());
        }
    }
    CommitCi {
        verdict: CiVerdict::Red,
        failing,
        unfinished: ci.unfinished,
    }
}

/// Whether two red states are one failure: they share a failing test when both name any, else a
/// failing check.
fn same_failure(a: &MainHealth, b: &MainHealth) -> bool {
    let (x, y) = (a.known_tests(), b.known_tests());
    if x.is_empty() || y.is_empty() {
        a.failing
            .iter()
            .any(|f| b.failing.iter().any(|g| g.name == f.name))
    } else {
        x.iter().any(|t| y.contains(t))
    }
}

impl MainHealth {
    /// Every failing test known for it, those only its logs name included.
    pub fn known_tests(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for t in self
            .failing
            .iter()
            .filter(|_| self.red)
            .flat_map(|f| f.named_tests())
        {
            if !out.contains(&t) {
                out.push(t);
            }
        }
        out
    }

    /// What a new read of a listed repository's `main` keeps of the record it replaces (`cur`),
    /// and which failure it is. `green` when every check of the head finished and none failed.
    pub(super) fn follow(&mut self, cur: Option<&MainHealth>, green: bool, now: &str) {
        if green {
            self.fix = None;
            self.failure = None;
            self.paused_failure = None;
            return;
        }
        let Some(cur) = cur else {
            if self.red {
                self.failure = Some(now.to_string());
            }
            return;
        };
        self.failure = cur.failure.clone();
        self.paused_failure = cur.paused_failure.clone();
        self.fix = cur.fix.clone();
        if !self.red {
            return;
        }
        if self.failure.is_none() || (cur.red && !same_failure(cur, self)) {
            self.failure = Some(now.to_string());
        } else if !cur.red {
            // Red again after a read that failed: the same failure, as old as it was.
            self.since = self.failure.clone();
        }
    }
}

/// THE FIX of the red `main` in `h` among the repository's open pull requests: not a draft, from a
/// branch of the same repository, against `main`, with the label [`FIX_LABEL`] or a title or
/// description that names a failing test and a fix. A labelled one wins, then the oldest.
pub fn find_fix(pulls: &[OpenPull], h: &MainHealth) -> Option<FixPull> {
    let tests = h.known_tests();
    let labelled = |p: &OpenPull| {
        p.labels
            .iter()
            .any(|l| l.trim().eq_ignore_ascii_case(FIX_LABEL))
    };
    pulls
        .iter()
        .filter(|p| {
            !p.draft
                && !p.cross_repository
                && p.base == h.branch
                && !p.head_sha.is_empty()
                && pull_of_repo(&p.url, &h.repo)
        })
        .filter(|p| {
            let text = format!("{}\n{}", p.title, p.body);
            labelled(p) || (tests.iter().any(|t| names_test(&text, t)) && names_fix(&text))
        })
        .min_by_key(|p| (!labelled(p), p.number))
        .map(|p| FixPull {
            number: p.number,
            url: p.url.clone(),
            head: p.head_sha.clone(),
            head_ref: p.head_ref.clone(),
        })
}

/// Whether `url` is pull request `other`, both of one repository.
fn same_pull(url: &str, other: &str) -> bool {
    pull_number(url).is_some() && pull_number(url) == pull_number(other)
}

/// What a pull request must be, its failing tests aside, to be merged past `main`'s failure; `Err`
/// says what it is not.
pub fn past_state(
    p: &PullLanding,
    url: &str,
    main: &MainHealth,
    fix: &FixPull,
) -> Result<(), String> {
    let no = |why: &str| Err(why.to_string());
    if !main.red {
        return no("main is not red");
    }
    if same_pull(url, &fix.url) {
        return no("it is the fix");
    }
    if p.state != PrState::Open {
        return no("it is not open");
    }
    if p.draft {
        return no("it is a draft");
    }
    if p.cross_repository || p.base != main.branch {
        return no("it is not a branch of this repository against main");
    }
    if p.mergeable != Mergeable::Mergeable {
        return no("GitHub does not say it merges without a conflict");
    }
    if p.unfinished || p.ci != CiVerdict::Red || p.failing_checks.is_empty() {
        return no("its checks have not all finished with a failure");
    }
    if p.head_sha.is_none() {
        return no("its head is unknown");
    }
    Ok(())
}

/// The checks and tests the pull request fails on (`p`, its check runs `ci`) when `main` fails on
/// every one of them too: each failed check is failing on `main`, both name their failing tests,
/// and the pull request's are among `main`'s. `Err` says which is not.
pub fn known_failures(
    p: &PullLanding,
    ci: &CommitCi,
    main: &MainHealth,
) -> Result<(Vec<String>, Vec<String>), String> {
    if ci.verdict != CiVerdict::Red || !ci.unfinished.is_empty() {
        return Err("its check runs have not all finished with a failure".into());
    }
    if let Some(c) = p
        .failing_checks
        .iter()
        .find(|c| !ci.failing.iter().any(|f| f.name == **c))
    {
        return Err(format!("{c} failed with no test named"));
    }
    let (mut checks, mut tests) = (Vec::new(), Vec::new());
    for f in &ci.failing {
        let Some(m) = main.failing.iter().find(|m| m.name == f.name) else {
            return Err(format!("{} does not fail on main", f.name));
        };
        let (mine, theirs) = (f.named_tests(), m.named_tests());
        if mine.is_empty() || theirs.is_empty() {
            return Err(format!("{} names no failing test on both sides", f.name));
        }
        for t in mine {
            // A name cut to the longest kept may be another test's too.
            if !theirs.contains(&t) || t.chars().count() >= MAX_NAME_CHARS {
                return Err(format!("{t} is not known to fail on main"));
            }
            if !tests.contains(&t) {
                tests.push(t);
            }
        }
        checks.push(f.name.clone());
    }
    Ok((checks, tests))
}

/// `main`'s record without the failures its newest head `ci` has got past: a check that has finished
/// there and did not fail. One still running there may yet fail, so what is known of it stands.
fn still_failing(main: &mut MainHealth, ci: &CommitCi) {
    main.failing
        .retain(|f| ci.unfinished.contains(&f.name) || ci.failing.iter().any(|g| g.name == f.name));
}

/// Whether the bridge itself never merges in `repo`, whatever a run may do: a Goose repository,
/// under any owner. On top of [`HostRuns::lands`] (`local/`, Scolta, the deny list).
pub fn never_merged_here(repo: &str) -> bool {
    repo.rsplit('/')
        .next()
        .is_some_and(|n| n.to_ascii_lowercase().contains("goose"))
}

/// `s` with every marker that makes GitHub skip CI taken out, in any case.
pub fn without_ci_skips(s: &str) -> String {
    const MARKS: [&str; 6] = [
        "[skip ci]",
        "[ci skip]",
        "[no ci]",
        "[skip actions]",
        "[actions skip]",
        "***no_ci***",
    ];
    let mut out = s
        .lines()
        .filter(|l| {
            let l: String = l.to_ascii_lowercase().split_whitespace().collect();
            l != "skip-checks:true"
        })
        .collect::<Vec<_>>()
        .join("\n");
    // Taking one out may join another together: until none is left.
    while let Some((at, m)) = MARKS
        .iter()
        .find_map(|m| out.to_ascii_lowercase().find(m).map(|at| (at, m)))
    {
        out.replace_range(at..at + m.len(), "");
    }
    out.trim().to_string()
}

/// Whether a workflow deploys or releases: its name, its file or one of its jobs says so.
fn deploys(w: &WorkflowRun, jobs: &WorkflowJobs) -> bool {
    let words = |s: &str| {
        s.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let file = w.path.rsplit('/').next().unwrap_or_default();
    [w.name.as_str(), file]
        .into_iter()
        .chain(jobs.names.iter().map(String::as_str))
        .flat_map(words)
        .any(|x| {
            ["deploy", "release", "publish"]
                .iter()
                .any(|k| x.starts_with(k))
        })
}

/// Whether open pull request `p` is run `r`'s: on its branch, and the one the run recorded. A run
/// that has recorded none yet owns its branch's only while it is at work: a branch name may be
/// used again once a run is over.
fn owns_pull(r: &RunRecord, p: &OpenPull) -> bool {
    let recorded = [
        r.landing.as_ref().map(|l| l.url.as_str()),
        r.merge_wait.as_ref().map(|w| w.url.as_str()),
    ];
    let mut recorded = recorded.into_iter().flatten().peekable();
    !r.branch.is_empty()
        && r.branch == p.head_ref
        && match recorded.peek() {
            Some(_) => recorded.any(|u| same_pull(u, &p.url)),
            None => !r.status.is_finished(),
        }
}

/// Why a pause for the fix read as `p` is over, if it is.
fn fix_over(p: &PullLanding) -> Option<&'static str> {
    match p.state {
        PrState::Merged => Some("the fix merged"),
        PrState::Closed => Some("the fix was closed"),
        PrState::Open if p.ci == CiVerdict::Red && !p.unfinished => Some("the fix's CI is red"),
        PrState::Open => None,
    }
}

/// Whether a pause may cancel workflow run `w` of pull request `p`: unfinished, started by that
/// pull request's own head, no deploy or release, and fewer than half of its jobs started.
pub fn may_cancel(w: &WorkflowRun, jobs: &WorkflowJobs, p: &OpenPull) -> bool {
    !w.completed
        && matches!(w.event.as_str(), "pull_request" | "push")
        && w.head_branch == p.head_ref
        && w.head_sha == p.head_sha
        && !deploys(w, jobs)
        && jobs.started * 2 < jobs.total
}

/// What the round prompt adds to [`MainHealth::sentence`] once the fix is known.
pub fn fix_sentence(fix: &str, merges: bool, pauses: bool) -> String {
    let mut s = format!(" Its fix is {fix}.");
    if merges {
        s.push_str(
            " The bridge may merge your pull request past this failure by itself while that fix \
             is open.",
        );
    }
    if pauses {
        s.push_str(
            " The bridge may have cancelled your pull request's CI to let the fix's run first: a \
             check cancelled that way is no failure, and the bridge runs it again by itself, so \
             do not push only to start it again.",
        );
    }
    s
}

/// The push for a merge past the known failure.
pub fn merged_past_line(url: &str, repo: &str, past: &PastMainRed) -> String {
    format!(
        "{url} is merged. It was red only on {}, failing {}, which main of {repo} fails too; the \
         fix is {}.",
        past.checks.join(", "),
        past.tests.join(", "),
        past.fix
    )
}

// ---- THE BRIDGE'S HALF ---------------------------------------------------------------------------

/// The settings, and what is not run state.
#[derive(Debug)]
pub(super) struct KnownRed {
    /// `[devjob] main_red_repos`.
    repos: Mutex<Vec<String>>,
    /// `[devjob] main_red_merge` and `main_red_ci_pause`.
    merge: std::sync::atomic::AtomicBool,
    pause: std::sync::atomic::AtomicBool,
    /// One lock per repository for its merges past a red `main`, and one for its pause.
    merging: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    pausing: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// The pause step in flight for each repository.
    steps: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    /// The read of `main` ([`MainHealth::checked_at`]) each repository's pause was last weighed on.
    weighed: Mutex<HashMap<String, String>>,
    /// What the logs of finished jobs say, by repository and job ([`LOGS_KEPT`]).
    logs: Mutex<HashMap<(String, u64), LogFailures>>,
    /// Time a test says has passed, in ms.
    #[cfg(test)]
    pub(super) skew: Arc<std::sync::atomic::AtomicU64>,
}

impl Default for KnownRed {
    fn default() -> Self {
        KnownRed {
            repos: Mutex::new(
                DEFAULT_MAIN_RED_REPOS
                    .iter()
                    .map(|r| r.to_string())
                    .collect(),
            ),
            merge: true.into(),
            pause: true.into(),
            merging: Mutex::default(),
            pausing: Mutex::default(),
            steps: Mutex::default(),
            weighed: Mutex::default(),
            logs: Mutex::default(),
            #[cfg(test)]
            skew: Arc::default(),
        }
    }
}

/// `repo`'s lock in `map`.
fn repo_lock(map: &Mutex<HashMap<String, Arc<Mutex<()>>>>, repo: &str) -> Arc<Mutex<()>> {
    lock(map).entry(repo.to_lowercase()).or_default().clone()
}

/// Whether `at` is unset or `every` ago or more.
fn poll_due(at: &Option<String>, now: u64, every: u64) -> bool {
    ms_opt(at).is_none_or(|t| now.saturating_sub(t) >= every)
}

/// The `waiting_for` of a queued land round of `repo` a CI pause holds.
pub fn waiting_ci_pause(repo: &str) -> String {
    format!("{WAITING_CI_PAUSE} {repo}")
}

fn log(repo: &str, what: &str) {
    eprintln!("jesse-bridge: hostrun MAIN {repo}: {what}");
}

impl HostRuns {
    /// `[devjob] main_red_repos`: the repositories all of this applies to, each a full
    /// `owner/name`. Empty, it applies to none.
    pub fn set_main_red_repos(&self, repos: Vec<String>) {
        *lock(&self.known_red.repos) = repos;
    }

    /// `[devjob] main_red_merge`.
    pub fn set_main_red_merge(&self, on: bool) {
        self.known_red
            .merge
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// `[devjob] main_red_ci_pause`.
    pub fn set_main_red_ci_pause(&self, on: bool) {
        self.known_red
            .pause
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether `repo` is on the list, by its full name (case aside, as GitHub's names are), with
    /// `main_red_hold` on. A `local/` repository never is.
    pub fn known_red_repo(&self, repo: &str) -> bool {
        self.main_red_hold_on()
            && !is_local_repo(repo)
            && lock(&self.known_red.repos)
                .iter()
                .any(|r| r.trim().eq_ignore_ascii_case(repo))
    }

    /// Whether the bridge may merge past `repo`'s red `main`.
    pub fn merges_past_red(&self, repo: &str) -> bool {
        self.known_red_repo(repo)
            && self
                .known_red
                .merge
                .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether the bridge may pause `repo`'s CI for the fix of its red `main`.
    pub fn pauses_ci(&self, repo: &str) -> bool {
        self.known_red_repo(repo)
            && self
                .known_red
                .pause
                .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The time, for how long a pause's sweep or another slow read of GitHub has taken.
    pub(super) fn sweep_clock(&self) -> u64 {
        #[cfg(test)]
        let skew = self
            .known_red
            .skew
            .load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(test))]
        let skew = 0;
        now_ms() + skew
    }

    /// What the log of finished job `id` says, asked of GitHub once.
    fn log_failures(&self, repo: &str, id: u64) -> Result<LogFailures, String> {
        let key = (repo.to_lowercase(), id);
        if let Some(l) = lock(&self.known_red.logs).get(&key) {
            return Ok(l.clone());
        }
        let l = self.forge.log_failures(repo, id)?;
        let mut kept = lock(&self.known_red.logs);
        if kept.len() >= LOGS_KEPT {
            kept.clear();
        }
        kept.insert(key, l.clone());
        Ok(l)
    }

    // ---- what `main`'s read adds ----

    /// The failing tests the logs of `main`'s failed checks name ([`FailingCheck::log_tests`]),
    /// the ones `prev` read from the same check runs kept. A log that cannot be read leaves its
    /// check unread, for the next read.
    pub(super) fn read_main_logs(
        &self,
        repo: &str,
        prev: Option<&MainHealth>,
        failing: &mut [FailingCheck],
    ) {
        let mut left = MAX_LOGS;
        for f in failing.iter_mut().filter(|f| f.log_tests.is_none()) {
            if f.runs.is_empty() {
                continue;
            }
            let before = prev
                .iter()
                .flat_map(|p| &p.failing)
                .find(|x| x.name == f.name && x.runs == f.runs && x.log_tests.is_some());
            if let Some(b) = before {
                f.log_tests = b.log_tests.clone();
                continue;
            }
            if f.runs.len() > left {
                continue;
            }
            left -= f.runs.len();
            let mut named = Vec::new();
            let read = f.runs.iter().try_for_each(|id| {
                named.extend(self.log_failures(repo, *id)?.tests);
                Ok::<_, String>(())
            });
            match read {
                Ok(()) => f.log_tests = Some(named),
                Err(e) => log(repo, &format!("could not read the log of {}: {e}", f.name)),
            }
        }
    }

    /// The fix of the red `main` in `h`, looked for among the open pull requests; one that cannot
    /// be read keeps the one known.
    pub(super) fn look_for_fix(&self, h: &mut MainHealth) {
        match self.forge.open_pulls(&h.repo) {
            Ok(pulls) => h.fix = find_fix(&pulls, h),
            Err(e) => log(&h.repo, &format!("could not look for its fix: {e}")),
        }
    }

    /// Change `repo`'s record, on disk first: when the write fails nothing has changed, and the
    /// caller does not go on to what it was about to write to GitHub.
    pub(super) fn change_health(
        &self,
        repo: &str,
        f: impl FnOnce(&mut MainHealth),
    ) -> Result<(), String> {
        let mut map = lock(&self.main_health);
        let mut next = map.clone();
        let h = next
            .get_mut(&repo.to_lowercase())
            .ok_or("its main was never read")?;
        f(h);
        let path = self.settings.root.join(super::mainhealth::MAIN_HEALTH_FILE);
        let bytes = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        write_atomic(&path, &bytes)
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
        *map = next;
        Ok(())
    }

    /// `repo`'s record whatever the settings: a pause saved before one was turned off is still
    /// ended, and what it held still run again.
    pub(super) fn health_record(&self, repo: &str) -> Option<MainHealth> {
        lock(&self.main_health).get(&repo.to_lowercase()).cloned()
    }

    /// The landings of `repo` that `which` picks are due a check now.
    pub(super) fn landings_due(&self, repo: &str, which: impl Fn(&Landing) -> bool) -> bool {
        let _gate = lock(&self.gate);
        let mut any = false;
        for (dir, r) in self.runs() {
            let hit = r.repo.eq_ignore_ascii_case(repo)
                && r.landing
                    .as_ref()
                    .is_some_and(|l| l.ended.is_none() && !l.due && which(l));
            if hit {
                any = true;
                let _ = update_run(&dir, |x| {
                    if let Some(l) = x.landing.as_mut() {
                        l.due = true;
                    }
                });
            }
        }
        any
    }

    // ---- the merge ----

    /// The failing tests of one failed check of a pull request, every one of them: from its logs
    /// when it has any, which must then name each failure they report.
    fn read_pull_tests(&self, repo: &str, f: &mut FailingCheck) -> Result<(), String> {
        let mut named = Vec::new();
        for id in &f.runs {
            let l = self.log_failures(repo, *id)?;
            if let Some(why) = l.unexplained {
                return Err(format!("{} also failed on: {why}", f.name));
            }
            if l.tests.is_empty() {
                return Err(format!("{} names no failing test", f.name));
            }
            named.extend(l.tests);
            named.extend(l.retried);
        }
        if !named.is_empty() {
            f.log_tests = Some(named);
        }
        Ok(())
    }

    /// Whether `rec` may be merged by the bridge now, read under the gate: still the run that was
    /// checked, allowed to merge, and with no review or round queued or running.
    fn may_merge_now(&self, rec: &RunRecord, url: &str) -> Result<(), String> {
        let _gate = lock(&self.gate);
        let runs = self.runs();
        let i = runs
            .iter()
            .position(|(_, r)| r.run_id == rec.run_id)
            .ok_or("the run is gone")?;
        let cur = &runs[i].1;
        if never_merged_here(&cur.repo) || !self.lands(cur) {
            return Err("the run may not merge there".into());
        }
        let busy = lock(&self.reviewing).contains(&cur.run_id)
            || runs.iter().any(|(_, r)| {
                r.repo.eq_ignore_ascii_case(&cur.repo)
                    && r.branch == cur.branch
                    && !r.status.is_finished()
                    && r.run_id != cur.run_id
            });
        if busy
            || cur.rounds.len() != rec.rounds.len()
            || cur.landing.as_ref().map(|l| l.url.as_str()) != Some(url)
            || !self.land_eligible(&runs, i)
        {
            return Err("the run has a review or a round to come, or is over".into());
        }
        Ok(())
    }

    /// MERGE PAST THE KNOWN FAILURE: squash merge `rec`'s pull request `url`, read as `p`, when
    /// it is red only on what a red `main` fails too and the fix of `main` is open. `Err` says why
    /// it was not merged; it then waits for `main` as before. One at a time per repository, and
    /// everything is read again just before the merge, so a merge just made is taken into account.
    /// Blocking: it asks GitHub.
    pub(super) fn merge_past_known(
        &self,
        rec: &RunRecord,
        url: &str,
        p: &PullLanding,
        now: u64,
    ) -> Result<PastMainRed, String> {
        let repo = rec.repo.as_str();
        if !self.merges_past_red(repo) {
            return Err("merging past a red main is off here".into());
        }
        let l = repo_lock(&self.known_red.merging, repo);
        let _one = lock(&l);
        self.may_merge_now(rec, url)?;
        // The record as the check saw it, first: most pull requests stop here, with no more reads.
        let state = |main: &MainHealth, p: &PullLanding| {
            let fix = main.fix.clone().ok_or("no fix of main is open")?;
            past_state(p, url, main, &fix)?;
            Ok::<_, String>(fix)
        };
        state(&self.main_health_of(repo).ok_or("main was never read")?, p)?;
        let mut main = self.reread_main(repo, &p.base, now);
        state(&main, p)?;
        if let Some(newest) = main.pending_head.clone() {
            still_failing(&mut main, &self.forge.commit_ci(repo, &newest)?);
        }
        let head = p.head_sha.clone().ok_or("its head is unknown")?;
        let mut ci = self.forge.commit_ci(repo, &head)?;
        // Told apart by name alone where that is enough, before any log is read.
        if let Some(f) = ci
            .failing
            .iter()
            .find(|f| !main.failing.iter().any(|m| m.name == f.name))
        {
            return Err(format!("{} does not fail on main", f.name));
        }
        let jobs: usize = ci.failing.iter().map(|f| f.runs.len()).sum();
        if jobs > MAX_LOGS {
            return Err(format!("{jobs} of its jobs failed, too many to read"));
        }
        for f in ci.failing.iter_mut() {
            self.read_pull_tests(repo, f)?;
        }
        let (checks, tests) = known_failures(p, &ci, &main)?;
        // Again, both, right before the merge.
        let again = self.forge.pull_landing(url)?;
        if again.head_sha.as_deref() != Some(head.as_str()) {
            return Err("its head moved while it was checked".into());
        }
        if again.head_ref.as_deref() != Some(rec.branch.as_str()) {
            return Err("its head is not the run's branch".into());
        }
        if let Some(c) = again.failing_checks.iter().find(|c| !checks.contains(c)) {
            return Err(format!("{c} failed since"));
        }
        // The fix is looked for again too: one that lost its label, or cannot be looked for, is none.
        main.fix = find_fix(&self.forge.open_pulls(repo)?, &main);
        let fix = state(&main, &again)?;
        let f = self.forge.pull_landing(&fix.url)?;
        if f.state != PrState::Open || f.draft || f.cross_repository || f.base != main.branch {
            return Err("the fix of main is no longer open".into());
        }
        if self.ci_held(repo, url, Some(&head)) {
            return Err("its CI is held by a pause".into());
        }
        let number = pull_number(url).ok_or("its number is unknown")?;
        let title = again.title.as_deref().map(without_ci_skips);
        let title = title
            .filter(|t| !t.is_empty())
            .ok_or("its title is unknown")?;
        self.may_merge_now(rec, url)?;
        self.forge.squash_merge(&SquashMerge {
            repo: repo.to_string(),
            number,
            head,
            subject: format!("{title} (#{number})"),
            body: without_ci_skips(again.body.as_deref().unwrap_or_default()),
        })?;
        Ok(PastMainRed {
            checks,
            tests,
            fix: fix.url,
            at: rfc(now),
        })
    }

    /// Record a merge past the known failure in the run's landing, and the push that says so.
    pub(super) fn note_merged_past(
        &self,
        rec: &RunRecord,
        url: &str,
        past: &PastMainRed,
        now: u64,
    ) -> Effect {
        let how = match self.forge.pull_landing(url) {
            Ok(PullLanding {
                merged_at: Some(at),
                merge_commit: Some(sha),
                ..
            }) => format!("merged {}", merged_facts(&at, &sha)),
            _ => "merged".to_string(),
        };
        let line = merged_past_line(url, &rec.repo, past);
        {
            let _gate = lock(&self.gate);
            let written = update_run(&self.settings.run_dir(&rec.run_id), |r| {
                if let Some(l) = r.landing.as_mut().filter(|l| l.url == url) {
                    l.due = false;
                    l.checked_at = Some(rfc(now));
                    l.verdict = Some("merged".into());
                    l.main_red = None;
                    l.past_main_red = Some(past.clone());
                    l.ended = Some(format!(
                        "{how}, past main's known failure on {}; its fix is {}",
                        past.checks.join(", "),
                        past.fix
                    ));
                }
            });
            if let Err(e) = written {
                eprintln!(
                    "jesse-bridge: hostrun {}: merged {url} but could not record it: {e}",
                    rec.run_id
                );
            }
        }
        eprintln!("jesse-bridge: hostrun {} LAND: {line}", rec.run_id);
        Effect::Push {
            title: format!("Run {} merged past main's known failure", rec.run_id),
            body: line,
            run_id: rec.run_id.clone(),
        }
    }

    // ---- the pause ----

    /// Whether a pause of `repo` keeps the land round of pull request `url` from starting. The
    /// fix's own land round is never held: it is what merges a finished fix, which ends the pause.
    pub fn land_paused(&self, repo: &str, url: &str) -> bool {
        self.pauses_ci(repo)
            && self
                .health_record(repo)
                .and_then(|h| h.pause)
                .is_some_and(|p| !same_pull(url, &p.fix))
    }

    /// Whether a pause cancelled CI on this head of `url` and its rerun has not finished: its
    /// checks then read as pending.
    pub fn ci_held(&self, repo: &str, url: &str, head: Option<&str>) -> bool {
        self.health_record(repo).is_some_and(|h| {
            h.held
                .iter()
                .any(|c| same_pull(url, &c.pull) && Some(c.head.as_str()) == head)
        })
    }

    /// Whether a pause cancelled CI of `url`, on any head, that has not finished again.
    fn waits_for_rerun(&self, repo: &str, url: &str) -> bool {
        self.health_record(repo)
            .is_some_and(|h| h.held.iter().any(|c| same_pull(url, &c.pull)))
    }

    /// A queued run whose land round has not started and that a pause holds, or whose CI a pause
    /// cancelled and that has not finished again: its `waiting_for` says so, and no longer does
    /// once that is over. Whether it is held. A round that
    /// carries on an agent's work is no start, and is never held.
    pub(super) fn mark_ci_pause_wait(&self, dir: &Path, r: &RunRecord) -> bool {
        let held = r
            .round()
            .is_some_and(|x| x.auto.as_deref() == Some(AUTO_LAND) && x.started_at.is_none())
            && r.landing.as_ref().is_some_and(|l| {
                self.land_paused(&r.repo, &l.url) || self.waits_for_rerun(&r.repo, &l.url)
            });
        let w = waiting_ci_pause(&r.repo);
        let says = r.waiting_for.as_deref() == Some(w.as_str());
        if held != says {
            let _ = update_run(dir, |x| {
                if x.status == RunStatus::Queued {
                    x.waiting_for = if held {
                        Some(w.clone())
                    } else {
                        x.on_cloud().then(|| WAITING_CLOUD.to_string())
                    };
                }
            });
        }
        held
    }

    /// THE PAUSE STEP of the watcher's pass: every repository with a pause, a workflow run it
    /// still holds, or a red `main` just read whose fix is known gets [`HostRuns::drive_pause`] on
    /// its own task.
    pub async fn start_pause_steps(self: &Arc<Self>, now: u64) {
        let map = lock(&self.main_health).clone();
        let mut steps = lock(&self.known_red.steps);
        steps.retain(|_, h| !h.is_finished());
        for (key, h) in map {
            if steps.contains_key(&key) {
                continue;
            }
            // Whether to start one is weighed once for each read of `main`.
            let weigh = h.red && h.fix.is_some() && self.pauses_ci(&h.repo) && {
                let mut w = lock(&self.known_red.weighed);
                w.insert(key.clone(), h.checked_at.clone()) != Some(h.checked_at.clone())
            };
            if !weigh && h.pause.is_none() && h.held.is_empty() {
                continue;
            }
            let this = self.clone();
            steps.insert(
                key,
                tokio::spawn(async move {
                    let t = this.clone();
                    let effects = tokio::task::spawn_blocking(move || t.drive_pause(&h.repo, now))
                        .await
                        .unwrap_or_default();
                    if !effects.is_empty() {
                        this.wake();
                        if let Some(c) = this.cloud_jobs.get() {
                            c.wake();
                        }
                    }
                    this.send_effects(effects).await;
                }),
            );
        }
    }

    /// Wait for every pause step in flight. For tests.
    #[cfg(test)]
    pub async fn pause_checks_settled(&self) {
        loop {
            let handles: Vec<_> = lock(&self.known_red.steps)
                .drain()
                .map(|(_, h)| h)
                .collect();
            if handles.is_empty() {
                return;
            }
            for h in handles {
                let _ = h.await;
            }
        }
    }

    /// One step of `repo`'s pause: end the one under way when it is over, run again what an ended
    /// one holds, and start one when the fix of a red `main` has CI to run. Answers the pushes.
    /// Blocking: it asks GitHub.
    pub fn drive_pause(&self, repo: &str, now: u64) -> Vec<Effect> {
        let l = repo_lock(&self.known_red.pausing, repo);
        let _one = lock(&l);
        let mut effects = Vec::new();
        effects.extend(self.end_pause(repo, now));
        if self.health_record(repo).is_some_and(|h| h.pause.is_none()) {
            effects.extend(self.rerun_held(repo, now));
            effects.extend(self.begin_pause(repo, now));
        }
        effects
    }

    /// A run of `repo` for a push about the repository: `first`, else the newest.
    fn run_for_push(&self, repo: &str, first: Option<&str>) -> String {
        first.map(str::to_string).unwrap_or_else(|| {
            self.runs()
                .iter()
                .rev()
                .find(|(_, r)| r.repo.eq_ignore_ascii_case(repo))
                .map(|(_, r)| r.run_id.clone())
                .unwrap_or_default()
        })
    }

    /// End the pause of `repo` when the fix merged or closed, its CI finished red, `main` is green
    /// again, the pause was turned off, or it has lasted [`PAUSE_MAX_MS`]. Its landings are then
    /// due a check.
    fn end_pause(&self, repo: &str, now: u64) -> Option<Effect> {
        let h = self.health_record(repo)?;
        let pause = h.pause.clone()?;
        let why = if !self.pauses_ci(repo) {
            Some("it was turned off")
        } else if ms_of(&pause.until).is_none_or(|t| now >= t) {
            Some("90 minutes have passed")
        } else if !h.red && h.failure.is_none() {
            Some("main is green again")
        } else if !poll_due(&pause.checked_at, now, PAUSE_POLL_MS) {
            None
        } else {
            let at = rfc(now);
            let _ = self.change_health(repo, |h| {
                if let Some(p) = h.pause.as_mut() {
                    p.checked_at = Some(at);
                }
            });
            match self.forge.pull_landing(&pause.fix) {
                Ok(p) => fix_over(&p),
                Err(e) => {
                    log(repo, &format!("could not read {}: {e}", pause.fix));
                    None
                }
            }
        }?;
        if let Err(e) = self.change_health(repo, |h| h.pause = None) {
            log(repo, &format!("could not end its CI pause: {e}"));
            return None;
        }
        self.landings_due(repo, |_| true);
        let body = format!(
            "The CI pause of {repo} is over: {why}. {} of its workflow runs start again. The fix \
             is {}.",
            h.held.len(),
            pause.fix
        );
        log(repo, &body);
        Some(Effect::Push {
            title: "CI pause over".into(),
            body,
            run_id: self.run_for_push(repo, h.held.first().map(|c| c.run_id.as_str())),
        })
    }

    /// Start `repo`'s pause for this failure, when its fix has unfinished CI and none was started
    /// for it yet: the pause is saved, then each workflow run a pause may cancel ([`may_cancel`])
    /// on the open pull requests of the bridge's runs is saved and its cancel asked for.
    fn begin_pause(&self, repo: &str, now: u64) -> Option<Effect> {
        if !self.pauses_ci(repo) {
            return None;
        }
        // A record from before a restart says nothing of now (DJ85): its next read weighs again.
        let h = self.main_health_of(repo).filter(|h| h.red_now(now))?;
        let failure = h.failure.clone()?;
        if h.fix.is_none() || h.pause.is_some() || h.paused_failure.as_ref() == Some(&failure) {
            return None;
        }
        // The fix as it is now, not as the last read of `main` found it.
        let read = self.forge.open_pulls(repo).and_then(|pulls| {
            let fix = find_fix(&pulls, &h);
            let now = fix.map(|f| Ok::<_, String>((self.forge.pull_landing(&f.url)?, f)));
            Ok((now.transpose()?, pulls))
        });
        let (f, fix, pulls) = match read {
            Ok((Some((f, fix)), pulls)) => (f, fix, pulls),
            Ok((None, _)) => return None,
            Err(e) => {
                log(repo, &format!("no CI pause, GitHub cannot be read: {e}"));
                return None;
            }
        };
        if f.state != PrState::Open || f.draft || !f.unfinished {
            return None;
        }
        let runs: Vec<RunRecord> = self
            .runs()
            .into_iter()
            .map(|(_, r)| r)
            .filter(|r| r.repo.eq_ignore_ascii_case(repo))
            .collect();
        let pause = CiPause {
            since: rfc(now),
            until: rfc(now + PAUSE_MAX_MS),
            fix: fix.url.clone(),
            checked_at: Some(rfc(now)),
        };
        if let Err(e) = self.change_health(repo, |h| {
            h.pause = Some(pause.clone());
            h.paused_failure = Some(failure);
        }) {
            log(repo, &format!("no CI pause, it cannot be saved: {e}"));
            return None;
        }
        let never = [
            Some(fix.head.clone()),
            f.head_sha.clone(),
            h.head.clone(),
            h.pending_head.clone(),
        ];
        let mut held: Vec<HeldCi> = Vec::new();
        let start = self.sweep_clock();
        let mut fix_read = now;
        // Whether the pause is over before the sweep is: its time is up, or its fix, read again
        // every so often, needs it no more or cannot be read.
        let mut over = || {
            let at = now + self.sweep_clock().saturating_sub(start);
            if at >= now + PAUSE_MAX_MS || !self.pauses_ci(repo) {
                return true;
            }
            if at.saturating_sub(fix_read) < PAUSE_POLL_MS {
                return false;
            }
            fix_read = at;
            self.forge
                .pull_landing(&fix.url)
                .map_or(true, |p| fix_over(&p).is_some())
        };
        'sweep: for p in &pulls {
            let Some(run_id) = runs
                .iter()
                .rev()
                .find(|r| owns_pull(r, p))
                .map(|r| &r.run_id)
            else {
                continue;
            };
            if p.number == fix.number
                || p.head_ref == fix.head_ref
                || p.cross_repository
                || p.head_ref == h.branch
                || p.head_sha.is_empty()
                || never.iter().flatten().any(|s| *s == p.head_sha)
            {
                continue;
            }
            if over() {
                break;
            }
            let its = self.forge.workflow_runs(repo, &p.head_sha);
            for w in its.unwrap_or_else(|e| {
                log(repo, &format!("{} keeps its CI: {e}", p.url));
                Vec::new()
            }) {
                if w.completed {
                    continue;
                }
                match self.forge.workflow_jobs(repo, w.id) {
                    Ok(jobs) if may_cancel(&w, &jobs, p) => {}
                    Ok(_) => continue,
                    Err(e) => {
                        log(repo, &format!("{} of {} goes on: {e}", w.name, p.url));
                        continue;
                    }
                }
                if over() {
                    break 'sweep;
                }
                let c = HeldCi {
                    id: w.id,
                    name: w.name.clone(),
                    pull: p.url.clone(),
                    head: p.head_sha.clone(),
                    run_id: run_id.clone(),
                    attempt: w.attempt,
                    ..HeldCi::default()
                };
                // Saved before it is asked for: a restart in between cannot lose it.
                if let Err(e) = self.change_health(repo, |h| {
                    h.held.retain(|x| x.id != c.id);
                    h.held.push(c.clone());
                }) {
                    log(repo, &format!("{} of {} goes on: {e}", w.name, p.url));
                    continue;
                }
                match self.forge.cancel_workflow_run(repo, w.id) {
                    Ok(()) => self.change_held(repo, c.id, |x| x.cancelled = true),
                    Err(e) => log(
                        repo,
                        &format!("GitHub did not cancel {} of {}: {e}", w.name, p.url),
                    ),
                }
                held.push(c);
            }
        }
        let mut prs: Vec<&str> = held.iter().map(|c| c.pull.as_str()).collect();
        prs.dedup();
        let body = format!(
            "main of {repo} is red on {}. The CI of its fix {} goes first: {} workflow runs of {} \
             pull requests are held, and no land round starts, until the fix merges or closes or \
             its CI ends red, at the latest {}.",
            h.failing_checks().join(", "),
            fix.url,
            held.len(),
            prs.len(),
            pause.until
        );
        log(repo, &body);
        Some(Effect::Push {
            title: "CI pause for main's fix".into(),
            body,
            run_id: self.run_for_push(repo, held.first().map(|c| c.run_id.as_str())),
        })
    }

    /// Change one held workflow run's record.
    fn change_held(&self, repo: &str, id: u64, f: impl FnOnce(&mut HeldCi)) {
        let done = self.change_health(repo, |h| {
            if let Some(c) = h.held.iter_mut().find(|c| c.id == id) {
                f(c);
            }
        });
        if let Err(e) = done {
            log(repo, &format!("workflow run {id}: {e}"));
        }
    }

    /// Run again what an ended pause of `repo` cancelled ([`HostRuns::rerun_one`]), and let go of
    /// what is done with: its pull request is then due a land check.
    fn rerun_held(&self, repo: &str, now: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut done: Vec<HeldCi> = Vec::new();
        for c in self.health_record(repo).map(|h| h.held).unwrap_or_default() {
            match self.rerun_one(repo, &c, now) {
                Ok(true) => done.push(c),
                Ok(false) => {}
                Err(e) => {
                    let since = ms_opt(&c.refused_since).unwrap_or(now);
                    let late = now.saturating_sub(since) >= RERUN_REPORT_MS;
                    log(repo, &format!("{} of {} not rerun: {e}", c.name, c.pull));
                    if late && !c.reported {
                        effects.push(Effect::Push {
                            title: "CI not started again".into(),
                            body: format!(
                                "{} of {} was cancelled for the fix of main, and for an hour \
                                 GitHub has not let it start again: {e}. The bridge keeps trying, \
                                 and the pull request waits. Starting that CI by hand or pushing \
                                 a commit lets it go on.",
                                c.name, c.pull
                            ),
                            run_id: c.run_id.clone(),
                        });
                    }
                    self.change_held(repo, c.id, |x| {
                        x.refused_since = Some(rfc(since));
                        x.checked_at = Some(rfc(now));
                        x.reported |= late;
                    });
                }
            }
        }
        if done.is_empty() {
            return effects;
        }
        match self.change_health(repo, |h| {
            h.held.retain(|x| !done.iter().any(|c| c.id == x.id))
        }) {
            Ok(()) => {
                self.landings_due(repo, |l| done.iter().any(|c| same_pull(&l.url, &c.pull)));
                // A land round already queued may start now.
                self.wake();
                if let Some(c) = self.cloud_jobs.get() {
                    c.wake();
                }
            }
            Err(e) => log(repo, &format!("could not let go of its workflow runs: {e}")),
        }
        effects
    }

    /// One held workflow run, its pause over: run it again, once, when its pull request is still
    /// open on the head it ran for and it did end cancelled. `Ok(true)` when nothing is left to
    /// do for it; `Err` when GitHub could not be read or refused the rerun.
    fn rerun_one(&self, repo: &str, c: &HeldCi, now: u64) -> Result<bool, String> {
        if (c.rerun_at.is_some() || c.reported) && !poll_due(&c.checked_at, now, PAUSE_POLL_MS) {
            return Ok(false);
        }
        let p = self.forge.pull_landing(&c.pull)?;
        if p.state != PrState::Open || p.head_sha.as_deref() != Some(c.head.as_str()) {
            return Ok(true);
        }
        let w = self.forge.workflow_run(repo, c.id)?;
        let at = rfc(now);
        if w.attempt > c.attempt || c.rerun_at.is_some() {
            // Asked for: over once the new attempt has finished, however long it takes.
            let began = w.attempt > c.attempt;
            let over = began && w.completed;
            let asked = ms_opt(&c.rerun_at).unwrap_or(now);
            if !began && now.saturating_sub(asked) >= RERUN_REPORT_MS {
                return Err("it took the rerun but has not started it".into());
            }
            if !over {
                self.change_held(repo, c.id, |x| {
                    x.rerun_at.get_or_insert(at.clone());
                    x.checked_at = Some(at);
                    x.refused_since = None;
                    x.reported = false;
                });
            }
            return Ok(over);
        }
        if !w.completed {
            // Its cancel is still under way, or was never taken and it runs on.
            return Ok(false);
        }
        let cut = w.conclusion == "cancelled" || (c.cancelled && w.conclusion == "failure");
        if !cut {
            return Ok(true);
        }
        self.forge.rerun_workflow_run(repo, c.id)?;
        log(repo, &format!("{} of {} runs again", c.name, c.pull));
        self.change_held(repo, c.id, |x| {
            x.rerun_at = Some(at.clone());
            x.checked_at = Some(at);
            x.refused_since = None;
            x.reported = false;
        });
        Ok(false)
    }

    /// The fields `main_health` gains for a listed repository: its fix's URL, and the pause.
    pub(super) fn known_red_json(&self, h: &MainHealth, v: &mut Value) {
        if !self.known_red_repo(&h.repo) {
            return;
        }
        v["failing_tests"] = json!(h.known_tests());
        v["fix"] = json!(h.fix.as_ref().map(|f| &f.url));
        v["ci_pause"] = json!(h.pause.as_ref().map(|p| json!({
            "since": p.since,
            "until": p.until,
            "fix": p.fix,
            "held_runs": h.held.len(),
        })));
    }
}
