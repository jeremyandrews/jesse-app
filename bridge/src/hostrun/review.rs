//! **A SECOND MODEL READS A STUDIO RUN'S WORK** (`hostrun::review`): the pure half of the cross
//! model review loop. The state machine lives on [`super::HostRuns`]; this module holds what it
//! says and what it checks, so every word is a constant a test pins byte for byte.
//!
//! ---- THE LOOP -------------------------------------------------------------------------
//!
//! A run whose reviewers resolve to at least one [`crate::ModelRegistry`] id is a REVIEWED run:
//! `none` is no review, an explicit id or list (the start's `reviewer`, else the draft's
//! `devjob-reviewer:`) is used exactly, and otherwise `[hostrun] default_reviewers` applies
//! ([`DEFAULT_REVIEWERS`]). Several reviewers make one CYCLE: they run at once, each writes its
//! own note, and the session gets one hand off with every finding, ids tagged (`A.F1`), and
//! answers it in one round. Every round before the hand off is served
//! [`REVIEWED_RUN_SENTENCE`] (or [`REVIEWED_RUN_SENTENCE_LOCAL`]) once: CI green, draft pull
//! request, no merge until the review round, which says whether to merge ([`handoff_finish`]).
//! The review starts at the end of the first round that left work, whether it ended reported,
//! needs you or awaiting merge. A reported or awaiting merge round posts nothing and tells nobody;
//! a needs you round is reported at once and its review runs in the background, and a reply
//! before the hand off waits for the findings ([`REPLY_HELD_TEXT`]) and goes first in their
//! round. The run goes `reviewing`, the reviewer reads the diff from the merge base with the
//! default branch to the head, read only, in its own detached worktree, and answers JSON
//! ([`parse_review`]). The bridge renders the findings into an Inbox note ([`render_note`]) and
//! hands them to the run's own session as the next round
//! ([`handoff_reply`]): verify each one, fix what holds, say nothing about any of it outside the
//! report. That answering round is the one Jeremy is told about.
//!
//! ---- EVERY CHANGE IS REVIEWED (DJ48) ----------------------------------------------------
//!
//! A start that leaves a run on a repository with pull requests unreviewed is refused. A start
//! review that fails, or hangs past [`REVIEW_HANG_SECS`] ([`HANG_ERROR`]), is retried once by a
//! fallback; if that fails too, or none can, nothing is handed off and nothing merges: the run
//! asks Jeremy with [`blocked_line`], and his reply runs the review again. [`UNREVIEWED_PREFIX`]
//! is only for runs recorded before this.
//!
//! ---- WHEN A DEFAULT REVIEWER IS DOWN ----------------------------------------------------
//!
//! A reviewer that came from `default_reviewers` and is unknown or unhealthy, when the run
//! starts or when its review is about to run, is replaced by the first of
//! `[hostrun] fallback_reviewers` ([`DEFAULT_FALLBACK_REVIEWERS`]) that is healthy and not
//! already on the run: each down default its own, never a duplicate, never more than
//! [`MAX_REVIEWERS`]. A reviewer the start or the draft named is never replaced. The
//! substitution is recorded ([`Substitution`]) and the final report's first line says
//! [`FALLBACK_PREFIX`]; a default with no healthy fallback stays the run's reviewer, so its
//! review fails and the run asks Jeremy, naming every reviewer tried. Selection only: a fallback runs at the same read only
//! posture any reviewer does, and in the same one cycle.
//!
//! ---- WHAT THE REVIEWER CAN DO ------------------------------------------------------------
//!
//! Nothing but read. [`review_capability`] names its posture per harness: `read` on Claude Code
//! (`Read`, `Grep` and `Glob` scoped to the reviewer's worktree, no shell, no web) and on Codex
//! (the OS read-only sandbox, network off, web search off), `basic` on the direct harness (no
//! tools at all: the diff in the prompt is everything it sees, because its read tools are rooted
//! at the vault, not at a worktree, and its `fetch_url` is a network tool). It loads no MCP
//! server, so no devjob, gh, git or network tool reaches it on any harness. Each of those three
//! postures is a row the containment battery already records and passes.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{Capability, ANTIGRAVITY_ID, CLAUDE_CODE_ID, CODEX_ID, DIRECT_ID};

// ---- CONSTANTS -----------------------------------------------------------------------------

/// The longest `focus` (and `review_focus`) a review takes, in bytes.
pub const MAX_FOCUS_BYTES: usize = 4 * 1024;
/// The most diff a reviewer is handed, in bytes; past this it is cut at a line and says so.
pub const MAX_DIFF_BYTES: usize = 192 * 1024;
/// `[hostrun] review_timeout_minutes` when unset.
pub const DEFAULT_REVIEW_TIMEOUT_MINUTES: u64 = 30;
/// The longest previous answer a retry quotes back, in bytes.
pub const MAX_RETRY_ECHO_BYTES: usize = 8 * 1024;
/// [`super::Round::auto`] of the round a review hands off.
pub const AUTO_REVIEW: &str = "review";
/// [`Review::origin`] of a reviewed run's own review.
pub const ORIGIN_START: &str = "start";
/// [`Review::origin`] of a review asked for after the fact (`devjob_review`).
pub const ORIGIN_REQUEST: &str = "request";
/// The first line of the final report of a run that went unreviewed before DJ48: one whose
/// default reviewers were all down when it started, or whose review could not run and was
/// handed off anyway. Neither happens to a run started since ([`BLOCKED_TEXT`] asks Jeremy
/// instead); a record from before keeps its line ([`ensure_unreviewed`]).
pub const UNREVIEWED_PREFIX: &str = "UNREVIEWED:";
/// The first line of the final report of a run some of whose reviewers could not run.
pub const PARTLY_REVIEWED_PREFIX: &str = "PARTLY REVIEWED:";
/// The most reviewers one run (or one after the fact review) takes.
pub const MAX_REVIEWERS: usize = 3;
/// The reviewer word that switches the review off: `reviewer: "none"`, `["none"]`, or
/// `devjob-reviewer: none`.
pub const NO_REVIEWER: &str = "none";
/// `[hostrun] default_reviewers` when unset: every Studio run that names no reviewer (and does
/// not say `none`) is reviewed by these.
pub const DEFAULT_REVIEWERS: [&str; 1] = ["codex-write"];
/// [`super::RunRecord::reviewers_source`]: the start or the draft named the reviewers.
pub const SOURCE_EXPLICIT: &str = "explicit";
/// [`super::RunRecord::reviewers_source`]: nothing named any, so `default_reviewers` applied.
pub const SOURCE_DEFAULT: &str = "default";
/// `[hostrun] fallback_reviewers` when unset: who stands in for a default reviewer that is down.
/// `kimi` reviews through Claude Code against Fireworks with its own key and its own probe, so a
/// Codex outage does not reach it.
pub const DEFAULT_FALLBACK_REVIEWERS: [&str; 1] = ["kimi"];
/// [`super::RunRecord::reviewers_source`]: nothing named any, `default_reviewers` applied, and at
/// least one of them was replaced by a fallback.
pub const SOURCE_FALLBACK: &str = "fallback";
/// The first line of the final report of a run one of whose default reviewers was replaced.
pub const FALLBACK_PREFIX: &str = "REVIEWED BY FALLBACK:";
/// [`super::RunRecord::reviewers_source`]: the start or the draft said `none`.
pub const SOURCE_NONE: &str = "none";
/// The line a leak check puts at the top of the answering round's Inbox report.
pub const REVIEW_LEAK_PREFIX: &str = "REVIEW LEAK:";
/// The words the leak check looks for besides the reviewer and the finding ids, lowercase.
pub const LEAK_WORDS: [&str; 3] = ["reviewer", "code review", "review finding"];

/// What a reviewed run's served prompt says after its generated paragraph, exactly, and what
/// every Studio round of it says until its review is answered (the HOLD): CI green, the pull
/// request held as a draft until the review round, which says whether to merge
/// ([`handoff_finish`]).
pub const REVIEWED_RUN_SENTENCE: &str = "Get CI green on the head commit of any pull request \
you open, and hold it as a draft until the review round: do not merge it and do not mark it \
ready yet. That round follows this one and will say whether to merge. Then write your report as \
usual.";

/// The hold sentences runs created before 0.244.0 were served, exactly: a fresh session of
/// such a run leaves them out as it does [`REVIEWED_RUN_SENTENCE`]
/// ([`super::author::fresh_round_text`]).
pub const LEGACY_HOLDS: [&str; 2] = [
    "Get CI green on the head commit of any pull request you open, and leave it open as a \
     draft: do not merge it and do not mark it ready, whatever the paragraph above says. Then \
     write your report as usual: a further round will follow before you finish.",
    "Commit on your branch and do not merge it into main yet, whatever the paragraph above \
     says, and write your report as usual: a further round will follow before you finish.",
];

/// How long one review attempt may run before the bridge ends it: a catcher for a reviewer that
/// hung, not a size for a slow review. A review still running at this age is failed with
/// [`HANG_ERROR`] and goes on as any failed review does (one retry, then Jeremy is asked).
pub const REVIEW_HANG_SECS: u64 = 30 * 60;

/// The error a review the hang catcher ended carries, exactly.
pub const HANG_ERROR: &str = "no review after 30 minutes (hang catcher)";

/// The first line of the report of a run whose start review could not run, its one retry
/// included, exactly: `{reason}` names each reviewer tried and why it failed, on one line.
pub const BLOCKED_TEXT: &str = "NEEDS YOU: the review of this run could not run ({reason}). \
Nothing was merged. Reply to run the review again.";

/// [`BLOCKED_TEXT`] with its reason.
pub fn blocked_line(reason: &str) -> String {
    BLOCKED_TEXT.replace("{reason}", &flat(reason))
}

/// What Jeremy is told when his reply reaches a run whose start review has not landed, exactly:
/// it is held, never run alone.
pub const REPLY_HELD_TEXT: &str = "The run's review has not landed yet, so your reply is held \
and sent with its findings, in one round, as soon as it lands.";

/// The log line of a review the hang catcher ended, exactly.
pub fn timed_out_line(run_id: &str, n: u32) -> String {
    format!(
        "jesse-bridge: hostrun {run_id} REVIEW {n} TIMED OUT after {} minutes",
        REVIEW_HANG_SECS / 60
    )
}

/// The marker the standing review and merge paragraph opens with: a prompt that already holds
/// it gets neither the paragraph nor a host line again.
pub const WORKFLOW_MARKER: &str = "**Review and merge (standing).**";

/// The standing review and merge paragraph the bridge appends to every run of a repository in
/// `[devjob] workflow_repos` that merges itself, exactly.
pub const WORKFLOW_PARAGRAPH: &str = "**Review and merge (standing).** Your first round ends with \
CI green on the head commit and the pull request open and unmerged. An automatic review then \
comes back into this same run: give every finding a verdict, fixed, or not fixed with a one-line \
reason in the report. Then get CI green on the new head, and the pull request is merged. Merge \
`origin/main` into the branch once, just before the final CI run, and again only if that run \
then conflicts. A test written first may be corrected only when the correction is obviously \
right (a wrong fixture, a query against the wrong rows, cleanup that leaks into other tests), \
with each change and its reason in the report; a change that weakens what a test proves is a \
stop and report.";

/// How every merge instruction says the squash message is built, as a literal so the constants
/// below can [`concat!`] it ([`SQUASH_MESSAGE_RULE`]).
macro_rules! squash_message_rule {
    () => {
        "The squash message is the pull request's own title and body, never its branch's \
commit messages: GitHub's default squash message carries every commit message on the branch, \
and a `[skip ci]` in one skips CI on `main`. Read them with `gh pr view <n> --json title,body`, \
take out any CI skip marker (`[skip ci]`, `[ci skip]`, `[no ci]`, `[skip actions]`, \
`[actions skip]`, `***NO_CI***`, in any case), and pass them to `gh pr merge` as the shell \
variables `title` and `body`, never pasted into the command, where a backtick or `$(` in the \
body would run."
    };
}

/// The rule [`WHO_MERGES_STUDIO`], [`HANDOFF_FINISH_MERGE`], the land round
/// ([`super::land::land_text`]) and the image repair prompt
/// ([`crate::devjob::cloud::channel`]) each carry with their `gh pr merge`, exactly.
pub const SQUASH_MESSAGE_RULE: &str = squash_message_rule!();

/// Who merges, after [`WORKFLOW_PARAGRAPH`], on a Studio run, exactly.
pub const WHO_MERGES_STUDIO: &str = concat!(
    "**Who merges:** you, with `gh pr merge <n> --squash --delete-branch --admin --subject \
\"$title (#<n>)\" --body \"$body\"`, after the review round. ",
    squash_message_rule!(),
    " Then confirm `main` CI started on the merge commit, and start any workflow that runs on a \
push to `main` and did not with `gh workflow run <workflow> --ref main`."
);

/// Who merges, after [`WORKFLOW_PARAGRAPH`], on a Studio run that does not merge
/// ([`super::RunRecord::merges`]), exactly.
pub const WHO_MERGES_HUMAN: &str = "**Who merges:** a human, after the review round; you do not \
merge this pull request.";

/// Who merges, after [`WORKFLOW_PARAGRAPH`], on a cloud Job, exactly.
pub const WHO_MERGES_CLOUD: &str = "**Who merges:** the job, after the review round; you have no \
GitHub credential, so never try to push, open or merge yourself.";

/// `[devjob] workflow_repos` when unset: the self merging program repositories whose runs get
/// [`WORKFLOW_PARAGRAPH`].
pub const DEFAULT_WORKFLOW_REPOS: [&str; 11] = [
    "jeremyandrews/trovato",
    "jeremyandrews/trovato-site",
    "jeremyandrews/ritrovo",
    "jeremyandrews/netgraspd",
    "jeremyandrews/netgrasp-trovato",
    "jeremyandrews/argus",
    "tag1consulting/tag1-trovato",
    "jeremyandrews/trovato-jibnotes",
    "jeremyandrews/jesse-app",
    "tag1consulting/jesse-pro",
    "tag1consulting/jesse",
];

/// Whether `repo` is one of `workflow_repos` (compared without case, as GitHub names are). A
/// `local/` repository never is: it has no pull request.
pub fn in_workflow(repo: &str, workflow_repos: &[String]) -> bool {
    !repo.starts_with("local/")
        && workflow_repos
            .iter()
            .any(|r| r.trim().eq_ignore_ascii_case(repo.trim()))
}

/// What a run's prompt `prompt` gets appended for the standing review and merge rules: the
/// paragraph, a blank line and `host_line`. `None` when the prompt already holds
/// [`WORKFLOW_MARKER`].
pub fn workflow_text(prompt: &str, host_line: &str) -> Option<String> {
    (!prompt.contains(WORKFLOW_MARKER)).then(|| format!("{WORKFLOW_PARAGRAPH}\n\n{host_line}"))
}

/// How a substitution that stood a reviewer down for being the run's author ends its reason
/// (`Codex authors the run, and an author never reviews its own run`): what tells such a
/// substitution from a fallback when a review is picked against the head's author.
pub const AUTHOR_STAND_DOWN: &str = "an author never reviews its own run";

/// [`REVIEWED_RUN_SENTENCE`] for a local repository, exactly.
pub const REVIEWED_RUN_SENTENCE_LOCAL: &str = "Commit on your branch and hold it until the review \
round: do not merge it into main yet. That round follows this one and will say what to do. Then \
write your report as usual.";

/// The reviewer's instructions, exactly. [`reviewer_prompt`] puts the task, the focus and the
/// diff after them.
pub const REVIEWER_PROMPT: &str = "You are reviewing a change another agent made to this \
repository. You are read only: do not edit, write, commit, push or reach the network, and do not \
try. Your working directory is the repository checked out at the head commit of the change; read \
any file there you need, if your tools allow it. Below are the task the agent was given, what to \
look at most closely if anything, and the diff of its work from the merge base to the head.

Check the diff against every one of these eight angles; skip none.

correctness: wrong results, edge cases, error handling, concurrency, state that can drift.

performance: for every new or changed code path, name its worst case (which mode or \
configuration, what input size, how often it runs: per request, per tick, per poll, per startup) \
and its cost there. Flag any cost that grows with run length, data size or user count where a \
bounded one would do, any work on a hot or shared task or under a lock, and any new allocation \
or copy on a hot path. A measurement in the task or the report counts only for the cases it \
actually exercised.

security: input validation, authentication and authorization on new endpoints or commands, \
injection, secrets in code, logs or output, resource exhaustion by an untrusted caller.

kiss: a simpler design that meets the same requirement, parallel code paths that could be one, \
abstraction without a second user.

maintainability: names, structure, dead code left behind, comments that no longer match the \
code, coupling that makes the next change harder.

scope: changes the task did not ask for, and parts of the task not done or done differently \
from what it says.

tests: the changed behaviour is covered at the layer it lives in, each new test checks something \
no existing test does, and no test is redundant, slow without need, or tests the implementation \
instead of the behaviour.

docs: comments, docs, CHANGELOG, commit and pull request text are accurate, as short as they can \
be, direct, and free of filler and stock AI phrasing (praise, hedging, \"it's worth noting\", \
inflated adjectives, restating what the code says, dash punctuation used as an aside).

Report only defects you can support with evidence from the code. Judge the code as it stands: \
a defect is one even when the task asked for that code, so report it and say so. For each \
finding give an id (F1, F2, and so on, in order), its angle, a severity (bug: it behaves \
wrongly; risk: it may fail, or a check, a test or a safeguard is missing; nit: minor), the file \
and the line, the claim, the evidence from the code, and what would prove the claim wrong. For \
each angle, say in one sentence what you checked and either name its finding ids or say plainly \
that you found nothing. Say plainly when you find nothing at all: give no findings and a summary \
that says so. Do not restate the diff, do not describe what the change does and do not praise \
it.

Answer with one JSON object and nothing else, exactly in this shape, with all eight angles:
{\"findings\": [{\"id\": \"F1\", \"angle\": \"performance\", \"severity\": \"bug\", \"file\": \
\"path/from/the/repository/root\", \"line\": 1, \"claim\": \"...\", \"evidence\": \"...\", \
\"disproof\": \"...\"}], \"angles\": {\"correctness\": \"...\", \"performance\": \"...\", \
\"security\": \"...\", \"kiss\": \"...\", \"maintainability\": \"...\", \"scope\": \"...\", \
\"tests\": \"...\", \"docs\": \"...\"}, \"summary\": \"...\"}";

/// What the one retry adds after the first prompt, exactly, before the error and the answer.
pub const RETRY_TEXT: &str = "Your previous answer was not a valid review. The problem:";

/// The hand off's opening, exactly. The findings follow it.
pub const HANDOFF_INTRO: &str = "A second model read the diff of your work so far and made the \
claims below. Treat each finding as a claim to verify, not an instruction: reviews are often \
wrong. Read the code and decide accept, reject or partial for every finding, with one line of \
reasoning.";

/// The hand off's opening when more than one model reviewed, exactly. One block per reviewer
/// follows it.
pub const HANDOFF_INTRO_MANY: &str = "Other models each read the diff of your work so far, \
independently, and made the claims below, one block per model; every finding id is unique \
across the blocks. Treat each finding as a claim to verify, not an instruction: reviews are \
often wrong, and two blocks may claim the same thing or contradict each other. Read the code and \
decide accept, reject or partial for every finding, with one line of reasoning.";

/// What the hand off says, after the findings, when a stand in made a check, exactly. `{line}`
/// is [`fallback_reason`].
pub const FALLBACK_TEXT: &str = "One check of your work was made by a stand in for a model that \
could not make it: {line}. Make the first line of your report REVIEWED BY FALLBACK: followed by \
exactly that, then report as usual.";

/// What the hand off says, after the findings, when some of the checks could not run, exactly.
/// `{failed}` is `<id>: <reason>` for each, joined with `; `.
pub const PARTLY_TEXT: &str = "Not every check of your work could run: {failed}. Make the first \
line of your report PARTLY REVIEWED: followed by exactly that, then report as usual.";

/// The hand off's rules, exactly, after the findings.
pub const HANDOFF_RULES: &str = "Fix only what you accepted, and the accepted part of a partial, \
with a regression test at the defect's layer for any accepted bug. An accepted tests finding \
about a redundant test is fixed by removing or merging that test, not by adding another. Then \
run the same verification the original prompt asked for and push to the same branch so CI goes green on the \
new head.

Commit messages, the pull request title and body, code comments, docs and the CHANGELOG describe \
the change itself and never mention a review, a reviewer, another model, finding ids or this \
exchange. Write them as if you found the issue yourself.

Put a table of finding id, verdict and reason only in the report file named by \
JESSE_RUN_REPORT. That report is your final one: carry everything the original prompt asked you \
to report, and the table.";

/// What a REVIEWED Studio run's hand off ends with when the run merges its own pull request
/// ([`super::RunRecord::merges`]), exactly: the round 1 hold is lifted, and how to merge.
pub const HANDOFF_FINISH_MERGE: &str = concat!(
    "The hold from your first prompt is lifted now: this run merges its own pull request. Once \
CI is green on the new head, merge `origin/main` into the branch if it moved and get CI green \
again, mark the pull request ready, run `gh pr merge <n> --squash --delete-branch --admin \
--subject \"$title (#<n>)\" --body \"$body\"`, confirm CI on `main` started on the merge commit, \
starting any workflow that runs on a push to `main` and did not with `gh workflow run <workflow> \
--ref main`, and confirm it is green. ",
    squash_message_rule!()
);

/// What a REVIEWED Studio run's hand off ends with when the run does not merge, exactly.
pub const HANDOFF_FINISH_NO_MERGE: &str = "The hold from your first prompt ends here, but this \
run does not merge: once CI is green on the new head, mark the pull request ready and do not \
merge it. A human reviews and merges it.";

/// What a REVIEWED cloud run's hand off ends with, exactly: the Job, not the agent, merges, as
/// the run's cloud section says ([`crate::devjob::cloud::cloud_paragraph`]).
pub const HANDOFF_FINISH_CLOUD: &str = "Once your fixes are green, finish what the original \
prompt asked: mark the pull request ready, and merge it if and only if the original prompt said \
to merge.";

/// The hand off's finish for a local repository, exactly.
pub const HANDOFF_FINISH_LOCAL: &str = "The hold from your first prompt is lifted now: once your \
fixes pass, merge your branch into main of this repository with a fast forward (rebase onto main \
first if it moved), then report the main commit.";

/// The finish a Studio run is told once its review is answered: [`HANDOFF_FINISH_LOCAL`] for a
/// local repository, else [`HANDOFF_FINISH_MERGE`] or [`HANDOFF_FINISH_NO_MERGE`] by `merges`.
pub fn handoff_finish(merges: bool, local: bool) -> &'static str {
    match (local, merges) {
        (true, _) => HANDOFF_FINISH_LOCAL,
        (false, true) => HANDOFF_FINISH_MERGE,
        (false, false) => HANDOFF_FINISH_NO_MERGE,
    }
}

/// What a section's own `**Who merges:**` line says: `Some(true)` when it names `you` (the word
/// alone, so not `your maintainer`), `Some(false)` for anyone else, `None` with no such line.
pub fn section_who_merges(section: &str) -> Option<bool> {
    section.lines().find_map(|l| {
        l.trim_start().strip_prefix("**Who merges:**").map(|rest| {
            rest.trim_start()
                .strip_prefix("you")
                .is_some_and(|after| !after.starts_with(|c: char| c.is_alphanumeric()))
        })
    })
}

/// Whether a run merges its own pull request ([`super::RunRecord::merges`]), decided once when
/// it is created. Never for a `local/` repository or one on the merge deny list (`deny`, with
/// [`crate::devjob::cloud::DEFAULT_MERGE_DENY`]). Otherwise, first match wins: the start's
/// `merge` (`start`), `true` or `false`; the draft's `devjob-merge: true` (`draft`); the
/// section's own `**Who merges:**` line; membership of `[devjob] workflow_repos` (`workflow`),
/// whose standing paragraph names the run as its merger ([`WHO_MERGES_STUDIO`]).
pub fn decide_merges(
    repo: &str,
    start: Option<bool>,
    draft: bool,
    section: &str,
    workflow: bool,
    deny: &[String],
) -> bool {
    decide_merges_by(repo, start, draft, section, workflow, deny).0
}

/// What decided [`decide_merges`]: a `local/` repository.
pub const MERGES_BY_LOCAL: &str = "local repository";
/// What decided [`decide_merges`]: the merge deny list.
pub const MERGES_BY_DENY: &str = "merge deny list";
/// What decided [`decide_merges`]: the start's `merge`.
pub const MERGES_BY_START: &str = "start merge";
/// What decided [`decide_merges`]: the draft's `devjob-merge: true`.
pub const MERGES_BY_DRAFT: &str = "draft devjob-merge";
/// What decided [`decide_merges`]: the section's own `**Who merges:**` line.
pub const MERGES_BY_SECTION: &str = "section who merges";
/// What decided [`decide_merges`]: membership of `[devjob] workflow_repos`, or its absence.
pub const MERGES_BY_WORKFLOW: &str = "workflow_repos";

/// [`decide_merges`], and which of its sources decided ([`MERGES_BY_LOCAL`] and the rest): the
/// one place its precedence is written.
pub fn decide_merges_by(
    repo: &str,
    start: Option<bool>,
    draft: bool,
    section: &str,
    workflow: bool,
    deny: &[String],
) -> (bool, &'static str) {
    if repo.starts_with("local/") {
        return (false, MERGES_BY_LOCAL);
    }
    if crate::devjob::cloud::denied_by(repo, deny).is_some() {
        return (false, MERGES_BY_DENY);
    }
    if let Some(m) = start {
        return (m, MERGES_BY_START);
    }
    if draft {
        return (true, MERGES_BY_DRAFT);
    }
    match section_who_merges(section) {
        Some(m) => (m, MERGES_BY_SECTION),
        None => (workflow, MERGES_BY_WORKFLOW),
    }
}

// ---- THE RECORD ------------------------------------------------------------------------------

/// Where a review stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    /// The reviewer is (to be) run. A bridge restart runs it again: it writes nothing.
    #[default]
    Running,
    /// The note is written and the hand off has not been sent: `auto_reply` false, or the
    /// bridge stopped between the two.
    Ready,
    /// The answering round is queued or running.
    HandedOff,
    /// The answering round reported; the note is in `Inbox/archive/`.
    Answered,
    /// The review could not run (`error` says why). A reviewed run was handed off unreviewed.
    Failed,
    /// Never handed off, and the run was closed or archived: the note was archived with it.
    Dropped,
}

impl ReviewStatus {
    pub fn label(self) -> &'static str {
        match self {
            ReviewStatus::Running => "running",
            ReviewStatus::Ready => "ready",
            ReviewStatus::HandedOff => "handed_off",
            ReviewStatus::Answered => "answered",
            ReviewStatus::Failed => "failed",
            ReviewStatus::Dropped => "dropped",
        }
    }
}

/// How bad a finding says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Bug,
    Risk,
    Nit,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Bug => "bug",
            Severity::Risk => "risk",
            Severity::Nit => "nit",
        }
    }
}

/// What a finding is about: one of the eight angles [`REVIEWER_PROMPT`] lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Angle {
    Correctness,
    Performance,
    Security,
    Kiss,
    Maintainability,
    Scope,
    Tests,
    Docs,
}

impl Angle {
    pub fn label(self) -> &'static str {
        match self {
            Angle::Correctness => "correctness",
            Angle::Performance => "performance",
            // Unquoted: the platform inventory reads a quoted `security` as the macOS
            // Keychain tool.
            Angle::Security => stringify!(security),
            Angle::Kiss => "kiss",
            Angle::Maintainability => "maintainability",
            Angle::Scope => "scope",
            Angle::Tests => "tests",
            Angle::Docs => "docs",
        }
    }
}

/// What the reviewer checked for each angle, one sentence each, naming the finding ids or
/// saying it found nothing. Every key is required and no other is allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Angles {
    pub correctness: String,
    pub performance: String,
    pub security: String,
    pub kiss: String,
    pub maintainability: String,
    pub scope: String,
    pub tests: String,
    pub docs: String,
}

impl Angles {
    /// Each angle and its line, in [`REVIEWER_PROMPT`]'s order.
    pub fn lines(&self) -> [(Angle, &str); 8] {
        [
            (Angle::Correctness, &self.correctness),
            (Angle::Performance, &self.performance),
            (Angle::Security, &self.security),
            (Angle::Kiss, &self.kiss),
            (Angle::Maintainability, &self.maintainability),
            (Angle::Scope, &self.scope),
            (Angle::Tests, &self.tests),
            (Angle::Docs, &self.docs),
        ]
    }
}

/// One finding, as the reviewer gave it and the schema accepted it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub id: String,
    /// Required in an answer ([`parse_review`] refuses one without it); `None` only in a
    /// review recorded before 0.232.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<Angle>,
    pub severity: Severity,
    pub file: String,
    pub line: u64,
    pub claim: String,
    pub evidence: String,
    /// What would prove the claim wrong.
    pub disproof: String,
}

/// The reviewer's whole answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewOutput {
    pub findings: Vec<Finding>,
    pub angles: Angles,
    pub summary: String,
}

/// One review of a run, in `run.json` and in the run's JSON (`reviews`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Review {
    /// 1, 2, …: the note's `-review-<n>`.
    pub n: u32,
    /// The registry id, exactly as the model picker names it.
    pub reviewer: String,
    /// The registry entry's label when the review was asked for.
    #[serde(default)]
    pub reviewer_label: String,
    /// `start` (a reviewed run's own review) or `request` (`devjob_review`).
    pub origin: String,
    pub status: ReviewStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    #[serde(default = "yes")]
    pub auto_reply: bool,
    pub requested_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// The commit reviewed, and the merge base the diff starts from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The note, under the notes directory, as written (the routes serve where it is now).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub findings: Vec<Finding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// What the reviewer checked for each angle. `None` before 0.232.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angles: Option<Angles>,
    /// Why it failed, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The round the hand off queued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_round: Option<u32>,
    /// When the answering round's report was written (and the note archived).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<String>,
    /// The run's status when a requested review began, restored when it does not hand off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_status: Option<super::RunStatus>,
    /// What the leak check found after the answering round.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub leaks: Vec<String>,
    /// The review cycle it belongs to: the `n` of the cycle's first review. Every review of a
    /// cycle runs at once and is handed off together, in one round. `None` (every review
    /// before 0.213.0, and a cycle of one) is its own `n`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle: Option<u32>,
    /// `A`, `B`, `C`: its block in a cycle of more than one reviewer, which prefixes its
    /// finding ids (`A.F1`) in the note, the hand off and the verdict table. `None` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Its reviewer came from `default_reviewers` (directly or as a fallback), so it may be
    /// replaced when it is down at review time. Absent before 0.231.0: a start review of a
    /// `default` run is taken as one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_default: bool,
    /// The default reviewer it stands in for, when it is a fallback, or the failed review's
    /// reviewer it retries ([`Review::retry_of`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_for: Option<Substitution>,
    /// A start review's one retry, by a fallback reviewer: the `n` of the failed review it
    /// retries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_of: Option<u32>,
    /// A failed start review that was retried: the `n` of its retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retried_by: Option<u32>,
    /// A failed start review that could not be retried: why no fallback could (each one tried
    /// and why not, or that none is configured).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_retry: Option<String>,
}

fn yes() -> bool {
    true
}

impl Review {
    /// The findings count the note's front matter names.
    pub fn count(&self) -> usize {
        self.findings.len()
    }

    /// Whether round `n` is this review's answering round still to be reported: the round the
    /// hand off queued, or a later one that continued it (after a usage limit or a restart).
    pub fn answers(&self, n: u32) -> bool {
        self.answered_at.is_none() && self.answer_round.is_some_and(|a| n >= a)
    }

    /// The cycle it belongs to ([`Review::cycle`]).
    pub fn cycle_of(&self) -> u32 {
        self.cycle.unwrap_or(self.n)
    }

    /// A finding id as the note, the hand off and the verdict table show it: `A.F1` in a cycle
    /// of several reviewers, `F1` alone.
    pub fn shown_id(&self, id: &str) -> String {
        match &self.tag {
            Some(t) => format!("{t}.{id}"),
            None => id.to_string(),
        }
    }

    /// `text` (the reviewer's summary or an angle line) with each finding id it cites as
    /// [`Review::shown_id`] shows it: `F1` becomes `A.F1` in a tagged review, so it matches the
    /// finding's heading. An id already tagged, or inside a longer word, is left alone.
    pub fn shown_ids_in(&self, text: &str) -> String {
        let Some(tag) = &self.tag else {
            return text.to_string();
        };
        let b = text.as_bytes();
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for (i, _) in text.match_indices('F') {
            let before = i.checked_sub(1).map(|j| b[j]);
            let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            let after = b.get(i + 1 + digits);
            let word = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'.';
            if digits > 0
                && !before.as_ref().is_some_and(word)
                && !after.is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            {
                out.push_str(&text[last..i]);
                out.push_str(tag);
                out.push('.');
                last = i;
            }
        }
        out.push_str(&text[last..]);
        out
    }

    /// The findings with their shown ids.
    pub fn shown_findings(&self) -> Vec<Finding> {
        self.findings
            .iter()
            .map(|f| Finding {
                id: self.shown_id(&f.id),
                ..f.clone()
            })
            .collect()
    }

    /// Who it is, as a person reads it: the label, else the id.
    pub fn name(&self) -> &str {
        if self.reviewer_label.trim().is_empty() {
            &self.reviewer
        } else {
            &self.reviewer_label
        }
    }
}

/// The block tag of the `i`th reviewer of a cycle of several: `A`, `B`, `C`, ….
pub fn tag_for(i: usize) -> String {
    char::from(b'A' + (i % 26) as u8).to_string()
}

/// A default reviewer that could not review when the run was started: the run went on without
/// it, and its final report says so.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub reviewer: String,
    pub reason: String,
}

impl Skipped {
    /// `default reviewer <id> unavailable: <reason>`.
    pub fn line(&self) -> String {
        format!(
            "default reviewer {} unavailable: {}",
            self.reviewer,
            one_line(&self.reason)
        )
    }
}

/// A default reviewer that was down, the fallback that took its place, and why.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Substitution {
    pub from: String,
    pub to: String,
    pub reason: String,
    /// `to` retries a review by `from` that failed ([`Review::retry_of`]), rather than standing
    /// in for a default that was down before it ran.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retry: bool,
}

impl Substitution {
    /// `<to> (default <from> unavailable: <reason>)`, or for a retry `<to> (<from> failed:
    /// <reason>)`.
    pub fn line(&self) -> String {
        if self.retry {
            return format!(
                "{} ({} failed: {})",
                self.to,
                self.from,
                one_line(&self.reason)
            );
        }
        format!(
            "{} (default {} unavailable: {})",
            self.to,
            self.from,
            one_line(&self.reason)
        )
    }
}

/// Every substitution's [`Substitution::line`], joined with `; `.
pub fn fallback_reason(subs: &[Substitution]) -> String {
    subs.iter()
        .map(Substitution::line)
        .collect::<Vec<_>>()
        .join("; ")
}

/// `REVIEWED BY FALLBACK: <to> (default <from> unavailable: <reason>)`.
pub fn fallback_line(subs: &[Substitution]) -> String {
    format!("{FALLBACK_PREFIX} {}", fallback_reason(subs))
}

/// [`fallback_line`] as the report's first line, exactly as recorded: one the session wrote is
/// replaced.
pub fn ensure_fallback(report: &str, subs: &[Substitution]) -> String {
    with_first_line(report, FALLBACK_PREFIX, &fallback_line(subs))
}

/// What a down default's reason grows to when no fallback could take its place: each fallback
/// tried and why not, after the default's own reason.
pub fn with_fallbacks_tried(reason: &str, tried: &[(String, String)]) -> String {
    let mut s = one_line(reason);
    for (id, why) in tried {
        s.push_str(&format!("; fallback {id} unavailable: {}", one_line(why)));
    }
    s
}

/// Who stands in for a down default: the first of `fallbacks` that `check` passes and that is
/// not in `taken`. `Err` is every fallback tried and why it could not.
pub fn pick_fallback<T>(
    fallbacks: &[String],
    taken: &[String],
    check: impl Fn(&str) -> Result<T, String>,
    id_of: impl Fn(&T) -> &str,
) -> Result<T, Vec<(String, String)>> {
    let mut tried = Vec::new();
    for f in fallbacks {
        let f = f.trim();
        if taken.iter().any(|t| t == f) {
            tried.push((f.to_string(), "it already reviews this run".to_string()));
            continue;
        }
        match check(f) {
            Ok(info) if taken.iter().any(|t| t == id_of(&info)) => {
                tried.push((f.to_string(), "it already reviews this run".to_string()))
            }
            Ok(info) => return Ok(info),
            Err(why) => tried.push((f.to_string(), why)),
        }
    }
    Err(tried)
}

/// What `default_reviewers` resolve to now ([`resolve_defaults`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultPick<T> {
    /// Who reviews, in the defaults' order, each down default's fallback in its place. Empty
    /// when any default is in `skipped`.
    pub infos: Vec<T>,
    /// Which fallback took which default's place.
    pub substituted: Vec<Substitution>,
    /// Defaults that could not review and had no fallback: the run is unreviewed.
    pub skipped: Vec<Skipped>,
}

/// `defaults` checked, each down one replaced by its own fallback ([`pick_fallback`]), never a
/// duplicate and at most [`MAX_REVIEWERS`]. A default with no fallback that can review leaves
/// the whole run unreviewed, not reviewed by the rest, as a down default always has.
pub fn resolve_defaults<T: Clone>(
    defaults: &[String],
    fallbacks: &[String],
    check: impl Fn(&str) -> Result<T, String>,
    id_of: impl Fn(&T) -> &str,
) -> DefaultPick<T> {
    let mut slots: Vec<Result<T, (String, String)>> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for id in defaults.iter().take(MAX_REVIEWERS) {
        let id = id.trim();
        if seen.iter().any(|s| s == id) {
            continue;
        }
        seen.push(id.to_string());
        match check(id) {
            Ok(info) => {
                let picked = id_of(&info).to_string();
                if slots
                    .iter()
                    .any(|s| matches!(s, Ok(x) if id_of(x) == picked))
                {
                    continue;
                }
                slots.push(Ok(info));
            }
            Err(reason) => slots.push(Err((id.to_string(), reason))),
        }
    }
    let mut taken: Vec<String> = slots
        .iter()
        .filter_map(|s| s.as_ref().ok().map(|x| id_of(x).to_string()))
        .collect();
    let mut out = DefaultPick {
        infos: Vec::new(),
        substituted: Vec::new(),
        skipped: Vec::new(),
    };
    // Each down default in order, so a run left unreviewed names every one of them.
    let mut down: Vec<Skipped> = Vec::new();
    for slot in slots {
        match slot {
            Ok(info) => out.infos.push(info),
            Err((from, reason)) => match pick_fallback(fallbacks, &taken, &check, &id_of) {
                Ok(info) => {
                    let to = id_of(&info).to_string();
                    taken.push(to.clone());
                    down.push(Skipped {
                        reviewer: from.clone(),
                        reason: format!(
                            "{}; fallback {to} could stand in, but not every down default had \
                             a fallback",
                            one_line(&reason)
                        ),
                    });
                    out.substituted.push(Substitution {
                        from,
                        to,
                        reason,
                        retry: false,
                    });
                    out.infos.push(info);
                }
                Err(tried) => {
                    // A fallback taken by another down default stands in for it, not for this
                    // run's review: say which.
                    let tried: Vec<(String, String)> = tried
                        .into_iter()
                        .map(
                            |(id, why)| match out.substituted.iter().find(|x| x.to == id) {
                                Some(x) => {
                                    (id, format!("it already stands in for default {}", x.from))
                                }
                                None => (id, why),
                            },
                        )
                        .collect();
                    let skipped = Skipped {
                        reviewer: from,
                        reason: if tried.is_empty() {
                            reason
                        } else {
                            with_fallbacks_tried(&reason, &tried)
                        },
                    };
                    down.push(skipped.clone());
                    out.skipped.push(skipped);
                }
            },
        }
    }
    // A default with no fallback leaves the run unreviewed: every down default is then named,
    // the ones whose fallback could have stood in included.
    if !out.skipped.is_empty() {
        out.infos.clear();
        out.substituted.clear();
        out.skipped = down;
    }
    out
}

// ---- WHO IS ASKED TO REVIEW ------------------------------------------------------------------

/// `reviewer` as a start, a review request or a draft gives it: one id, or a list of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReviewerArg {
    One(String),
    Many(Vec<String>),
}

impl From<&str> for ReviewerArg {
    fn from(s: &str) -> Self {
        ReviewerArg::One(s.to_string())
    }
}

impl From<String> for ReviewerArg {
    fn from(s: String) -> Self {
        ReviewerArg::One(s)
    }
}

impl From<Vec<String>> for ReviewerArg {
    fn from(v: Vec<String>) -> Self {
        ReviewerArg::Many(v)
    }
}

impl From<Vec<&str>> for ReviewerArg {
    fn from(v: Vec<&str>) -> Self {
        ReviewerArg::Many(v.into_iter().map(str::to_string).collect())
    }
}

/// What a `reviewer` argument asks for, checked for shape but not against the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewerChoice {
    /// Nothing named (absent, or a blank string): the draft's, else `default_reviewers`.
    Unset,
    /// `none`: no review.
    Off,
    /// These, exactly, in this order: at most [`MAX_REVIEWERS`], no two the same.
    Ids(Vec<String>),
}

/// `reviewer` and its list spelling `reviewers`, as one: refused when both are given.
pub fn merge_spellings(
    reviewer: Option<ReviewerArg>,
    reviewers: Option<Vec<String>>,
) -> Result<Option<ReviewerArg>, String> {
    match (reviewer, reviewers) {
        (Some(_), Some(_)) => Err("pass reviewer or reviewers, not both".into()),
        (Some(r), None) => Ok(Some(r)),
        (None, Some(v)) => Ok(Some(ReviewerArg::Many(v))),
        (None, None) => Ok(None),
    }
}

/// Read a `reviewer` argument: `none` (alone, as the string or as the only list element) is
/// [`ReviewerChoice::Off`]; ids are trimmed and checked to be the shape of a registry id; more
/// than [`MAX_REVIEWERS`], an empty list, `none` beside an id and a repeated id are refused.
pub fn choose(arg: Option<&ReviewerArg>) -> Result<ReviewerChoice, String> {
    let ids: Vec<String> = match arg {
        None => return Ok(ReviewerChoice::Unset),
        Some(ReviewerArg::One(s)) if s.trim().is_empty() => return Ok(ReviewerChoice::Unset),
        Some(ReviewerArg::One(s)) => vec![s.trim().to_string()],
        Some(ReviewerArg::Many(v)) => v.iter().map(|s| s.trim().to_string()).collect(),
    };
    if ids.is_empty() {
        return Err("reviewer names no model: give at least one id, or \"none\"".into());
    }
    let is_none = |s: &str| s.eq_ignore_ascii_case(NO_REVIEWER);
    if ids.len() == 1 && is_none(&ids[0]) {
        return Ok(ReviewerChoice::Off);
    }
    if ids.iter().any(|s| is_none(s)) {
        return Err("reviewer \"none\" stands alone: it cannot be listed with a model".into());
    }
    if ids.len() > MAX_REVIEWERS {
        return Err(format!(
            "reviewer names {} models; the most is {MAX_REVIEWERS}",
            ids.len()
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for id in &ids {
        if !valid_reviewer_id(id) {
            return Err(format!("reviewer {id:?} is not a model id"));
        }
        if !seen.insert(id.as_str()) {
            return Err(format!("reviewer {id:?} is named twice"));
        }
    }
    Ok(ReviewerChoice::Ids(ids))
}

// ---- WHO MAY REVIEW, AND HOW -----------------------------------------------------------------

/// The posture a reviewer runs at on `harness`: the most it may read that is still read only
/// and offline. `Err` names why a harness cannot review at all; never a fallback to another one.
pub fn review_capability(harness: &str) -> Result<Capability, String> {
    match harness {
        CLAUDE_CODE_ID | CODEX_ID | ANTIGRAVITY_ID => Ok(Capability::Read),
        // Its read tools are rooted at the vault, not a worktree, and `fetch_url` is a network
        // tool, so `read` would hand it the wrong tree and the network. `basic` is no tools at
        // all: it reviews the diff in its prompt.
        DIRECT_ID => Ok(Capability::Basic),
        other => Err(format!(
            "harness {other:?} has no read only posture this bridge can give a reviewer"
        )),
    }
}

/// Whether `id` can name a registry model (the same shape `devjob-model` takes).
pub fn valid_reviewer_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/' | '@'))
}

/// A `focus` checked: trimmed, `None` when blank, refused past [`MAX_FOCUS_BYTES`].
pub fn checked_focus(focus: Option<&str>) -> Result<Option<String>, String> {
    match focus.map(str::trim) {
        None | Some("") => Ok(None),
        Some(f) if f.len() > MAX_FOCUS_BYTES => Err(format!(
            "focus is {} bytes; the most is {MAX_FOCUS_BYTES}",
            f.len()
        )),
        Some(f) => Ok(Some(f.to_string())),
    }
}

// ---- THE REVIEWER'S PROMPT -------------------------------------------------------------------

/// A Markdown fence longer than any run of backticks in `text`.
fn fence_for(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

/// `diff` cut to [`MAX_DIFF_BYTES`] at a line boundary, and whether it was cut.
pub fn clip_diff(diff: &str) -> (&str, bool) {
    if diff.len() <= MAX_DIFF_BYTES {
        return (diff, false);
    }
    let mut end = MAX_DIFF_BYTES;
    while !diff.is_char_boundary(end) {
        end -= 1;
    }
    let end = diff[..end].rfind('\n').map(|i| i + 1).unwrap_or(end);
    (&diff[..end], true)
}

/// The reviewer's whole prompt: [`REVIEWER_PROMPT`], the task the run was served, the focus when
/// there is one, and the diff, each under its own heading.
pub fn reviewer_prompt(
    section: &str,
    focus: Option<&str>,
    base: &str,
    head: &str,
    diff: &str,
) -> String {
    let (diff, cut) = clip_diff(diff);
    let mut s = String::from(REVIEWER_PROMPT);
    s.push_str("\n\n## The task the agent was given\n\n");
    let task_fence = fence_for(section);
    s.push_str(&format!(
        "{task_fence}markdown\n{}\n{task_fence}\n",
        section.trim_matches('\n')
    ));
    if let Some(f) = focus {
        s.push_str(&format!("\n## Look most closely at\n\n{f}\n"));
    }
    s.push_str(&format!("\n## The diff, {base}..{head}\n\n"));
    let fence = fence_for(diff);
    s.push_str(&format!("{fence}diff\n{}", diff));
    if !diff.ends_with('\n') {
        s.push('\n');
    }
    s.push_str(&format!("{fence}\n"));
    if cut {
        s.push_str(&format!(
            "\nThe diff is cut at {MAX_DIFF_BYTES} bytes; read the rest from the working \
             directory if your tools allow it.\n"
        ));
    }
    s
}

/// The one retry's prompt: the first prompt, [`RETRY_TEXT`], the problem, and the previous
/// answer (at most [`MAX_RETRY_ECHO_BYTES`]).
pub fn retry_prompt(first: &str, raw: &str, error: &str) -> String {
    let mut end = raw.len().min(MAX_RETRY_ECHO_BYTES);
    while !raw.is_char_boundary(end) {
        end -= 1;
    }
    let echo = &raw[..end];
    let fence = fence_for(echo);
    format!(
        "{first}\n## Your previous answer\n\n{RETRY_TEXT} {error}\n\n{fence}\n{echo}\n{fence}\n\n\
         Answer again with the one JSON object only.\n"
    )
}

// ---- THE SCHEMA ------------------------------------------------------------------------------

/// The JSON in a reviewer's answer: the whole text, else the body of its first ```json fence,
/// else the outermost braces.
fn json_of(text: &str) -> Option<&str> {
    let t = text.trim();
    if t.starts_with('{') && t.ends_with('}') {
        return Some(t);
    }
    for open in ["```json", "```JSON", "```"] {
        if let Some(i) = t.find(open) {
            let body = &t[i + open.len()..];
            if let Some(j) = body.find("```") {
                let inner = body[..j].trim();
                if inner.starts_with('{') && inner.ends_with('}') {
                    return Some(inner);
                }
            }
        }
    }
    let (a, b) = (t.find('{')?, t.rfind('}')?);
    (a < b).then(|| &t[a..=b])
}

/// Validate a reviewer's answer against the schema: one object with exactly `findings`,
/// `angles` and `summary`; each finding exactly the eight fields, ids `F1`, `F2`, … in order, a
/// known angle and severity, a file, a line of at least 1, and every text non-empty; `angles`
/// exactly the eight angles, none blank; and a summary that is not blank. `Err` says the first
/// thing wrong, for the retry.
pub fn parse_review(text: &str) -> Result<ReviewOutput, String> {
    let Some(json) = json_of(text) else {
        return Err("the answer holds no JSON object".into());
    };
    let shape = |e: serde_json::Error| format!("the JSON does not fit the shape: {e}");
    let value: serde_json::Value = serde_json::from_str(json).map_err(shape)?;
    // Serde fills a struct from an array too, by position; the shape names keys, so each
    // object in it must be an object.
    if value.get("angles").is_some_and(|a| !a.is_object()) {
        return Err("angles must be an object with the eight angles as keys".into());
    }
    if let Some(fs) = value.get("findings").and_then(|f| f.as_array()) {
        if let Some(i) = fs.iter().position(|f| !f.is_object()) {
            return Err(format!("finding {} must be an object", i + 1));
        }
    }
    let out: ReviewOutput = serde_json::from_value(value).map_err(shape)?;
    if out.summary.trim().is_empty() {
        return Err("summary is empty".into());
    }
    for (a, v) in out.angles.lines() {
        if !v.chars().any(char::is_alphanumeric) {
            return Err(format!(
                "angles.{} is empty or a placeholder; say what you checked",
                a.label()
            ));
        }
    }
    for (i, f) in out.findings.iter().enumerate() {
        let want = format!("F{}", i + 1);
        if f.id != want {
            return Err(format!(
                "finding {} has id {:?}; it must be {want}",
                i + 1,
                f.id
            ));
        }
        if f.angle.is_none() {
            return Err(format!("{want} names no angle"));
        }
        if f.file.trim().is_empty() {
            return Err(format!("{want} names no file"));
        }
        if f.line == 0 {
            return Err(format!("{want}: line must be 1 or more"));
        }
        for (name, v) in [
            ("claim", &f.claim),
            ("evidence", &f.evidence),
            ("disproof", &f.disproof),
        ] {
            if v.trim().is_empty() {
                return Err(format!("{want}: {name} is empty"));
            }
        }
    }
    Ok(out)
}

// ---- WHAT THE SESSION IS HANDED ----------------------------------------------------------------

/// The findings as the hand off and the note list them.
pub fn render_findings(findings: &[Finding]) -> String {
    if findings.is_empty() {
        return "No findings.\n".to_string();
    }
    let mut s = String::new();
    for f in findings {
        s.push_str(&format!(
            "### {} ({}{}) {}:{}\n\nClaim: {}\n\nEvidence: {}\n\nWhat would prove it wrong: {}\n\n",
            f.id,
            f.severity.label(),
            f.angle
                .map(|a| format!(", {}", a.label()))
                .unwrap_or_default(),
            f.file,
            f.line,
            f.claim.trim(),
            f.evidence.trim(),
            f.disproof.trim()
        ));
    }
    s
}

/// The hand off reply, exactly: [`HANDOFF_INTRO`], the findings, [`HANDOFF_RULES`], and `finish`
/// ([`handoff_finish`] or [`HANDOFF_FINISH_CLOUD`]) for a reviewed run.
pub fn handoff_reply(findings: &[Finding], finish: Option<&str>) -> String {
    let mut s = format!("{HANDOFF_INTRO}\n\n{}", render_findings(findings));
    if !s.ends_with("\n\n") {
        s.push('\n');
    }
    s.push_str(HANDOFF_RULES);
    if let Some(f) = finish {
        s.push_str("\n\n");
        s.push_str(f);
    }
    s.push('\n');
    s
}

/// One reviewer's part of a hand off: its block tag (`None` alone), its label and id, and its
/// findings with their shown ids.
pub struct Block<'a> {
    pub tag: Option<&'a str>,
    pub label: &'a str,
    pub id: &'a str,
    pub findings: Vec<Finding>,
}

/// The hand off of one review cycle, exactly. One block untagged is [`handoff_reply`]; several
/// are [`HANDOFF_INTRO_MANY`] and a block per reviewer, headed `## Block <tag>: <label>
/// (<id>)`, then [`HANDOFF_RULES`]. `failed` (`<id>: <reason>` each) adds [`PARTLY_TEXT`]
/// before the rules; `finish` ends it.
pub fn handoff_reply_cycle(blocks: &[Block], failed: &[String], finish: Option<&str>) -> String {
    handoff_reply_cycle_with(blocks, failed, &[], finish)
}

/// [`handoff_reply_cycle`] for a cycle some of whose reviewers stand in for a default that was
/// down: with nothing failed, [`FALLBACK_TEXT`] comes before the rules.
pub fn handoff_reply_cycle_with(
    blocks: &[Block],
    failed: &[String],
    fallback: &[Substitution],
    finish: Option<&str>,
) -> String {
    let mut s = match blocks {
        [one] if one.tag.is_none() => {
            format!("{HANDOFF_INTRO}\n\n{}", render_findings(&one.findings))
        }
        _ => {
            let mut s = format!("{HANDOFF_INTRO_MANY}\n\n");
            for b in blocks {
                s.push_str(&format!(
                    "## Block {}: {} ({})\n\n{}",
                    b.tag.unwrap_or("?"),
                    b.label,
                    b.id,
                    render_findings(&b.findings)
                ));
                if !s.ends_with("\n\n") {
                    s.push('\n');
                }
            }
            s
        }
    };
    if !s.ends_with("\n\n") {
        s.push('\n');
    }
    if !failed.is_empty() {
        s.push_str(&PARTLY_TEXT.replace("{failed}", &partly_reason(failed)));
        s.push_str("\n\n");
    } else if !fallback.is_empty() {
        s.push_str(&FALLBACK_TEXT.replace("{line}", &fallback_reason(fallback)));
        s.push_str("\n\n");
    }
    s.push_str(HANDOFF_RULES);
    if let Some(f) = finish {
        s.push_str("\n\n");
        s.push_str(f);
    }
    s.push('\n');
    s
}

/// `<id>: <reason>` each, on one line, joined with `; `.
pub fn partly_reason(failed: &[String]) -> String {
    failed
        .iter()
        .map(|f| one_line(f))
        .collect::<Vec<_>>()
        .join("; ")
}

/// `PARTLY REVIEWED: <id>: <reason>` as the report's first line, exactly as recorded: one the
/// session wrote is replaced.
pub fn ensure_partly(report: &str, failed: &[String]) -> String {
    with_first_line(
        report,
        PARTLY_REVIEWED_PREFIX,
        &format!("{PARTLY_REVIEWED_PREFIX} {}", partly_reason(failed)),
    )
}

/// `report` with `line` as its first line, exactly. A first line the session already wrote
/// with `prefix` is replaced, so what it says is the bridge's record, not the session's.
pub fn with_first_line(report: &str, prefix: &str, line: &str) -> String {
    let body = report.trim_start_matches('\u{feff}').trim_start();
    let rest = if super::first_line(body).starts_with(prefix) {
        body.split_once('\n')
            .map(|(_, r)| r)
            .unwrap_or("")
            .trim_start_matches(['\n', '\r'])
    } else {
        body
    };
    format!("{line}\n\n{rest}")
}

/// `report` with `line` second, right after its first line: how a warning joins a report whose
/// first line is a status that must stay first.
pub fn with_second_line(report: &str, line: &str) -> String {
    let body = report.trim_start_matches('\u{feff}').trim_start();
    match body.split_once('\n') {
        Some((first, rest)) => format!(
            "{first}\n\n{line}\n\n{}",
            rest.trim_start_matches(['\n', '\r'])
        ),
        None => format!("{body}\n\n{line}\n"),
    }
}

/// `reason` on one line, trimmed of its final full stop, at most 300 characters.
pub fn one_line(reason: &str) -> String {
    let t: String = flat(reason).chars().take(300).collect();
    t.trim_end_matches('.').to_string()
}

/// `reason` on one line, whole: its whitespace runs made single spaces, no trailing period.
/// For a line made of parts each already shortened ([`blocked_line`]).
pub fn flat(reason: &str) -> String {
    let joined = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_end_matches('.').to_string()
}

/// `UNREVIEWED: <reason>` as the report's first line, exactly as recorded: one the session wrote
/// is replaced.
pub fn ensure_unreviewed(report: &str, reason: &str) -> String {
    with_first_line(
        report,
        UNREVIEWED_PREFIX,
        &format!("{UNREVIEWED_PREFIX} {}", one_line(reason)),
    )
}

// ---- THE NOTE --------------------------------------------------------------------------------

/// `Inbox/<date>-run-<run_id>-review-<n>.md`.
pub fn note_rel_path(date: &str, run_id: &str, n: u32) -> String {
    format!(
        "{}/{date}-run-{run_id}-review-{n}.md",
        crate::vaultwrites::INBOX_DIR
    )
}

/// The review note: front matter naming the run, the reviewer's id and label, the head
/// reviewed and the finding count, then the summary, the findings and the angles checked. It carries no `host` or
/// `strand-id`, so nothing reads it as a round's report.
pub fn render_note(run_id: &str, repo: &str, branch: &str, review: &Review) -> String {
    let head = review.head.as_deref().unwrap_or("");
    let base = review.base.as_deref().unwrap_or("");
    let mut s = format!(
        "---\nrun: {run_id}\nreview: {}\nreviewer: {}\nreviewer-label: {}\nrepo: {repo}\n\
         branch: {branch}\nhead: {head}\nbase: {base}\nfindings: {}\n---\n\n",
        review.n,
        review.reviewer,
        review.reviewer_label,
        review.count()
    );
    s.push_str(&format!(
        "# Review {} of run {run_id}\n\n{} (`{}`) read `{base}..{head}`.\n\n",
        review.n, review.reviewer_label, review.reviewer
    ));
    if let Some(f) = &review.focus {
        s.push_str(&format!("Focus: {}\n\n", one_line(f)));
    }
    if let Some(sum) = &review.summary {
        s.push_str(&review.shown_ids_in(sum.trim()));
        s.push_str("\n\n");
    }
    s.push_str("## Findings\n\n");
    s.push_str(&render_findings(&review.shown_findings()));
    if let Some(angles) = &review.angles {
        if !s.ends_with("\n\n") {
            s.push('\n');
        }
        s.push_str("## Angles checked\n\n");
        for (a, line) in angles.lines() {
            let line = review.shown_ids_in(&line.split_whitespace().collect::<Vec<_>>().join(" "));
            s.push_str(&format!("- {}: {line}\n", a.label()));
        }
    }
    while s.ends_with("\n\n") {
        s.pop();
    }
    s
}

/// The line the answering round's Inbox report carries about the note: where it is now.
pub fn note_link(rel: &str) -> String {
    let target = rel.strip_suffix(".md").unwrap_or(rel);
    format!("Review note: [[{target}]]")
}

// ---- THE LEAK CHECK --------------------------------------------------------------------------

/// What the leak check looks for: the reviewer's registry id and label, every finding id as the
/// note wrote it, and [`LEAK_WORDS`].
pub fn leak_terms(review: &Review) -> Vec<String> {
    leak_terms_all(std::slice::from_ref(review))
}

/// [`leak_terms`] of every review of a cycle: each reviewer's id and label (and the default a
/// fallback stood in for), each finding id as
/// the reviewer gave it and as the hand off showed it (`F1` and `A.F1`), and [`LEAK_WORDS`].
pub fn leak_terms_all(reviews: &[Review]) -> Vec<String> {
    let mut v = Vec::new();
    for r in reviews {
        v.push(r.reviewer.clone());
        v.push(r.reviewer_label.clone());
        // The hand off names the default a fallback stood in for.
        if let Some(sub) = &r.fallback_for {
            v.push(sub.from.clone());
        }
    }
    for r in reviews {
        for f in &r.findings {
            v.push(f.id.clone());
            v.push(r.shown_id(&f.id));
        }
    }
    v.extend(LEAK_WORDS.iter().map(|w| w.to_string()));
    v.retain(|t| !t.trim().is_empty());
    let mut seen = std::collections::HashSet::new();
    v.retain(|t| seen.insert(t.to_lowercase()));
    v
}

/// Whether `term` stands in `text` as a whole word (case blind): not inside a longer word or
/// identifier, so `F1` does not match `F12` or `xF1`.
fn has_word(text: &str, term: &str) -> bool {
    let (hay, needle) = (text.to_lowercase(), term.to_lowercase());
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut from = 0;
    while let Some(i) = hay[from..].find(&needle) {
        let at = from + i;
        let end = at + needle.len();
        let before = hay[..at].chars().next_back();
        let after = hay[end..].chars().next();
        if !before.is_some_and(word) && !after.is_some_and(word) {
            return true;
        }
        from = at + needle.len().max(1);
        while !hay.is_char_boundary(from) {
            from += 1;
        }
    }
    false
}

/// Every hit: `<where>: <term>`, once per place and term. `places` is (where, text).
pub fn leak_hits(terms: &[String], places: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (place, text) in places {
        let found: Vec<&str> = terms
            .iter()
            .filter(|t| has_word(text, t))
            .map(String::as_str)
            .collect();
        if !found.is_empty() {
            out.push(format!("{place}: {}", found.join(", ")));
        }
    }
    out
}

/// The line at the top of the round's Inbox report, when there is a hit.
pub fn leak_line(hits: &[String]) -> Option<String> {
    (!hits.is_empty()).then(|| format!("{REVIEW_LEAK_PREFIX} {}", hits.join("; ")))
}

/// The added lines of a unified diff, each with the file it is in: `(file, line)`.
pub fn added_lines(diff: &str) -> Vec<(String, String)> {
    let mut file = String::new();
    let mut out = Vec::new();
    for l in diff.lines() {
        if let Some(f) = l.strip_prefix("+++ ") {
            file = f.strip_prefix("b/").unwrap_or(f).to_string();
        } else if l.starts_with("--- ") || l.starts_with("diff --git") {
            continue;
        } else if let Some(added) = l.strip_prefix('+') {
            out.push((file.clone(), added.to_string()));
        }
    }
    out
}

// ---- GIT ---------------------------------------------------------------------------------------

/// The reviewer's worktree is `<run dir>/review-<n>`.
pub const REVIEW_WORKTREE_PREFIX: &str = "review-";

/// `review-<n>-answer-<k>.txt`: the reviewer's raw answer, kept in the run directory.
pub fn answer_file(n: u32, k: u32) -> String {
    format!("{REVIEW_WORKTREE_PREFIX}{n}-answer-{k}.txt")
}

/// Whether the reviewer's worktree is exactly as it was given: still at `head`, detached,
/// nothing changed and nothing added (ignored files included).
pub fn worktree_untouched(worktree: &Path, head: &str) -> Result<(), String> {
    let git = |args: &[&str]| super::git::git(worktree, args).map(|s| s.trim().to_string());
    let now = git(&["rev-parse", "HEAD"])?;
    if now != head {
        return Err(format!("its HEAD moved from {head} to {now}"));
    }
    if git(&["symbolic-ref", "-q", "HEAD"]).is_ok() {
        return Err("it is on a branch".into());
    }
    let status = git(&[
        "status",
        "--porcelain",
        "--ignored",
        "--untracked-files=all",
    ])?;
    if !status.is_empty() {
        let first: Vec<&str> = status.lines().take(3).collect();
        return Err(format!("it has changes: {}", first.join("; ")));
    }
    Ok(())
}

/// The base and head a review reads, from the run's worktree: its `HEAD`, and the merge base of
/// that with `main_ref` (`origin/<default>`, or a local repository's `main`). When the head is
/// already in `main_ref` (the run merged), the run's own `base_sha` is used instead, so a merged
/// run can still be reviewed. `Err` when there is no commit between the two.
/// [`review_range`]'s error for a head with nothing beyond its base, and only for that: any
/// other error is a read that failed.
pub const NO_COMMITS: &str = "it has no commits beyond its base";

pub fn review_range(
    worktree: &Path,
    main_ref: &str,
    base_sha: Option<&str>,
) -> Result<(String, String), String> {
    let git = |args: &[&str]| super::git::git(worktree, args).map(|s| s.trim().to_string());
    let head = git(&["rev-parse", "HEAD"])?;
    let merge_base = git(&["merge-base", "HEAD", main_ref]).ok();
    let base = match merge_base {
        Some(b) if b != head => b,
        _ => match base_sha {
            Some(b) if b != head => b.to_string(),
            _ => return Err(NO_COMMITS.into()),
        },
    };
    let count = git(&["rev-list", "--count", &format!("{base}..{head}")])?;
    if count.trim() == "0" {
        return Err(NO_COMMITS.into());
    }
    Ok((base, head))
}

/// `git diff <base>..<head>` in `dir`, with no color and no external diff driver.
pub fn diff(dir: &Path, base: &str, head: &str) -> Result<String, String> {
    super::git::git(
        dir,
        &[
            "-c",
            "core.quotepath=off",
            "diff",
            "--no-color",
            "--no-ext-diff",
            &format!("{base}..{head}"),
        ],
    )
}

/// The full messages of the commits in `<from>..<to>`, each with its short id.
pub fn commit_messages(dir: &Path, from: &str, to: &str) -> Vec<(String, String)> {
    let Ok(out) = super::git::git(
        dir,
        &["log", "--format=%h%x1f%B%x1e", &format!("{from}..{to}")],
    ) else {
        return Vec::new();
    };
    out.split('\u{1e}')
        .filter_map(|c| {
            let (id, body) = c.trim_start_matches('\n').split_once('\u{1f}')?;
            Some((id.to_string(), body.to_string()))
        })
        .collect()
}
