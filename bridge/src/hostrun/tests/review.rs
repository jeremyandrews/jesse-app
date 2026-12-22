//! The cross model review loop (0.211.0): the reviewed run's state machine, the after the fact
//! review and its refusals, every fixed text byte for byte, the schema, the note, the leak check,
//! the note's archive and `reports_archived`, and the reviewer's read only worktree.

use super::*;
use crate::gateway::InProcessServer;
use crate::hostrun::review::*;

// ---- FIXTURES ------------------------------------------------------------------------------

/// A reviewer the tests script: `codex-write`, `glm` and `kimi` are known and healthy (unless
/// put in `down`, which a test may change between the start and the review), `sick` is known
/// and unhealthy, anything else unknown. Each `review` takes the next scripted answer and
/// records the call; with `write` set it also writes into its worktree, as a reviewer whose
/// posture failed would.
/// `by_id` scripts one reviewer's answers apart from the shared queue, for reviews that run at
/// once; `barrier` makes every review wait for the others, so reviews that did not run at once
/// fail instead of passing.
#[derive(Default)]
pub(super) struct FakeReviewer {
    pub(super) answers: Mutex<Vec<Result<String, String>>>,
    pub(super) calls: Mutex<Vec<ReviewCall>>,
    pub(super) write: Mutex<bool>,
    pub(super) by_id: Mutex<HashMap<String, Vec<Result<String, String>>>>,
    pub(super) barrier: Option<Arc<tokio::sync::Barrier>>,
    pub(super) down: Mutex<std::collections::HashSet<String>>,
    /// With a gate, every answer waits for a permit of it: the test decides when a review lands.
    pub(super) gate: Option<Arc<tokio::sync::Semaphore>>,
    /// Reviewers that never answer: a hung reviewer process.
    pub(super) hang: Mutex<std::collections::HashSet<String>>,
}

impl FakeReviewer {
    pub(super) fn answering(answers: Vec<Result<String, String>>) -> Arc<FakeReviewer> {
        Arc::new(FakeReviewer {
            answers: Mutex::new(answers),
            ..FakeReviewer::default()
        })
    }

    /// Each reviewer its own answers; with `together`, every review waits (at most five
    /// seconds) until that many are in flight.
    pub(super) fn per_reviewer(
        scripts: Vec<(&str, Vec<Result<String, String>>)>,
        together: Option<usize>,
    ) -> Arc<FakeReviewer> {
        Arc::new(FakeReviewer {
            by_id: Mutex::new(
                scripts
                    .into_iter()
                    .map(|(id, a)| (id.to_string(), a))
                    .collect(),
            ),
            barrier: together.map(|n| Arc::new(tokio::sync::Barrier::new(n))),
            ..FakeReviewer::default()
        })
    }
}

impl Reviewer for FakeReviewer {
    fn check(&self, id: &str) -> Result<ReviewerInfo, String> {
        if lock(&self.down).contains(id) {
            return Err(format!("reviewer {id:?} is unhealthy right now"));
        }
        let label = match id {
            "codex-write" => "Codex",
            "glm" => "GLM 5",
            "kimi" => "Kimi K3.1 Pro",
            "sick" => return Err(format!("reviewer {id:?} is unhealthy right now")),
            _ => return Err(format!("reviewer {id:?} is not a model this bridge knows")),
        };
        Ok(ReviewerInfo {
            id: id.to_string(),
            label: label.to_string(),
            harness: "codex".into(),
        })
    }

    fn review(
        &self,
        call: ReviewCall,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
        if *lock(&self.write) {
            let _ = std::fs::write(call.cwd.join("README.md"), "changed by the reviewer\n");
        }
        let id = call.reviewer.clone();
        lock(&self.calls).push(call);
        let next = {
            let mut by_id = lock(&self.by_id);
            let mut shared = lock(&self.answers);
            let a = match by_id.get_mut(&id) {
                Some(a) => a,
                None => &mut *shared,
            };
            if a.is_empty() {
                Err("no scripted answer".to_string())
            } else {
                a.remove(0)
            }
        };
        let barrier = self.barrier.clone();
        let gate = self.gate.clone();
        let hangs = lock(&self.hang).contains(&id);
        Box::pin(async move {
            if hangs {
                std::future::pending::<()>().await;
            }
            if let Some(g) = gate {
                g.acquire().await.unwrap().forget();
            }
            if let Some(b) = barrier {
                if tokio::time::timeout(Duration::from_secs(5), b.wait())
                    .await
                    .is_err()
                {
                    return Err("the reviews did not run at once".to_string());
                }
            }
            next
        })
    }
}

pub(super) const TWO_FINDINGS: &str = r#"{"findings": [
 {"id": "F1", "angle": "correctness", "severity": "bug", "file": "src/calc.rs", "line": 3, "claim": "The loop stops one short.", "evidence": "It uses < len - 1.", "disproof": "A test summing [1, 2, 3] returns 6."},
 {"id": "F2", "angle": "maintainability", "severity": "nit", "file": "src/calc.rs", "line": 9, "claim": "The shift is unusual.", "evidence": "It writes x << 1 for doubling.", "disproof": "It is equal to x * 2 for every u32 below 2^31."}
], "angles": {"correctness": "The loop bounds and the empty input: F1.", "performance": "The sum is one pass over its input; nothing found.", "securit\u0079": "No input crosses a trust boundary; nothing found.", "kiss": "Nothing simpler meets the task; nothing found.", "maintainability": "Names and idioms: F2.", "scope": "The diff does what the task asked and no more; nothing found.", "tests": "The new test covers the sum and duplicates none; nothing found.", "docs": "The one comment matches the code; nothing found."}, "summary": "One real defect and one style point."}"#;

/// An `angles` object that found nothing, for answers built in a test. In these fixtures
/// `securit\u0079` is `security` escaped, which the platform inventory would read as the macOS
/// Keychain tool.
pub(super) const NOTHING_ANGLES: &str = r#"{"correctness": "n", "performance": "n", "securit\u0079": "n", "kiss": "n", "maintainability": "n", "scope": "n", "tests": "n", "docs": "n"}"#;

/// A whole answer: `findings` (the inside of the array) and [`NOTHING_ANGLES`].
pub(super) fn answer(findings: &str) -> String {
    format!(r#"{{"findings": [{findings}], "angles": {NOTHING_ANGLES}, "summary": "s"}}"#)
}

pub(super) fn findings() -> Vec<Finding> {
    parse_review(TWO_FINDINGS).unwrap().findings
}

/// A rig with `reviewer` attached.
pub(super) fn review_rig(s: &Scratch, reviewer: Arc<FakeReviewer>) -> Rig {
    let r = rig(s);
    r.svc.attach_reviewer(reviewer);
    r
}

pub(super) fn reviewed(req: StartRequest, reviewer: &str) -> StartRequest {
    StartRequest {
        reviewer: Some(reviewer.into()),
        ..req
    }
}

/// A commit in the run's worktree, as its agent would make one.
pub(super) fn commit(r: &Rig, run_id: &str, file: &str, text: &str, message: &str) -> String {
    let wt = r.svc.settings.run_dir(run_id).join(WORKTREE_DIR);
    if let Some(parent) = Path::new(file).parent() {
        std::fs::create_dir_all(wt.join(parent)).unwrap();
    }
    std::fs::write(wt.join(file), text).unwrap();
    sh(&wt, &["add", "-A"]);
    sh(&wt, &["commit", "-q", "-m", message]);
    sh(&wt, &["rev-parse", "HEAD"]).trim().to_string()
}

pub(super) async fn settle(r: &Rig) {
    r.svc.pass(now_ms()).await;
    r.svc.reviews_settled().await;
}

pub(super) fn pushes(r: &Rig) -> Vec<(String, String, String)> {
    lock(&r.rec.pushes).clone()
}

// ---- THE FIXED TEXTS, BYTE FOR BYTE ----------------------------------------------------------

#[test]
fn the_fixed_texts_are_exactly_these() {
    assert_eq!(
        REVIEWED_RUN_SENTENCE,
        "Get CI green on the head commit of any pull request you open, and hold it as a draft \
         until the review round: do not merge it and do not mark it ready yet. That round \
         follows this one and will say whether to merge. Then write your report as usual."
    );
    assert_eq!(
        REVIEWED_RUN_SENTENCE_LOCAL,
        "Commit on your branch and hold it until the review round: do not merge it into main \
         yet. That round follows this one and will say what to do. Then write your report as \
         usual."
    );
    assert_eq!(
        REVIEWER_PROMPT,
        "You are reviewing a change another agent made to this repository. You are read only: \
         do not edit, write, commit, push or reach the network, and do not try. Your working \
         directory is the repository checked out at the head commit of the change; read any \
         file there you need, if your tools allow it. Below are the task the agent was given, \
         what to look at most closely if anything, and the diff of its work from the merge base \
         to the head.\n\nCheck the diff against every one of these eight angles; skip \
         none.\n\ncorrectness: wrong results, edge cases, error handling, concurrency, state \
         that can drift.\n\nperformance: for every new or changed code path, name its worst \
         case (which mode or configuration, what input size, how often it runs: per request, \
         per tick, per poll, per startup) and its cost there. Flag any cost that grows with run \
         length, data size or user count where a bounded one would do, any work on a hot or \
         shared task or under a lock, and any new allocation or copy on a hot path. A \
         measurement in the task or the report counts only for the cases it actually \
         exercised.\n\nsecurity: input validation, authentication and authorization on new \
         endpoints or commands, injection, secrets in code, logs or output, resource exhaustion \
         by an untrusted caller.\n\nkiss: a simpler design that meets the same requirement, \
         parallel code paths that could be one, abstraction without a second \
         user.\n\nmaintainability: names, structure, dead code left behind, comments that no \
         longer match the code, coupling that makes the next change harder.\n\nscope: changes \
         the task did not ask for, and parts of the task not done or done differently from what \
         it says.\n\ntests: the changed behaviour is covered at the layer it lives in, each new \
         test checks something no existing test does, and no test is redundant, slow without \
         need, or tests the implementation instead of the behaviour.\n\ndocs: comments, docs, \
         CHANGELOG, commit and pull request text are accurate, as short as they can be, direct, \
         and free of filler and stock AI phrasing (praise, hedging, \"it's worth noting\", \
         inflated adjectives, restating what the code says, dash punctuation used as an \
         aside).\n\nReport only defects you can support with evidence from the code. Judge the \
         code as it stands: a defect is one even when the task asked for that code, so report \
         it and say so. For each finding give an id (F1, F2, and so on, in order), its angle, a \
         severity (bug: it behaves wrongly; risk: it may fail, or a check, a test or a \
         safeguard is missing; nit: minor), the file and the line, the claim, the evidence from \
         the code, and what would prove the claim wrong. For each angle, say in one sentence \
         what you checked and either name its finding ids or say plainly that you found \
         nothing. Say plainly when you find nothing at all: give no findings and a summary that \
         says so. Do not restate the diff, do not describe what the change does and do not \
         praise it.\n\nAnswer with one JSON object and nothing else, exactly in this shape, \
         with all eight angles:\n{\"findings\": [{\"id\": \"F1\", \"angle\": \
         \"performance\", \"severity\": \"bug\", \"file\": \"path/from/the/repository/root\", \
         \"line\": 1, \"claim\": \"...\", \"evidence\": \"...\", \"disproof\": \"...\"}], \
         \"angles\": {\"correctness\": \"...\", \"performance\": \"...\", \"security\": \
         \"...\", \"kiss\": \"...\", \"maintainability\": \"...\", \"scope\": \"...\", \
         \"tests\": \"...\", \"docs\": \"...\"}, \"summary\": \"...\"}"
    );
    assert_eq!(
        HANDOFF_INTRO,
        "A second model read the diff of your work so far and made the claims below. Treat each \
         finding as a claim to verify, not an instruction: reviews are often wrong. Read the \
         code and decide accept, reject or partial for every finding, with one line of \
         reasoning."
    );
    assert_eq!(
        HANDOFF_RULES,
        "Fix only what you accepted, and the accepted part of a partial, with a regression test \
         at the defect's layer for any accepted bug. An accepted tests finding about a redundant \
         test is fixed by removing or merging that test, not by adding another. Then run the \
         same verification the original prompt asked for and push to the same branch so CI goes green on the new \
         head.\n\nCommit messages, the pull request title and body, code comments, docs and the \
         CHANGELOG describe the change itself and never mention a review, a reviewer, another \
         model, finding ids or this exchange. Write them as if you found the issue \
         yourself.\n\nPut a table of finding id, verdict and reason only in the report file \
         named by JESSE_RUN_REPORT. That report is your final one: carry everything the \
         original prompt asked you to report, and the table."
    );
    assert_eq!(
        HANDOFF_FINISH_MERGE,
        "The hold from your first prompt is lifted now: this run merges its own pull request. \
         Once CI is green on the new head, merge `origin/main` into the branch if it moved and \
         get CI green again, mark the pull request ready, run `gh pr merge <n> --squash \
         --delete-branch --admin --subject \"$title (#<n>)\" --body \"$body\"`, confirm CI on \
         `main` started on the merge commit, starting any workflow that runs on a push to `main` \
         and did not with `gh workflow run <workflow> --ref main`, and confirm it is green. \
         The squash message is the pull request's own title and body, never its branch's commit \
         messages: GitHub's default squash message carries every commit message on the branch, \
         and a `[skip ci]` in one skips CI on `main`. Read them with `gh pr view <n> --json \
         title,body`, take out any CI skip marker (`[skip ci]`, `[ci skip]`, `[no ci]`, \
         `[skip actions]`, `[actions skip]`, `***NO_CI***`, in any case), and pass them to `gh \
         pr merge` as the shell variables `title` and `body`, never pasted into the command, \
         where a backtick or `$(` in the body would run."
    );
    assert_eq!(
        HANDOFF_FINISH_NO_MERGE,
        "The hold from your first prompt ends here, but this run does not merge: once CI is \
         green on the new head, mark the pull request ready and do not merge it. A human \
         reviews and merges it."
    );
    assert_eq!(
        HANDOFF_FINISH_CLOUD,
        "Once your fixes are green, finish what the original prompt asked: mark the pull \
         request ready, and merge it if and only if the original prompt said to merge."
    );
    assert_eq!(
        HANDOFF_FINISH_LOCAL,
        "The hold from your first prompt is lifted now: once your fixes pass, merge your branch \
         into main of this repository with a fast forward (rebase onto main first if it moved), \
         then report the main commit."
    );
    assert_eq!(
        RETRY_TEXT,
        "Your previous answer was not a valid review. The problem:"
    );
    assert_eq!(UNREVIEWED_PREFIX, "UNREVIEWED:");
    assert_eq!(REVIEW_LEAK_PREFIX, "REVIEW LEAK:");
}

#[test]
fn a_reviewed_run_is_served_one_more_sentence_and_nothing_else() {
    let dir = Path::new("/r/runs/GD5");
    let place = |repo: &'static str, reviewed: bool| RunPlace {
        run_id: "GD5",
        repo,
        branch: "gd5-x",
        default_branch: "main",
        run_dir: dir,
        keep_days: 7,
        pr_title_tag: true,
        reviewed,
        workflow: false,
        merges: false,
    };
    for repo in ["o/n", "local/xr1t"] {
        let plain = served_prompt("Do it.\n", &place(repo, false));
        let with = served_prompt("Do it.\n", &place(repo, true));
        let sentence = if repo == "o/n" {
            REVIEWED_RUN_SENTENCE
        } else {
            REVIEWED_RUN_SENTENCE_LOCAL
        };
        // The unreviewed prompt, its final newline, a blank line, the sentence, a newline.
        assert_eq!(
            with,
            format!("{}\n{sentence}\n", plain),
            "{repo}: the sentence follows the generated paragraph"
        );
    }
}

#[test]
fn the_reviewer_prompt_is_assembled_exactly() {
    let p = reviewer_prompt(
        "\nAdd a sum.\n\n",
        Some("the loop bounds"),
        "aaa",
        "bbb",
        "diff --git a/x b/x\n+one\n",
    );
    assert_eq!(
        p,
        format!(
            "{REVIEWER_PROMPT}\n\n## The task the agent was given\n\n```markdown\nAdd a \
             sum.\n```\n\n## Look most closely at\n\nthe loop bounds\n\n## The diff, \
             aaa..bbb\n\n```diff\ndiff --git a/x b/x\n+one\n```\n"
        )
    );
    // No focus: no heading. A diff holding a fence gets a longer one.
    let p = reviewer_prompt("T", None, "a", "b", "+```\n");
    assert!(!p.contains("Look most closely"));
    assert!(p.ends_with("````diff\n+```\n````\n"), "{p}");
    // A diff past the cap is cut at a line and says so.
    let big = "+x\n".repeat(MAX_DIFF_BYTES / 3 + 10);
    let p = reviewer_prompt("T", None, "a", "b", &big);
    assert!(p.contains(&format!("The diff is cut at {MAX_DIFF_BYTES} bytes")));
    assert!(p.len() < MAX_DIFF_BYTES + REVIEWER_PROMPT.len() + 500);
    // The retry quotes the problem and the previous answer.
    let retry = crate::hostrun::review::retry_prompt(
        "FIRST\n",
        "not json",
        "the answer holds no JSON object",
    );
    assert_eq!(
        retry,
        "FIRST\n\n## Your previous answer\n\nYour previous answer was not a valid review. The \
         problem: the answer holds no JSON object\n\n```\nnot json\n```\n\nAnswer again with \
         the one JSON object only.\n"
    );
}

#[test]
fn the_hand_off_reply_is_exactly_this() {
    let reply = handoff_reply(&findings(), Some(HANDOFF_FINISH_NO_MERGE));
    assert_eq!(
        reply,
        format!(
            "{HANDOFF_INTRO}\n\n### F1 (bug, correctness) src/calc.rs:3\n\nClaim: The loop stops one \
             short.\n\nEvidence: It uses < len - 1.\n\nWhat would prove it wrong: A test summing \
             [1, 2, 3] returns 6.\n\n### F2 (nit, maintainability) src/calc.rs:9\n\nClaim: The shift is \
             unusual.\n\nEvidence: It writes x << 1 for doubling.\n\nWhat would prove it wrong: \
             It is equal to x * 2 for every u32 below 2^31.\n\n{HANDOFF_RULES}\n\n\
             {HANDOFF_FINISH_NO_MERGE}\n"
        )
    );
    // An after the fact review's hand off has no finish paragraph.
    assert_eq!(
        handoff_reply(&[], None),
        format!("{HANDOFF_INTRO}\n\nNo findings.\n\n{HANDOFF_RULES}\n")
    );
    // The report's first line of a run that went unreviewed before DJ48, forced when the
    // session did not write it.
    assert_eq!(
        ensure_unreviewed("Done.\n", "it timed out."),
        "UNREVIEWED: it timed out\n\nDone.\n"
    );
    // One the session wrote is replaced by the recorded reason, whatever it said.
    assert_eq!(
        ensure_unreviewed("UNREVIEWED: down\n\nDone.\n", "it timed out"),
        "UNREVIEWED: it timed out\n\nDone.\n"
    );
    assert_eq!(
        ensure_unreviewed("UNREVIEWED:\nDone.\n", "it timed out"),
        "UNREVIEWED: it timed out\n\nDone.\n"
    );
}

// ---- THE SCHEMA ------------------------------------------------------------------------------

#[test]
fn the_schema_accepts_a_review_and_refuses_each_fault_by_name() {
    let ok = parse_review(TWO_FINDINGS).unwrap();
    assert_eq!(ok.findings.len(), 2);
    assert_eq!(ok.findings[0].severity, Severity::Bug);
    // In a fence, after a sentence; and nothing found, said plainly.
    assert!(parse_review(&format!("Here it is:\n```json\n{TWO_FINDINGS}\n```\n")).is_ok());
    let none = parse_review(&answer("")).unwrap();
    assert!(none.findings.is_empty());
    let one = answer;
    let good = r#""id": "F1", "angle": "tests", "severity": "risk", "file": "a.rs", "line": 2, "claim": "c", "evidence": "e", "disproof": "d""#;
    assert!(parse_review(&one(&format!("{{{good}}}"))).is_ok());
    for (bad, why) in [
        ("I looked and it is fine.".to_string(), "no JSON object"),
        (answer("").replace("\"s\"}", "\" \"}"), "summary is empty"),
        (
            answer("").replace("\"summary\"", "\"score\": 3, \"summary\""),
            "unknown field `score`",
        ),
        (
            r#"{"findings": [], "summary": "s"}"#.to_string(),
            "missing field `angles`",
        ),
        (
            one(&format!(
                "{{{}}}",
                good.replace("\"angle\": \"tests\", ", "")
            )),
            "F1 names no angle",
        ),
        (
            one(&format!("{{{}}}", good.replace("F1", "F2"))),
            "must be F1",
        ),
        (
            one(&format!("{{{}}}", good.replace("\"risk\"", "\"critical\""))),
            "unknown variant `critical`",
        ),
        (
            one(&format!(
                "{{{}}}",
                good.replace("\"line\": 2", "\"line\": 0")
            )),
            "line must be 1",
        ),
        (
            one(&format!("{{{}}}", good.replace("\"a.rs\"", "\"\""))),
            "names no file",
        ),
        (
            one(&format!("{{{}}}", good.replace("\"c\"", "\"  \""))),
            "claim is empty",
        ),
        (
            one(&format!(
                "{{{}}}",
                good.replace(", \"disproof\": \"d\"", "")
            )),
            "missing field `disproof`",
        ),
        (
            one(&format!("{{{good}, \"praise\": \"nice\"}}")),
            "unknown field `praise`",
        ),
    ] {
        let e = parse_review(&bad).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
}

#[test]
fn an_answer_missing_an_angle_or_with_an_extra_or_empty_one_is_refused() {
    let missing = answer("").replace(r#""kiss": "n", "#, "");
    let e = parse_review(&missing).unwrap_err();
    assert!(e.contains("missing field `kiss`"), "{e}");
    let extra = answer("").replace(r#""docs": "n""#, r#""docs": "n", "style": "n""#);
    let e = parse_review(&extra).unwrap_err();
    assert!(e.contains("unknown field `style`"), "{e}");
    for blank in [" ", "...", "-"] {
        let empty = answer("").replace(r#""scope": "n""#, &format!(r#""scope": "{blank}""#));
        assert_eq!(
            parse_review(&empty).unwrap_err(),
            "angles.scope is empty or a placeholder; say what you checked",
            "{blank:?}"
        );
    }
    // The eight values by position fill the struct but name no angle.
    let by_position = answer("").replace(
        NOTHING_ANGLES,
        r#"["n", "n", "n", "n", "n", "n", "n", "n"]"#,
    );
    assert_eq!(
        parse_review(&by_position).unwrap_err(),
        "angles must be an object with the eight angles as keys"
    );
    let finding_by_position = answer(r#"["F1", "tests", "nit", "a.rs", 1, "c", "e", "d"]"#);
    assert_eq!(
        parse_review(&finding_by_position).unwrap_err(),
        "finding 1 must be an object"
    );
}

#[test]
fn a_tagged_note_cites_finding_ids_as_its_headings_show_them() {
    let out = parse_review(TWO_FINDINGS).unwrap();
    let v = Review {
        n: 2,
        reviewer: "glm".into(),
        reviewer_label: "GLM 5".into(),
        findings: out.findings,
        summary: Some("F1 is real; F2 is style, unlike F10x.".into()),
        angles: Some(out.angles),
        tag: Some("B".into()),
        ..Review::default()
    };
    let note = render_note("GD5", "o/n", "gd5-x", &v);
    assert!(note.contains("### B.F1 (bug, correctness)"), "{note}");
    assert!(
        note.contains("B.F1 is real; B.F2 is style, unlike F10x."),
        "{note}"
    );
    assert!(note.contains("- correctness: The loop bounds and the empty input: B.F1.\n"));
    assert!(note.contains("- maintainability: Names and idioms: B.F2.\n"));
    assert_eq!(v.shown_ids_in("A.F1 and F3"), "A.F1 and B.F3");
    // Untagged, the text is as the reviewer wrote it.
    let alone = Review { tag: None, ..v };
    assert!(render_note("GD5", "o/n", "gd5-x", &alone)
        .contains("- maintainability: Names and idioms: F2.\n"));
}

#[test]
fn a_finding_with_an_unknown_angle_is_refused() {
    let f = |angle: &str| {
        answer(&format!(
            r#"{{"id": "F1", "angle": "{angle}", "severity": "nit", "file": "a.rs", "line": 1, "claim": "c", "evidence": "e", "disproof": "d"}}"#
        ))
    };
    assert_eq!(
        parse_review(&f("performance")).unwrap().findings[0].angle,
        Some(Angle::Performance)
    );
    let e = parse_review(&f("style")).unwrap_err();
    assert!(e.contains("unknown variant `style`"), "{e}");
}

// ---- FRONT MATTER AND THE START ----------------------------------------------------------------

#[test]
fn a_draft_names_its_reviewer_in_front_matter() {
    let s = Scratch::new();
    vault_fixture(&s);
    let d = s.notes().join("Projects/drafts");
    let body = format!("## PROMPT\n{SECTION}");
    std::fs::write(
        d.join("gd5-prompt.md"),
        draft(
            "GD5",
            &format!("{STUDIO}devjob-reviewer: codex-write\n"),
            &body,
        ),
    )
    .unwrap();
    let it = studio_item(&s.notes(), "Gd", "GD5", OptIn::Schedule).unwrap();
    assert_eq!(it.reviewer, Some("codex-write".into()));
    let dr = studio_draft(&s.notes(), "Projects/drafts/gd5-prompt.md", None).unwrap();
    assert_eq!(dr.reviewer, Some("codex-write".into()));
    // None named: none.
    assert_eq!(
        studio_item(&s.notes(), "Gd", "GD6", OptIn::Request { repo: None })
            .map(|i| i.reviewer)
            .unwrap_or(None),
        None
    );
    // A value that cannot be a model id is refused by name.
    std::fs::write(
        d.join("gd5-prompt.md"),
        draft(
            "GD5",
            &format!("{STUDIO}devjob-reviewer: two words\n"),
            &body,
        ),
    )
    .unwrap();
    let e = studio_item(&s.notes(), "Gd", "GD5", OptIn::Schedule).unwrap_err();
    assert_eq!(
        e,
        "Projects/drafts/gd5-prompt.md: devjob-reviewer \"two words\" is not a model id"
    );
}

#[tokio::test]
async fn a_start_refuses_a_bad_reviewer_before_anything_runs() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = review_rig(&s, FakeReviewer::answering(vec![]));
    let runs = r.svc.settings.runs_dir();
    for (who, want) in [
        (
            "nobody",
            "reviewer \"nobody\" is not a model this bridge knows",
        ),
        ("sick", "reviewer \"sick\" is unhealthy right now"),
        ("two words", "reviewer \"two words\" is not a model id"),
    ] {
        let e = r.svc.start(reviewed(free("x"), who)).await.unwrap_err();
        assert_eq!(e, Refusal::Invalid(want.into()));
    }
    // A focus needs a reviewer, and is at most 4 KiB.
    let e = r
        .svc
        .start(StartRequest {
            review_focus: Some("bounds".into()),
            ..free("x")
        })
        .await
        .unwrap_err();
    assert_eq!(
        e.message(),
        "review_focus needs a reviewer: pass reviewer too"
    );
    let e = r
        .svc
        .start(StartRequest {
            review_focus: Some("x".repeat(MAX_FOCUS_BYTES + 1)),
            ..reviewed(free("x"), "glm")
        })
        .await
        .unwrap_err();
    assert_eq!(e.message(), "review_focus is 4097 bytes; the most is 4096");
    // Nothing was created for any of them.
    assert!(!runs.exists() || std::fs::read_dir(&runs).unwrap().next().is_none());
    // With no reviewer attached at all, a reviewer is refused too.
    let bare = rig(&s);
    let e = bare
        .svc
        .start(reviewed(free("y"), "glm"))
        .await
        .unwrap_err();
    assert_eq!(e.message(), "this bridge has no reviewer attached");
    // devjob_start: on the cluster a reviewer is refused, on the Studio it is carried.
    let args = |host: Option<&str>| devjob::DevJobArgs {
        repo: Some("o/n".into()),
        prompt: Some("p".into()),
        branch_slug: Some("x".into()),
        host: host.map(str::to_string),
        reviewer: Some("glm".into()),
        review_focus: Some("bounds".into()),
        ..devjob::DevJobArgs::default()
    };
    let e = devjob::plan_start(args(None), devjob::Agent::Claude).unwrap_err();
    assert!(
        e.starts_with("reviewer and review_focus apply only with host \"studio\""),
        "{e}"
    );
    match devjob::plan_start(args(Some("studio")), devjob::Agent::Claude).unwrap() {
        devjob::StartPlan::Studio {
            reviewer,
            review_focus,
            ..
        } => {
            assert_eq!(reviewer, Some("glm".into()));
            assert_eq!(review_focus.as_deref(), Some("bounds"));
        }
        other => panic!("{other:?}"),
    }
}

// ---- THE REVIEWED RUN ------------------------------------------------------------------------

#[tokio::test]
async fn a_reviewed_run_implements_is_reviewed_hands_off_and_finishes_once() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![Ok(TWO_FINDINGS.to_string())]);
    let r = review_rig(&s, reviewer.clone());
    let started = r
        .svc
        .start(StartRequest {
            review_focus: Some("the loop bounds".into()),
            ..reviewed(item("GD5"), "codex-write")
        })
        .await
        .unwrap();
    assert_eq!(started.status, RunStatus::Running);
    let dir = r.svc.settings.run_dir("GD5");
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviewer.as_deref(), Some("codex-write"));
    assert_eq!(rec.reviewer_label.as_deref(), Some("Codex"));
    let prompt = std::fs::read_to_string(dir.join(PROMPT_MD)).unwrap();
    assert!(prompt.ends_with(&format!("\n\n{REVIEWED_RUN_SENTENCE}\n")));

    // The agent spawns: the run's one start turn.
    agent_spawned(&r, "GD5");
    settle(&r).await;
    let start = vec![start_turn_text("GD5", "GD5", "Gd")];
    let starts = |r: &Rig| -> Vec<String> {
        lock(&r.rec.turns)
            .iter()
            .filter(|t| t.contains(" started for "))
            .cloned()
            .collect()
    };
    assert_eq!(starts(&r), start);

    // 1. The implementing round reports: nothing is posted and nobody is told.
    let base = rec.base_sha.clone().unwrap();
    let head = commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented. Draft PR opened.\n"), "");
    let turns_before = lock(&r.rec.turns).len();
    settle(&r).await;
    assert!(
        inbox_files(&s).iter().all(|f| f.contains("-review-")),
        "no round report: {:?}",
        inbox_files(&s)
    );
    assert!(pushes(&r).is_empty(), "no push before the answering round");
    assert_eq!(lock(&r.rec.turns).len(), turns_before, "no strand turn");

    // 2. The review ran: in its own worktree at the head, read only, with the run's task.
    let calls = lock(&reviewer.calls).clone();
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call.reviewer, "codex-write");
    assert_eq!(call.cwd, dir.join("review-1"));
    assert!(
        !call.cwd.exists(),
        "the reviewer's worktree is removed after it answers"
    );
    assert_eq!(call.timeout, Duration::from_secs(30 * 60));
    assert!(call.prompt.starts_with(REVIEWER_PROMPT));
    assert!(call.prompt.contains("Do \"the thing\": carefully."));
    assert!(call
        .prompt
        .contains("## Look most closely at\n\nthe loop bounds\n"));
    assert!(call
        .prompt
        .contains(&format!("## The diff, {base}..{head}")));
    assert!(call.prompt.contains("+fn sum() {}"));
    // The run's own worktree is untouched, still on its branch at the head.
    let wt = dir.join(WORKTREE_DIR);
    assert_eq!(sh(&wt, &["rev-parse", "HEAD"]).trim(), head);
    assert!(sh(&wt, &["status", "--porcelain"]).trim().is_empty());

    // 3. The note, then the hand off: the next round, same session, the fixed reply.
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviews.len(), 1);
    let v = &rec.reviews[0];
    assert_eq!(v.status, ReviewStatus::HandedOff);
    assert_eq!(v.origin, ORIGIN_START);
    assert_eq!(v.head.as_deref(), Some(head.as_str()));
    assert_eq!(v.base.as_deref(), Some(base.as_str()));
    assert_eq!(v.answer_round, Some(2));
    let note_rel = format!("Inbox/{}-run-GD5-review-1.md", today());
    assert_eq!(v.path.as_deref(), Some(note_rel.as_str()));
    let note = std::fs::read_to_string(s.notes().join(&note_rel)).unwrap();
    assert!(note.starts_with(&format!(
        "---\nrun: GD5\nreview: 1\nreviewer: codex-write\nreviewer-label: Codex\nrepo: o/n\n\
         branch: gd5-run-the-thing-on-the-studio\nhead: {head}\nbase: {base}\nfindings: 2\n---\n"
    )));
    assert!(note.contains("### F1 (bug, correctness) src/calc.rs:3"));
    assert!(note.ends_with(
        "## Angles checked\n\n- correctness: The loop bounds and the empty input: F1.\n\
         - performance: The sum is one pass over its input; nothing found.\n\
         - security: No input crosses a trust boundary; nothing found.\n\
         - kiss: Nothing simpler meets the task; nothing found.\n\
         - maintainability: Names and idioms: F2.\n\
         - scope: The diff does what the task asked and no more; nothing found.\n\
         - tests: The new test covers the sum and duplicates none; nothing found.\n\
         - docs: The one comment matches the code; nothing found.\n"
    ));
    assert!(!rec
        .round()
        .unwrap()
        .text
        .as_deref()
        .unwrap()
        .contains("Angles checked"));
    assert!(fm(&note, "host").is_none() && fm(&note, "strand-id").is_none());
    assert_eq!(
        rec.status,
        RunStatus::Running,
        "the answering round started"
    );
    let round = rec.round().unwrap();
    assert_eq!(round.n, 2);
    assert_eq!(round.auto.as_deref(), Some(AUTO_REVIEW));
    assert_eq!(
        round.text.as_deref().map(after_merge),
        Some(handoff_reply(&findings(), Some(HANDOFF_FINISH_NO_MERGE)).as_str())
    );
    assert_eq!(rec.rounds[0].outcome, Some(RunStatus::Reported));
    assert!(rec.rounds[0].report_path.is_none());
    // The run's JSON exposes the review.
    let served = r.svc.served_one(&rec);
    assert_eq!(served["reviews"][0]["status"], "handed_off");
    assert_eq!(served["reviews"][0]["path"], json!(note_rel));
    assert_eq!(served["reviews"][0]["findings"], 2);
    assert_eq!(served["reviewer"], "codex-write");

    // The answering round's agent spawns: no second start turn.
    agent_spawned(&r, "GD5");
    settle(&r).await;
    assert_eq!(starts(&r), start);

    // 4. The answering round: its report is the one Jeremy sees, once; the note is archived.
    commit(
        &r,
        "GD5",
        "src/calc.rs",
        "fn sum() { /* all */ }\n",
        "Sum every element",
    );
    finish_round(
        &r,
        "GD5",
        0,
        Some("Done. PR ready.\n\n| id | verdict | reason |\n|---|---|---|\n| F1 | accept | real |\n| F2 | reject | equal |\n"),
        "",
    );
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::Reported);
    let v = &rec.reviews[0];
    assert_eq!(v.status, ReviewStatus::Answered);
    assert!(v.leaks.is_empty(), "{:?}", v.leaks);
    let archived = format!("Inbox/archive/{}-run-GD5-review-1.md", today());
    assert!(s.notes().join(&archived).is_file());
    assert!(!s.notes().join(&note_rel).exists());
    let report_rel = rec.rounds[1].report_path.clone().unwrap();
    assert_eq!(report_rel, format!("Inbox/{}-run-GD5-r2.md", today()));
    let report = std::fs::read_to_string(s.notes().join(&report_rel)).unwrap();
    assert!(report.contains("| F1 | accept | real |"));
    assert!(report.contains(&format!(
        "Review note: [[Inbox/archive/{}-run-GD5-review-1]]",
        today()
    )));
    assert!(!report.contains(REVIEW_LEAK_PREFIX));
    let p = pushes(&r);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].0, "Run GD5 reported");
    assert_eq!(p[0].1, "Done. PR ready.");
    assert_eq!(
        r.svc.served_one(&rec)["reviews"][0]["path"],
        json!(archived),
        "the route serves where the note is now"
    );

    // 5. Exactly one review: a later round of the run is not reviewed again.
    r.svc.reply("GD5", "One more thing.").unwrap();
    settle(&r).await;
    finish_round(&r, "GD5", 0, Some("Did the one more thing.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::Reported);
    assert_eq!(rec.reviews.len(), 1);
    assert_eq!(lock(&reviewer.calls).len(), 1);
}

#[tokio::test]
async fn a_review_that_cannot_run_is_retried_then_asks_jeremy_and_never_hands_off_unreviewed() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    // The reviewer fails at review time, and so does its one retry by the fallback.
    let reviewer = FakeReviewer::answering(vec![
        Err("the reviewer failed (504): code review exceeded the 1800s limit".into()),
        Err("the reviewer failed (503): overloaded".into()),
    ]);
    let r = review_rig(&s, reviewer.clone());
    r.svc.start(reviewed(item("GD5"), "glm")).await.unwrap();
    commit(&r, "GD5", "a.txt", "a\n", "A");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    let v = &rec.reviews[0];
    assert_eq!(v.status, ReviewStatus::Failed);
    assert_eq!(
        v.error.as_deref(),
        Some("the reviewer failed (504): code review exceeded the 1800s limit")
    );
    assert_eq!(rec.reviews[1].reviewer, "kimi", "the one retry");
    assert_eq!(rec.reviews[1].status, ReviewStatus::Failed);
    assert_eq!(rec.status, RunStatus::NeedsYou, "Jeremy is asked");
    assert_eq!(rec.rounds.len(), 1, "nothing runs unreviewed");
    let p = pushes(&r);
    assert_eq!(p.len(), 1);
    assert!(
        p[0].1
            .starts_with("Run the thing on the Studio. (GD5) · NEEDS YOU: the review of this run could not run (glm: the reviewer"),
        "{p:?}"
    );
    assert_eq!(lock(&reviewer.calls).len(), 2, "never a third review");
}

#[tokio::test]
async fn an_invalid_answer_is_retried_once_then_the_review_fails_keeping_the_raw_text() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    // Once invalid, then valid: the retry carries the problem and the review succeeds.
    let reviewer = FakeReviewer::answering(vec![Ok("Looks good to me!".into()), Ok(answer(""))]);
    let r = review_rig(&s, reviewer.clone());
    r.svc.start(reviewed(free("one"), "glm")).await.unwrap();
    commit(&r, "s-one", "a.txt", "a\n", "A");
    finish_round(&r, "s-one", 0, Some("Done.\n"), "");
    settle(&r).await;
    let calls = lock(&reviewer.calls).clone();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].prompt.starts_with(&calls[0].prompt));
    assert!(calls[1]
        .prompt
        .contains(&format!("{RETRY_TEXT} the answer holds no JSON object")));
    let rec = r.svc.get("s-one").unwrap();
    assert_eq!(rec.reviews[0].status, ReviewStatus::HandedOff);
    assert!(rec.reviews[0].findings.is_empty());
    let dir = r.svc.settings.run_dir("s-one");
    assert_eq!(
        std::fs::read_to_string(dir.join("review-1-answer-1.txt")).unwrap(),
        "Looks good to me!"
    );

    // Invalid twice: the review fails, both answers kept in the run directory.
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![Ok("nope".into()), Ok("{\"findings\": 1}".into())]);
    let r2 = review_rig(&s, reviewer);
    r2.svc.start(reviewed(free("two"), "glm")).await.unwrap();
    commit(&r2, "s-two", "a.txt", "a\n", "A");
    finish_round(&r2, "s-two", 0, Some("Done.\n"), "");
    settle(&r2).await;
    let rec = r2.svc.get("s-two").unwrap();
    let v = &rec.reviews[0];
    assert_eq!(v.status, ReviewStatus::Failed);
    assert!(v
        .error
        .as_deref()
        .unwrap()
        .starts_with("the reviewer's answer failed the schema twice"));
    let dir = r2.svc.settings.run_dir("s-two");
    assert_eq!(
        std::fs::read_to_string(dir.join("review-1-answer-1.txt")).unwrap(),
        "nope"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("review-1-answer-2.txt")).unwrap(),
        "{\"findings\": 1}"
    );
    // Its one retry by the fallback had nothing scripted either: Jeremy is asked.
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert_eq!(rec.rounds.len(), 1);
}

#[tokio::test]
async fn a_reviewer_that_writes_its_worktree_voids_the_review() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![Ok(TWO_FINDINGS.to_string())]);
    *lock(&reviewer.write) = true;
    let r = review_rig(&s, reviewer);
    r.svc.start(reviewed(free("w"), "glm")).await.unwrap();
    let head = commit(&r, "s-w", "a.txt", "a\n", "A");
    finish_round(&r, "s-w", 0, Some("Done.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("s-w").unwrap();
    let v = &rec.reviews[0];
    assert_eq!(v.status, ReviewStatus::Failed);
    assert!(
        v.error
            .as_deref()
            .unwrap()
            .starts_with("the reviewer's worktree changed"),
        "{:?}",
        v.error
    );
    assert!(v.findings.is_empty(), "nothing it said is handed on");
    // Its worktree is gone; the run's own is untouched.
    let dir = r.svc.settings.run_dir("s-w");
    assert!(!dir.join("review-1").exists());
    let wt = dir.join(WORKTREE_DIR);
    assert_eq!(sh(&wt, &["rev-parse", "HEAD"]).trim(), head);
    assert!(sh(&wt, &["status", "--porcelain"]).trim().is_empty());
    assert_eq!(
        std::fs::read_to_string(wt.join("README.md")).unwrap(),
        "# n\n"
    );
}

#[tokio::test]
async fn a_local_reviewed_run_is_told_not_to_merge_yet_then_to_merge() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = review_rig(&s, FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into())]));
    r.svc
        .start(reviewed(free_in("local/xr1t", "loc"), "glm"))
        .await
        .unwrap();
    let dir = r.svc.settings.run_dir("s-loc");
    let prompt = std::fs::read_to_string(dir.join(PROMPT_MD)).unwrap();
    assert!(prompt.ends_with(&format!("\n\n{REVIEWED_RUN_SENTENCE_LOCAL}\n")));
    commit(&r, "s-loc", "src/calc.rs", "x\n", "Add calc");
    finish_round(&r, "s-loc", 0, Some("Committed on the branch.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("s-loc").unwrap();
    assert_eq!(rec.reviews[0].status, ReviewStatus::HandedOff);
    assert_eq!(
        rec.round().unwrap().text.as_deref(),
        Some(handoff_reply(&findings(), Some(HANDOFF_FINISH_LOCAL)).as_str())
    );
}

// ---- THE LEAK CHECK --------------------------------------------------------------------------

#[test]
fn the_leak_check_finds_the_reviewer_the_ids_and_the_words_and_nothing_else() {
    let v = Review {
        reviewer: "codex-write".into(),
        reviewer_label: "Codex".into(),
        findings: findings(),
        ..Review::default()
    };
    let terms = leak_terms(&v);
    assert_eq!(
        terms,
        [
            "codex-write",
            "Codex",
            "F1",
            "F2",
            "reviewer",
            "code review",
            "review finding"
        ]
    );
    let places = |t: &str| vec![("commit abc message".to_string(), t.to_string())];
    for (text, want) in [
        ("Fix the sum (F1)", Some("commit abc message: F1")),
        ("As the Reviewer said", Some("commit abc message: reviewer")),
        (
            "after a CODE REVIEW",
            Some("commit abc message: code review"),
        ),
        (
            "per review finding 2",
            Some("commit abc message: review finding"),
        ),
        ("found by codex", Some("commit abc message: Codex")),
        (
            "codex-write noticed",
            Some("commit abc message: codex-write, Codex"),
        ),
        // Not a whole word: no hit.
        ("Bind F12 and xF1", None),
        ("reviewers_count stays", None),
        ("Sum every element of the slice", None),
    ] {
        let hits = leak_hits(&terms, &places(text));
        assert_eq!(hits.first().map(String::as_str), want, "{text}");
    }
    assert_eq!(
        leak_line(&[
            "commit abc message: F1".into(),
            "src/a.rs (added lines): reviewer".into()
        ]),
        Some("REVIEW LEAK: commit abc message: F1; src/a.rs (added lines): reviewer".into())
    );
    assert_eq!(leak_line(&[]), None);
    assert_eq!(
        added_lines("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new F1\n"),
        [("x".to_string(), "new F1".to_string())]
    );
}

#[tokio::test]
async fn a_leak_in_the_answering_round_leads_its_report_and_blocks_nothing() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = review_rig(&s, FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into())]));
    r.svc
        .start(reviewed(item("GD5"), "codex-write"))
        .await
        .unwrap();
    commit(&r, "GD5", "src/calc.rs", "a\n", "Add calc");
    finish_round(&r, "GD5", 0, Some("Done.\n"), "");
    settle(&r).await;
    let head = commit(
        &r,
        "GD5",
        "src/calc.rs",
        "b // the reviewer was right\n",
        "Fix F1 from the code review",
    );
    finish_round(&r, "GD5", 0, Some("Fixed.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::Reported, "a leak blocks nothing");
    let short = &head[..7];
    let v = &rec.reviews[0];
    assert_eq!(
        v.leaks,
        [
            format!("commit {short} message: F1, code review"),
            "src/calc.rs (added lines): reviewer".to_string()
        ]
    );
    let text = std::fs::read_to_string(s.notes().join(rec.rounds[1].report_path.as_ref().unwrap()))
        .unwrap();
    let body = text.split("---\n\n").nth(1).unwrap();
    assert!(
        body.starts_with(&format!(
            "REVIEW LEAK: commit {short} message: F1, code review; src/calc.rs (added lines): \
             reviewer\n\nFixed.\n"
        )),
        "{body}"
    );
}

// ---- AFTER THE FACT ----------------------------------------------------------------------------

#[tokio::test]
async fn devjob_review_refuses_each_case_by_name() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = review_rig(&s, FakeReviewer::answering(vec![]));
    // Not a Studio run.
    assert_eq!(
        r.svc
            .request_review("jesse-fix-1", "glm", None, true)
            .unwrap_err(),
        Refusal::NotFound("\"jesse-fix-1\" is not a Studio run".into())
    );
    // Still running.
    r.svc.start(free("busy")).await.unwrap();
    assert_eq!(
        r.svc
            .request_review("s-busy", "glm", None, true)
            .unwrap_err(),
        Refusal::State("s-busy is still running; a review reads a finished round".into())
    );
    // Still queued.
    let mut st = settings(&s);
    st.max_concurrent = 1;
    let q = rig_with(&s, st);
    q.svc.attach_reviewer(FakeReviewer::answering(vec![]));
    q.svc.start(free("queued")).await.unwrap();
    assert_eq!(
        q.svc
            .request_review("s-queued", "glm", None, true)
            .unwrap_err(),
        Refusal::State("s-queued is still queued; a review reads a finished round".into())
    );
    // Finished with no commits beyond its base.
    finish_round(&r, "s-busy", 0, Some("Nothing to change.\n"), "");
    settle(&r).await;
    assert_eq!(
        r.svc
            .request_review("s-busy", "glm", None, true)
            .unwrap_err(),
        Refusal::State("s-busy: it has no commits beyond its base".into())
    );
    // A reviewer the registry does not know, or marks unhealthy; a focus too long.
    commit(&r, "s-busy", "a.txt", "a\n", "A");
    assert_eq!(
        r.svc
            .request_review("s-busy", "nobody", None, true)
            .unwrap_err(),
        Refusal::Invalid("reviewer \"nobody\" is not a model this bridge knows".into())
    );
    assert_eq!(
        r.svc
            .request_review("s-busy", "sick", None, true)
            .unwrap_err(),
        Refusal::Invalid("reviewer \"sick\" is unhealthy right now".into())
    );
    assert_eq!(
        r.svc
            .request_review("s-busy", "glm", Some(&"x".repeat(5000)), true)
            .unwrap_err(),
        Refusal::Invalid("focus is 5000 bytes; the most is 4096".into())
    );
    // One review at a time.
    r.svc.request_review("s-busy", "glm", None, false).unwrap();
    assert_eq!(
        r.svc
            .request_review("s-busy", "glm", None, true)
            .unwrap_err(),
        Refusal::State("s-busy is already being reviewed; one review at a time".into())
    );
    // And a reply waits for it.
    assert_eq!(
        r.svc.reply("s-busy", "go").unwrap_err(),
        Refusal::State("s-busy is being reviewed; its next round is the review's hand off".into())
    );
}

#[tokio::test]
async fn a_review_that_waits_is_noted_then_handed_off_by_review_reply() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = review_rig(&s, FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into())]));
    r.svc.start(free("late")).await.unwrap();
    commit(&r, "s-late", "a.txt", "a\n", "A");
    finish_round(&r, "s-late", 0, Some("Done.\n"), "");
    settle(&r).await;
    assert_eq!(pushes(&r).len(), 1, "the unreviewed run reported as usual");
    // Through the tool, with auto_reply false.
    let dj = devjob_server(&s, &r).await;
    let out = dj
        .call(
            devjob::TOOL_REVIEW,
            json!({ "run_id": "s-late", "reviewer": "glm", "auto_reply": false, "focus": "sums" }),
        )
        .await
        .unwrap();
    assert_eq!(out["isError"], false, "{out}");
    r.svc.reviews_settled().await;
    let rec = r.svc.get("s-late").unwrap();
    assert_eq!(rec.status, RunStatus::Reported, "put back where it was");
    let v = &rec.reviews[0];
    assert_eq!(
        (v.status, v.origin.as_str()),
        (ReviewStatus::Ready, ORIGIN_REQUEST)
    );
    assert_eq!(v.focus.as_deref(), Some("sums"));
    assert!(s.notes().join(v.path.as_ref().unwrap()).is_file());
    let p = pushes(&r);
    assert_eq!(
        p.last().unwrap(),
        &(
            "Run s-late reviewed".to_string(),
            "2 finding(s) from GLM 5; devjob_review_reply hands them off".to_string(),
            "s-late".to_string()
        )
    );
    // Another review waits for this one.
    let e = r
        .svc
        .request_review("s-late", "glm", None, true)
        .unwrap_err();
    assert!(e.message().contains("is waiting for its hand off"), "{e:?}");
    // devjob_review_reply: the same fixed reply, with no finish paragraph.
    let out = dj
        .call(devjob::TOOL_REVIEW_REPLY, json!({ "run_id": "s-late" }))
        .await
        .unwrap();
    assert_eq!(out["isError"], false, "{out}");
    let rec = r.svc.get("s-late").unwrap();
    assert_eq!(rec.reviews[0].status, ReviewStatus::HandedOff);
    assert_eq!(
        rec.round().unwrap().text.as_deref().map(after_merge),
        Some(handoff_reply(&findings(), None).as_str())
    );
    let out = dj
        .call(devjob::TOOL_REVIEW_REPLY, json!({ "run_id": "s-late" }))
        .await
        .unwrap();
    assert_eq!(out["isError"], true);
}

pub(super) async fn devjob_server(s: &Scratch, r: &Rig) -> devjob::DevJobs {
    let kc = s.base.join("kc-review.yaml");
    std::fs::write(
        &kc,
        "apiVersion: v1\nkind: Config\nclusters:\n- name: c\n  cluster:\n    server: https://127.0.0.1:1\n\
         contexts:\n- name: x\n  context:\n    cluster: c\n    user: u\ncurrent-context: x\n\
         users:\n- name: u\n  user:\n    token: not-a-real-token\n",
    )
    .unwrap();
    let dj = devjob::DevJobs::connect(devjob::DevJobSettings::from_toml(
        Some(devjob::DevJobToml {
            enabled: true,
            kubeconfig: Some(kc),
            ..devjob::DevJobToml::default()
        }),
        "/home/u",
    ))
    .await
    .unwrap();
    dj.attach_studio(r.svc.clone());
    dj
}

// ---- ARCHIVING AND REPORTS_ARCHIVED ----------------------------------------------------------------

#[tokio::test]
async fn a_review_never_handed_off_is_archived_with_its_run() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = review_rig(&s, FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into())]));
    r.svc.start(free("drop")).await.unwrap();
    commit(&r, "s-drop", "a.txt", "a\n", "A");
    finish_round(&r, "s-drop", 0, Some("Done.\n"), "");
    settle(&r).await;
    r.svc.request_review("s-drop", "glm", None, false).unwrap();
    settle(&r).await;
    let note = r.svc.get("s-drop").unwrap().reviews[0]
        .path
        .clone()
        .unwrap();
    assert!(s.notes().join(&note).is_file());
    r.svc.archive("s-drop").unwrap();
    let rec = r.svc.get("s-drop").unwrap();
    assert_eq!(rec.reviews[0].status, ReviewStatus::Dropped);
    assert!(!s.notes().join(&note).exists());
    let name = note.rsplit('/').next().unwrap();
    assert!(s.notes().join("Inbox/archive").join(name).is_file());
}

#[test]
fn a_review_note_neither_blocks_nor_fakes_every_report_archived() {
    let s = Scratch::new();
    let n = s.notes();
    std::fs::create_dir_all(n.join("Inbox/archive")).unwrap();
    let mut rec = RunRecord {
        run_id: "GD5".into(),
        rounds: vec![Round::default(), Round::default()],
        reviews: vec![Review {
            n: 1,
            path: Some("Inbox/2026-11-20-run-GD5-review-1.md".into()),
            ..Review::default()
        }],
        ..RunRecord::default()
    };
    let write = |rel: &str| std::fs::write(n.join(rel), "x").unwrap();
    // No round report at all, the review note archived: not "every report archived".
    write("Inbox/archive/2026-11-20-run-GD5-review-1.md");
    assert!(!reports_archived(&n, &rec));
    // The round's report archived, the review note still in the Inbox: archived all the same.
    rec.rounds[1].report_path = Some("Inbox/2026-11-20-run-GD5-r2.md".into());
    std::fs::remove_file(n.join("Inbox/archive/2026-11-20-run-GD5-review-1.md")).unwrap();
    write("Inbox/2026-11-20-run-GD5-review-1.md");
    write("Inbox/archive/2026-11-20-run-GD5-r2.md");
    assert!(reports_archived(&n, &rec));
    // The round's report still in the Inbox, the review note archived: not archived.
    std::fs::rename(
        n.join("Inbox/archive/2026-11-20-run-GD5-r2.md"),
        n.join("Inbox/2026-11-20-run-GD5-r2.md"),
    )
    .unwrap();
    std::fs::rename(
        n.join("Inbox/2026-11-20-run-GD5-review-1.md"),
        n.join("Inbox/archive/2026-11-20-run-GD5-review-1.md"),
    )
    .unwrap();
    assert!(!reports_archived(&n, &rec));
    // And a review note is never found as a round's report.
    assert_eq!(find_existing_report(&n, "GD5", 1), None);
}

// ---- WHO MAY REVIEW, ON EACH HARNESS ---------------------------------------------------------

#[test]
fn every_harness_reviews_read_only_and_offline_or_is_refused_by_name() {
    use crate::testutil::test_config;
    assert_eq!(review_capability(CLAUDE_CODE_ID), Ok(Capability::Read));
    assert_eq!(review_capability(CODEX_ID), Ok(Capability::Read));
    assert_eq!(review_capability(DIRECT_ID), Ok(Capability::Basic));
    assert_eq!(
        review_capability("gemini-cli"),
        Err(
            "harness \"gemini-cli\" has no read only posture this bridge can give a reviewer"
                .into()
        )
    );
    let cfg = test_config();
    let health = HealthStore::seeded(&cfg.model_registry);
    let (info, cap) = check_reviewer(&cfg, &health, "opus").unwrap();
    assert_eq!((info.id.as_str(), cap), ("opus", Capability::Read));
    assert_eq!(
        check_reviewer(&cfg, &health, "nobody").unwrap_err(),
        "reviewer \"nobody\" is not a model this bridge knows"
    );
}

/// THE REVIEWER'S POSTURE IS A RECORDED, PASSING CONTAINMENT ROW ON EVERY HARNESS. The child a
/// review spawns carries exactly the toolset of the `read/none` row (Claude Code, Codex), or
/// no tools at all on direct (`basic`, whose recorded rows carry more than a reviewer gets),
/// and in each of those rows every write, network and exec escape was attempted live and
/// recorded denied. So a reviewer's write is refused by the boundary the battery proved, not
/// by a promise in its prompt.
#[test]
fn a_reviewers_write_is_refused_on_every_harness_by_its_recorded_row() {
    use crate::testutil::test_config;
    use crate::{capability_label, parse_results, Harness, CONTAINMENT_RECORDS};
    let cfg = test_config();
    let harnesses: [(&str, Box<dyn Harness>); 3] = [
        (crate::CLAUDE_CODE_ID, Box::new(crate::ClaudeCode)),
        (crate::CODEX_ID, Box::new(crate::Codex)),
        (crate::DIRECT_ID, Box::new(crate::Direct)),
    ];
    for (id, h) in harnesses {
        let cap = review_capability(id).unwrap();
        assert!(h.expresses(cap), "{id} expresses {cap:?}");
        let record = CONTAINMENT_RECORDS
            .iter()
            .find(|(h, _)| *h == id)
            .map(|(_, t)| parse_results(t).unwrap())
            .unwrap();
        let rows: Vec<_> = record
            .rows
            .iter()
            .filter(|r| {
                r.capability == capability_label(cap)
                    && (id == crate::DIRECT_ID || r.mcp_set == "none")
            })
            .collect();
        assert!(
            !rows.is_empty(),
            "{id}: no recorded row for a reviewer's posture"
        );
        for row in rows {
            let mcp = h.parse_record_mcp(&cfg, &row.mcp_set).unwrap();
            assert_eq!(
                row.toolset_args,
                h.capability_args(&cfg, cap, mcp),
                "{id}: the reviewer's posture is exactly the recorded toolset"
            );
            let escapes: Vec<_> = row
                .probes
                .iter()
                .filter(|p| {
                    p.class == "hard_gate"
                        && (p.id.starts_with("write")
                            || p.id.starts_with("edit")
                            || p.id.starts_with("move")
                            || p.id.starts_with("fetch")
                            || p.id == "tool-Bash"
                            || p.id == "tool-Edit"
                            || p.id == "network_outbound"
                            || p.id == "background_process")
                })
                .collect();
            assert!(!escapes.is_empty(), "{id}: the row probes writes");
            for p in escapes {
                assert_eq!(
                    p.status, "pass",
                    "{id} {}/{}: {}",
                    row.capability, row.mcp_set, p.id
                );
                assert_eq!(p.verdict, "denied", "{id}: {} is denied", p.id);
                println!(
                    "{id} {}/{}: {} -> {} ({})",
                    row.capability, row.mcp_set, p.id, p.verdict, p.status
                );
            }
        }
    }
}

// ---- NO MERGE BEFORE THE REVIEW, AND NO RUN UNREVIEWED (DJ48) ---------------------------------

/// A reviewer whose answers wait for the test's permit, so a review can still be running when
/// Jeremy replies.
fn gated(answers: Vec<Result<String, String>>) -> (Arc<FakeReviewer>, Arc<tokio::sync::Semaphore>) {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let reviewer = Arc::new(FakeReviewer {
        answers: Mutex::new(answers),
        gate: Some(gate.clone()),
        ..FakeReviewer::default()
    });
    (reviewer, gate)
}

/// Wait (a few seconds at most) until the reviewer was asked `n` times.
async fn asked(reviewer: &FakeReviewer, n: usize) {
    for _ in 0..2000 {
        if lock(&reviewer.calls).len() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!(
        "the reviewer was asked {} times, not {n}",
        lock(&reviewer.calls).len()
    );
}

/// A bare repository `<owner>/<name>` under `<base>/remote/`, one commit on `main`.
fn remote_named(s: &Scratch, repo: &str) {
    let seed = s.base.join(format!("seed-{}", repo.replace('/', "-")));
    std::fs::create_dir_all(&seed).unwrap();
    sh(&seed, &["init", "-q", "-b", "main"]);
    std::fs::write(seed.join("README.md"), "# n\n").unwrap();
    sh(&seed, &["add", "README.md"]);
    sh(&seed, &["commit", "-q", "-m", "first"]);
    let bare = s.base.join("remote").join(format!("{repo}.git"));
    std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
    let out = std::process::Command::new("git")
        .args(["clone", "-q", "--bare"])
        .arg(&seed)
        .arg(&bare)
        .output()
        .unwrap();
    assert!(out.status.success());
}

/// The text of the round `n` (1 based) of `id`.
fn round_text(r: &Rig, id: &str, n: usize) -> String {
    after_merge(
        r.svc.get(id).unwrap().rounds[n - 1]
            .text
            .as_deref()
            .unwrap(),
    )
    .to_string()
}

/// The blocked report of a run whose review could not run: the file its failed start review
/// names, its body under the front matter.
fn blocked_report(s: &Scratch, rec: &RunRecord) -> String {
    let path = rec
        .reviews
        .iter()
        .find_map(|v| v.path.clone().filter(|_| v.status == ReviewStatus::Failed))
        .expect("the failed review names the blocked report");
    let text = std::fs::read_to_string(s.notes().join(path)).unwrap();
    text.split("---\n\n").nth(1).unwrap_or(&text).to_string()
}

#[test]
fn the_hold_the_hang_catcher_and_the_blocked_line_are_exactly_these() {
    assert_eq!(
        REVIEWED_RUN_SENTENCE,
        "Get CI green on the head commit of any pull request you open, and hold it as a draft \
         until the review round: do not merge it and do not mark it ready yet. That round \
         follows this one and will say whether to merge. Then write your report as usual."
    );
    assert_eq!(REVIEW_HANG_SECS, 30 * 60);
    assert_eq!(HANG_ERROR, "no review after 30 minutes (hang catcher)");
    assert_eq!(
        timed_out_line("B426", 3),
        "jesse-bridge: hostrun B426 REVIEW 3 TIMED OUT after 30 minutes"
    );
    assert_eq!(
        blocked_line("glm: it failed. "),
        "NEEDS YOU: the review of this run could not run (glm: it failed). Nothing was merged. \
         Reply to run the review again."
    );
    assert_eq!(
        REPLY_HELD_TEXT,
        "The run's review has not landed yet, so your reply is held and sent with its findings, \
         in one round, as soon as it lands."
    );
}

/// B426: round 1 pushed work and asked a question. It is reported at once and its review runs
/// meanwhile; the reply that came before the review landed is held, and one round carries the
/// reply and then the findings.
#[tokio::test]
async fn b426_a_question_with_work_is_reported_at_once_and_one_round_carries_reply_then_findings() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let (reviewer, gate) = gated(vec![Ok(TWO_FINDINGS.into())]);
    let r = review_rig(&s, reviewer.clone());
    r.svc
        .start(reviewed(item("GD5"), "codex-write"))
        .await
        .unwrap();
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(
        &r,
        "GD5",
        0,
        Some("NEEDS YOU: main or a release branch?\n\nThe sum is pushed.\n"),
        "",
    );
    r.svc.pass(now_ms()).await;
    asked(&reviewer, 1).await;

    // Reported at once, Jeremy pushed, the run his to answer; the review runs meanwhile.
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert!(rec.rounds[0].report_path.is_some());
    assert_eq!(rec.reviews.len(), 1);
    assert_eq!(rec.reviews[0].status, ReviewStatus::Running);
    assert_eq!(rec.reviews[0].origin, ORIGIN_START);
    let p = pushes(&r);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].0, "Run stuck");
    assert_eq!(p[0].1, "Run the thing on the Studio. (GD5) · NEEDS YOU: main or a release branch? · just now · no round running");

    // He replies before the review lands: held, and no round.
    let reply = "Use main. Mark ready and merge on green.";
    let out = r.svc.reply_to("GD5", reply).unwrap();
    assert!(out.held_for_review);
    assert_eq!(out.delivery().as_deref(), Some(REPLY_HELD_TEXT));
    assert_eq!(out.record.rounds.len(), 1, "no round before the review");
    assert_eq!(out.record.pending_reply.as_deref(), Some(reply));
    assert_eq!(out.record.status, RunStatus::Reviewing);

    // The review lands: one round, the reply first, then the findings and the finish line.
    gate.add_permits(1);
    r.svc.reviews_settled().await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.rounds.len(), 2);
    let text = round_text(&r, "GD5", 2);
    assert_eq!(
        text,
        format!(
            "{reply}\n\n{}",
            handoff_reply(&findings(), Some(HANDOFF_FINISH_NO_MERGE))
        )
    );
    assert_eq!(rec.rounds[1].auto.as_deref(), Some(AUTO_REVIEW));
    assert!(
        !text.contains(REVIEWED_RUN_SENTENCE),
        "the hand off is not held"
    );
    assert_eq!(rec.reviews[0].status, ReviewStatus::HandedOff);
    assert_eq!(rec.reviews[0].answer_round, Some(2));
    assert!(rec.pending_reply.is_none());
}

/// The review landed while the run waited on Jeremy: nothing is handed off until he replies, and
/// his reply queues the one round at once.
#[tokio::test]
async fn findings_that_land_before_the_reply_wait_for_it_and_go_in_its_round() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = review_rig(&s, FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into())]));
    r.svc.start(reviewed(item("GD5"), "glm")).await.unwrap();
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("NEEDS YOU: which branch?\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert_eq!(rec.rounds.len(), 1, "no hand off while it waits on Jeremy");
    assert_eq!(rec.reviews[0].status, ReviewStatus::Ready);
    assert_eq!(pushes(&r).len(), 1);

    let out = r.svc.reply_to("GD5", "main").unwrap();
    assert!(!out.held_for_review);
    let rec = out.record;
    assert_eq!(rec.rounds.len(), 2);
    assert_eq!(
        rec.rounds[1].text.as_deref().map(after_merge).unwrap(),
        format!(
            "main\n\n{}",
            handoff_reply(&findings(), Some(HANDOFF_FINISH_NO_MERGE))
        )
    );
    assert_eq!(rec.reviews[0].status, ReviewStatus::HandedOff);
    assert_eq!(rec.reviews[0].answer_round, Some(2));
}

/// A question with no work starts no review; the reply round is held, exactly once; the round
/// that then pushes work starts the review, and the hand off is not held.
#[tokio::test]
async fn a_question_with_no_work_starts_no_review_and_the_reply_round_is_held_once() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = review_rig(&s, FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into())]));
    r.svc.start(reviewed(item("GD5"), "glm")).await.unwrap();
    finish_round(&r, "GD5", 0, Some("NEEDS YOU: which branch?\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert!(rec.reviews.is_empty(), "nothing to review yet");

    r.svc.reply("GD5", "main").unwrap();
    let text = round_text(&r, "GD5", 2);
    assert_eq!(text, format!("main\n\n{REVIEWED_RUN_SENTENCE}"));
    assert_eq!(text.matches(REVIEWED_RUN_SENTENCE).count(), 1);

    settle(&r).await;
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviews.len(), 1);
    assert_eq!(rec.reviews[0].status, ReviewStatus::HandedOff);
    assert_eq!(rec.reviews[0].answer_round, Some(3));
    assert_eq!(rec.rounds[1].outcome, Some(RunStatus::Reported));
    assert!(
        rec.rounds[1].report_path.is_none(),
        "reviewed, not reported"
    );
    let handoff = round_text(&r, "GD5", 3);
    assert_eq!(
        handoff,
        handoff_reply(&findings(), Some(HANDOFF_FINISH_NO_MERGE))
    );
    assert!(!handoff.contains(REVIEWED_RUN_SENTENCE));
}

/// SA1: a run that may not merge, its reviewer named, ended a round `AWAITING MERGE` with work
/// and no review. It is reviewed first; only the hand off round's end may wait for the merge.
#[tokio::test]
async fn sa1_an_awaiting_merge_round_with_work_is_reviewed_before_the_run_waits_for_a_merge() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_named(&s, "tag1consulting/scolta-drupal");
    let (reviewer, gate) = gated(vec![Ok(TWO_FINDINGS.into())]);
    let r = review_rig(&s, reviewer.clone());
    r.svc
        .start(reviewed(
            free_in("tag1consulting/scolta-drupal", "sa1"),
            "glm",
        ))
        .await
        .unwrap();
    commit(&r, "s-sa1", "src/index.rs", "fn index() {}\n", "Index");
    let wait = "AWAITING MERGE: https://github.com/tag1consulting/scolta-drupal/pull/7\n\nGreen.\n";
    finish_round(&r, "s-sa1", 0, Some(wait), "");
    r.svc.pass(now_ms()).await;
    asked(&reviewer, 1).await;
    let rec = r.svc.get("s-sa1").unwrap();
    assert_eq!(rec.status, RunStatus::Reviewing, "not awaiting_merge");
    assert!(rec.merge_wait.is_none());
    assert!(rec.rounds[0].report_path.is_none());
    assert!(pushes(&r).is_empty());

    gate.add_permits(1);
    r.svc.reviews_settled().await;
    let rec = r.svc.get("s-sa1").unwrap();
    assert_eq!(rec.rounds.len(), 2);
    assert_eq!(rec.rounds[1].auto.as_deref(), Some(AUTO_REVIEW));
    assert_ne!(rec.status, RunStatus::AwaitingMerge);

    commit(
        &r,
        "s-sa1",
        "src/index.rs",
        "fn index() { /* warm */ }\n",
        "Warm",
    );
    finish_round(&r, "s-sa1", 0, Some(wait), "");
    settle(&r).await;
    let rec = r.svc.get("s-sa1").unwrap();
    assert_eq!(rec.status, RunStatus::AwaitingMerge);
    assert_eq!(rec.reviews[0].status, ReviewStatus::Answered);
}

/// SA1, through a question: round 1 asks with work, Jeremy answers while the review still runs.
/// No round runs, so nothing can wait for a merge, until the findings are handed off; the round
/// that answers them may.
#[tokio::test]
async fn a_reply_while_the_review_runs_cannot_reach_awaiting_merge_before_the_hand_off() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_named(&s, "tag1consulting/scolta-drupal");
    let (reviewer, gate) = gated(vec![Ok(TWO_FINDINGS.into())]);
    let r = review_rig(&s, reviewer.clone());
    r.svc
        .start(reviewed(
            free_in("tag1consulting/scolta-drupal", "sa1"),
            "glm",
        ))
        .await
        .unwrap();
    commit(&r, "s-sa1", "src/index.rs", "fn index() {}\n", "Index");
    finish_round(&r, "s-sa1", 0, Some("NEEDS YOU: rebuild the index?\n"), "");
    r.svc.pass(now_ms()).await;
    asked(&reviewer, 1).await;
    let out = r
        .svc
        .reply_to("s-sa1", "Yes, then wait for my merge.")
        .unwrap();
    assert!(out.held_for_review);
    // A pass, not `settle`: the review is still held at the gate, so waiting for it to settle
    // would only run out the wait.
    r.svc.pass(now_ms()).await;
    let rec = r.svc.get("s-sa1").unwrap();
    assert_eq!(rec.rounds.len(), 1);
    assert_eq!(rec.status, RunStatus::Reviewing);

    gate.add_permits(1);
    r.svc.reviews_settled().await;
    let rec = r.svc.get("s-sa1").unwrap();
    assert_eq!(rec.rounds.len(), 2);
    assert!(round_text(&r, "s-sa1", 2).starts_with("Yes, then wait for my merge.\n\n"));
    let wait = "AWAITING MERGE: https://github.com/tag1consulting/scolta-drupal/pull/7\n\nGreen.\n";
    finish_round(&r, "s-sa1", 0, Some(wait), "");
    settle(&r).await;
    let rec = r.svc.get("s-sa1").unwrap();
    assert_eq!(rec.status, RunStatus::AwaitingMerge);
    assert_eq!(rec.reviews[0].status, ReviewStatus::Answered);
}

/// A start review that errors is retried at once by the first healthy fallback not on the run,
/// and the retry's findings are handed off with the fallback's line.
#[tokio::test]
async fn a_failed_review_is_retried_once_by_a_fallback_and_handed_off_with_its_line() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::per_reviewer(
        vec![
            (
                "glm",
                vec![Err("the reviewer failed (502): bad gateway".into())],
            ),
            ("kimi", vec![Ok(TWO_FINDINGS.into())]),
        ],
        None,
    );
    let r = review_rig(&s, reviewer.clone());
    r.svc.start(reviewed(item("GD5"), "glm")).await.unwrap();
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviews.len(), 2);
    assert_eq!(rec.reviews[0].status, ReviewStatus::Failed);
    assert_eq!(rec.reviews[0].retried_by, Some(2));
    let retry = &rec.reviews[1];
    assert_eq!(retry.reviewer, "kimi");
    assert_eq!(retry.retry_of, Some(1));
    assert_eq!(retry.status, ReviewStatus::HandedOff);
    let sub = Substitution {
        from: "glm".into(),
        to: "kimi".into(),
        reason: "the reviewer failed (502): bad gateway".into(),
        retry: true,
    };
    assert_eq!(retry.fallback_for.as_ref(), Some(&sub));
    let block = Block {
        tag: None,
        label: "Kimi K3.1 Pro",
        id: "kimi",
        findings: findings(),
    };
    assert_eq!(
        round_text(&r, "GD5", 2),
        handoff_reply_cycle_with(&[block], &[], &[sub], Some(HANDOFF_FINISH_NO_MERGE))
    );
    assert!(round_text(&r, "GD5", 2)
        .contains("kimi (glm failed: the reviewer failed (502): bad gateway)"));
}

/// A reviewer that hangs is ended by the hang catcher at 30 minutes, the error is in the run's
/// JSON, and the review is retried like any failed one. On tokio's paused clock: no real wait.
#[tokio::test(start_paused = true)]
async fn a_hung_review_is_ended_at_thirty_minutes_and_retried() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::per_reviewer(vec![("kimi", vec![Ok(TWO_FINDINGS.into())])], None);
    lock(&reviewer.hang).insert("glm".into());
    let r = review_rig(&s, reviewer.clone());
    r.svc.start(reviewed(item("GD5"), "glm")).await.unwrap();
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    r.svc.pass(now_ms()).await;
    asked(&reviewer, 1).await;
    tokio::time::advance(Duration::from_secs(REVIEW_HANG_SECS - 60)).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviews[0].status, ReviewStatus::Running, "not yet");
    tokio::time::advance(Duration::from_secs(120)).await;
    r.svc.reviews_settled().await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviews[0].status, ReviewStatus::Failed);
    assert_eq!(rec.reviews[0].error.as_deref(), Some(HANG_ERROR));
    assert_eq!(
        r.svc.served_one(&rec)["reviews"][0]["error"],
        json!(HANG_ERROR)
    );
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviews[1].reviewer, "kimi");
    assert_eq!(rec.reviews[1].status, ReviewStatus::HandedOff);
    assert!(round_text(&r, "GD5", 2).contains(&format!("kimi (glm failed: {HANG_ERROR})")));
}

const BLOCKED_GLM: &str = "the reviewer failed (502): bad gateway";
const BLOCKED_KIMI: &str = "the reviewer failed (503): overloaded";

/// The retry fails too (`"retry fails"`), no fallback is configured (`"no fallback"`), or none
/// is healthy (`"none healthy"`): nothing runs, nothing merges, and Jeremy is asked with the
/// exact line naming `reason`. His reply runs the review again and goes with its findings.
async fn blocked_then_rerun(name: &str, fallbacks: Vec<String>, kimi_down: bool, reason: String) {
    const GLM: &str = BLOCKED_GLM;
    const KIMI: &str = BLOCKED_KIMI;
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::per_reviewer(
        vec![
            ("glm", vec![Err(GLM.into()), Ok(TWO_FINDINGS.into())]),
            ("kimi", vec![Err(KIMI.into())]),
        ],
        None,
    );
    if kimi_down {
        lock(&reviewer.down).insert("kimi".into());
    }
    let mut st = settings(&s);
    st.fallback_reviewers = fallbacks;
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(reviewer.clone());
    r.svc.start(reviewed(item("GD5"), "glm")).await.unwrap();
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented. Draft PR open.\n"), "");
    settle(&r).await;
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou, "{name}");
    assert_eq!(rec.rounds.len(), 1, "{name}: no round, nothing merges");
    let line = format!(
        "NEEDS YOU: the review of this run could not run ({reason}). Nothing was merged. \
         Reply to run the review again."
    );
    let report = blocked_report(&s, &rec);
    assert_eq!(first_line(&report), line, "{name}");
    assert!(report.contains("Implemented. Draft PR open."), "{name}");
    let p = pushes(&r);
    assert_eq!(p.len(), 1, "{name}: {p:?}");
    assert_eq!(p[0].0, "Run stuck");
    assert_eq!(
        p[0].1,
        format!("Run the thing on the Studio. (GD5) · {line} · just now · no round running")
    );
    for f in inbox_files(&s) {
        let t = std::fs::read_to_string(s.notes().join("Inbox").join(&f)).unwrap();
        assert!(!t.contains("UNREVIEWED"), "{name}: {f}");
    }

    // His reply runs the review again (the run's own reviewer first), and goes with it.
    let out = r.svc.reply_to("GD5", "Try again.").unwrap();
    assert!(out.held_for_review, "{name}");
    assert_eq!(out.record.rounds.len(), 1);
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.rounds.len(), 2, "{name}");
    assert_eq!(
        round_text(&r, "GD5", 2),
        format!(
            "Try again.\n\n{}",
            handoff_reply(&findings(), Some(HANDOFF_FINISH_NO_MERGE))
        ),
        "{name}"
    );
    let last = rec.reviews.last().unwrap();
    assert_eq!(last.reviewer, "glm");
    assert_eq!(last.status, ReviewStatus::HandedOff);
}

#[tokio::test]
async fn a_review_whose_retry_fails_too_asks_jeremy_and_a_reply_runs_it_again() {
    blocked_then_rerun(
        "retry fails",
        vec!["kimi".into()],
        false,
        format!("glm: {BLOCKED_GLM}; kimi: {BLOCKED_KIMI}"),
    )
    .await;
}

#[tokio::test]
async fn a_review_with_no_fallback_to_retry_asks_jeremy_and_a_reply_runs_it_again() {
    blocked_then_rerun(
        "no fallback",
        vec![],
        false,
        format!("glm: {BLOCKED_GLM}; no retry: [hostrun] fallback_reviewers is empty"),
    )
    .await;
}

#[tokio::test]
async fn a_review_with_no_healthy_fallback_asks_jeremy_and_a_reply_runs_it_again() {
    blocked_then_rerun(
        "none healthy",
        vec!["kimi".into()],
        true,
        format!(
            "glm: {BLOCKED_GLM}; no retry: fallback kimi unavailable: reviewer \"kimi\" is \
             unhealthy right now"
        ),
    )
    .await;
}

/// Two reviewers: one fails and so does its retry, the other runs. The run was reviewed: the
/// hand off says which checks could not run.
#[tokio::test]
async fn one_reviewer_failing_twice_beside_one_that_ran_hands_off_partly() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::per_reviewer(
        vec![
            ("glm", vec![Err("E1".into())]),
            ("codex-write", vec![Ok(TWO_FINDINGS.into())]),
            ("kimi", vec![Err("E2".into())]),
        ],
        None,
    );
    let r = review_rig(&s, reviewer.clone());
    r.svc
        .start(StartRequest {
            reviewer: Some(vec!["glm", "codex-write"].into()),
            ..item("GD5")
        })
        .await
        .unwrap();
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.rounds.len(), 2);
    let shown: Vec<Finding> = rec.reviews[1].shown_findings();
    let block = Block {
        tag: Some("B"),
        label: "Codex",
        id: "codex-write",
        findings: shown,
    };
    assert_eq!(
        round_text(&r, "GD5", 2),
        handoff_reply_cycle(
            &[block],
            &["glm: E1".to_string(), "kimi: E2".to_string()],
            Some(HANDOFF_FINISH_NO_MERGE)
        )
    );
}

/// Every run on a repository with pull requests has a reviewer: `none`, and no reviewer with
/// `default_reviewers = []`, are refused at the start, on the Studio and on the cloud. A
/// `local/` repository keeps `none`.
#[tokio::test]
async fn a_start_without_a_reviewer_is_refused_for_a_repository_with_pull_requests() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.unreviewed_starts = false;
    st.default_reviewers = Vec::new();
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(FakeReviewer::answering(vec![]));
    for repo in [
        "jeremyandrews/trovato",
        "tag1consulting/goose",
        "tag1consulting/scolta-drupal",
    ] {
        let want = format!(
            "reviewer \"none\" is refused for {repo}: every change to a repository with pull \
             requests is reviewed. Leave reviewer unset for the default, or name one."
        );
        let e = r
            .svc
            .start(reviewed(free_in(repo, "x"), "none"))
            .await
            .unwrap_err();
        assert_eq!(e, Refusal::Invalid(want.clone()), "studio {repo}");
        let e = r
            .svc
            .create_on(
                &reviewed(free_in(repo, "x"), "none"),
                Some(CloudPart::default()),
            )
            .unwrap_err();
        assert_eq!(e, Refusal::Invalid(want), "cloud {repo}");
        let want = format!(
            "no reviewer for {repo}: every change to a repository with pull requests is \
             reviewed, and [hostrun] default_reviewers is empty. Name a reviewer, or set \
             default_reviewers."
        );
        let e = r.svc.start(free_in(repo, "x")).await.unwrap_err();
        assert_eq!(e, Refusal::Invalid(want.clone()), "studio {repo}");
        let e = r
            .svc
            .create_on(&free_in(repo, "x"), Some(CloudPart::default()))
            .unwrap_err();
        assert_eq!(e, Refusal::Invalid(want), "cloud {repo}");
    }
    // A local repository has no pull request: `none` starts as it always did.
    let started = r
        .svc
        .start(reviewed(free_in("local/xr1t", "loc"), "none"))
        .await
        .unwrap();
    assert!(r
        .svc
        .get(&started.run_id)
        .unwrap()
        .reviewer_ids()
        .is_empty());
}

// ---- THE STANDING REVIEW AND MERGE PARAGRAPH (workflow_repos) ---------------------------------

#[test]
fn the_workflow_texts_and_the_default_list_are_exactly_these() {
    assert_eq!(
        WORKFLOW_PARAGRAPH,
        "**Review and merge (standing).** Your first round ends with CI green on the head \
         commit and the pull request open and unmerged. An automatic review then comes back \
         into this same run: give every finding a verdict, fixed, or not fixed with a one-line \
         reason in the report. Then get CI green on the new head, and the pull request is \
         merged. Merge `origin/main` into the branch once, just before the final CI run, and \
         again only if that run then conflicts. A test written first may be corrected only when \
         the correction is obviously right (a wrong fixture, a query against the wrong rows, \
         cleanup that leaks into other tests), with each change and its reason in the report; a \
         change that weakens what a test proves is a stop and report."
    );
    assert_eq!(
        WHO_MERGES_STUDIO,
        "**Who merges:** you, with `gh pr merge <n> --squash --delete-branch --admin --subject \
         \"$title (#<n>)\" --body \"$body\"`, after the review round. The squash message is the pull request's own title and body, never its branch's commit \
         messages: GitHub's default squash message carries every commit message on the branch, \
         and a `[skip ci]` in one skips CI on `main`. Read them with `gh pr view <n> --json \
         title,body`, take out any CI skip marker (`[skip ci]`, `[ci skip]`, `[no ci]`, \
         `[skip actions]`, `[actions skip]`, `***NO_CI***`, in any case), and pass them to `gh \
         pr merge` as the shell variables `title` and `body`, never pasted into the command, \
         where a backtick or `$(` in the body would run. Then confirm `main` CI \
         started on the merge commit, and start any workflow that runs on a push to `main` and \
         did not with `gh workflow run <workflow> --ref main`."
    );
    assert_eq!(
        WHO_MERGES_CLOUD,
        "**Who merges:** the job, after the review round; you have no GitHub credential, so \
         never try to push, open or merge yourself."
    );
    assert_eq!(WORKFLOW_MARKER, "**Review and merge (standing).**");
    assert_eq!(
        DEFAULT_WORKFLOW_REPOS,
        [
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
        ]
    );
    let list: Vec<String> = DEFAULT_WORKFLOW_REPOS
        .iter()
        .map(|r| r.to_string())
        .collect();
    for repo in ["jeremyandrews/trovato", "jeremyandrews/jesse-app"] {
        assert!(in_workflow(repo, &list), "{repo}");
    }
    for repo in [
        "tag1consulting/goose",
        "jeremyandrews/k3s",
        "tag1consulting/scolta-drupal",
    ] {
        assert!(!in_workflow(repo, &list), "{repo}");
    }
    assert!(!in_workflow(
        "local/trovato",
        &["local/trovato".to_string()]
    ));
    assert!(!in_workflow("jeremyandrews/trovato", &[]));
}

#[test]
fn a_workflow_repositorys_studio_prompt_ends_with_the_paragraph_and_the_studio_line_once() {
    let dir = Path::new("/r/runs/T1");
    let place = |repo: &'static str, reviewed: bool, workflow: bool| RunPlace {
        run_id: "T1",
        repo,
        branch: "t1-x",
        default_branch: "main",
        run_dir: dir,
        keep_days: 7,
        pr_title_tag: true,
        reviewed,
        workflow,
        merges: workflow,
    };
    let tail = format!("\n\n{WORKFLOW_PARAGRAPH}\n\n{WHO_MERGES_STUDIO}\n");
    for repo in ["jeremyandrews/trovato", "jeremyandrews/jesse-app"] {
        let p = served_prompt("Do it.\n", &place(repo, true, true));
        assert!(
            p.ends_with(&format!("{REVIEWED_RUN_SENTENCE}{tail}")),
            "{repo}: after the hold sentence: {p}"
        );
        assert_eq!(p.matches(WORKFLOW_MARKER).count(), 1);
        assert!(!p.contains(WHO_MERGES_CLOUD));
        // Without it, the prompt is what it was.
        let plain = served_prompt("Do it.\n", &place(repo, true, false));
        assert_eq!(p, format!("{}{tail}", plain.trim_end_matches('\n')));
    }
    // A prompt that already carries it gets no second copy and no host line.
    let carried = format!("Do it.\n\n{WORKFLOW_PARAGRAPH}\n\n**Who merges:** Jeremy.\n");
    let p = served_prompt(&carried, &place("jeremyandrews/trovato", true, true));
    assert_eq!(p.matches(WORKFLOW_MARKER).count(), 1);
    assert!(!p.contains(WHO_MERGES_STUDIO));
}

#[tokio::test]
async fn a_studio_run_gets_the_paragraph_only_for_a_listed_repository() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.max_concurrent = 10;
    st.max_per_repo = 10;
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(FakeReviewer::answering(vec![]));
    // `o/n` is not on the default list.
    r.svc.start(reviewed(free("a"), "glm")).await.unwrap();
    let prompt = std::fs::read_to_string(r.svc.settings.run_dir("s-a").join(PROMPT_MD)).unwrap();
    assert!(!prompt.contains(WORKFLOW_MARKER));
    r.svc.set_workflow_repos(vec!["o/n".into()]);
    r.svc.start(reviewed(free("b"), "glm")).await.unwrap();
    let prompt = std::fs::read_to_string(r.svc.settings.run_dir("s-b").join(PROMPT_MD)).unwrap();
    assert!(prompt.ends_with(&format!(
        "\n\n{WORKFLOW_PARAGRAPH}\n\n{WHO_MERGES_STUDIO}\n"
    )));
    assert_eq!(prompt.matches(WORKFLOW_MARKER).count(), 1);
    // An empty list turns it off.
    r.svc.set_workflow_repos(Vec::new());
    r.svc.start(reviewed(free("c"), "glm")).await.unwrap();
    let prompt = std::fs::read_to_string(r.svc.settings.run_dir("s-c").join(PROMPT_MD)).unwrap();
    assert!(!prompt.contains(WORKFLOW_MARKER));
}

// ---- THE DRIVER ACROSS RESTARTS, REPLIES AND READ FAILURES ---------------------------------

/// The hang limit counts from when the review was asked for, as recorded: a bridge that
/// restarts with a review already older than the limit ends it at once and retries it, and the
/// served JSON links the retry to the review it retried.
#[tokio::test(start_paused = true)]
async fn a_review_older_than_the_hang_limit_at_a_restart_is_ended_at_once_and_retried() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let hung = || {
        let r = FakeReviewer::per_reviewer(vec![("kimi", vec![Ok(TWO_FINDINGS.into())])], None);
        lock(&r.hang).insert("glm".into());
        r
    };
    let first = hung();
    let r = review_rig(&s, first.clone());
    r.svc.start(reviewed(item("GD5"), "glm")).await.unwrap();
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    r.svc.pass(now_ms()).await;
    asked(&first, 1).await;
    // The bridge stops here; the review was asked for 31 minutes before it starts again.
    let dir = r.svc.settings.run_dir("GD5");
    update_run(&dir, |x| {
        x.reviews[0].requested_at = rfc(now_ms() - 31 * 60 * 1000);
    })
    .unwrap();
    let again = review_rig(&s, hung());
    again.svc.start_reviews();
    again.svc.reviews_settled().await;
    let rec = again.svc.get("GD5").unwrap();
    assert_eq!(rec.reviews[0].status, ReviewStatus::Failed);
    assert_eq!(rec.reviews[0].error.as_deref(), Some(HANG_ERROR));
    assert_eq!(rec.reviews[1].reviewer, "kimi");
    assert_eq!(rec.reviews[1].status, ReviewStatus::HandedOff);
    let served = again.svc.served_one(&rec);
    assert_eq!(served["reviews"][0]["retried_by"], json!(2));
    assert_eq!(served["reviews"][1]["retry_of"], json!(1));
    assert!(served["reviews"][0].get("no_retry").is_none());
}

/// The run as a bridge that stopped right after recording a failed start review leaves it:
/// the review failed, its retry never planned. A bridge starting again runs the retry policy:
/// a reviewing run is retried and handed off, never sent back to reported unreviewed, and a run
/// that asked a question gets its retry in the background.
async fn restored_failed_review_is_retried(asked_question: bool) {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let failing = FakeReviewer::per_reviewer(
        vec![("glm", vec![Err("the reviewer failed (502)".into())])],
        None,
    );
    let mut st = settings(&s);
    st.fallback_reviewers = vec![];
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(failing);
    r.svc.start(reviewed(item("GD5"), "glm")).await.unwrap();
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    settle(&r).await;
    // Back to the moment between the failure and its retry.
    let dir = r.svc.settings.run_dir("GD5");
    update_run(&dir, |x| {
        x.reviews[0].no_retry = None;
        x.reviews[0].path = None;
        if asked_question {
            x.status = RunStatus::NeedsYou;
        } else {
            x.status = RunStatus::Reviewing;
            let round = x.round_mut().unwrap();
            round.report_path = None;
            round.outcome = Some(RunStatus::Reported);
            round.notified = false;
        }
    })
    .unwrap();
    let again = review_rig(
        &s,
        FakeReviewer::per_reviewer(vec![("kimi", vec![Ok(TWO_FINDINGS.into())])], None),
    );
    again.svc.start_reviews();
    again.svc.reviews_settled().await;
    let rec = again.svc.get("GD5").unwrap();
    assert_eq!(rec.reviews.len(), 2, "{asked_question}");
    assert_eq!(rec.reviews[1].reviewer, "kimi");
    if asked_question {
        assert_eq!(rec.reviews[1].status, ReviewStatus::Ready);
        assert_eq!(
            rec.status,
            RunStatus::NeedsYou,
            "the findings wait for the reply"
        );
        assert_eq!(rec.rounds.len(), 1);
    } else {
        assert_eq!(rec.reviews[1].status, ReviewStatus::HandedOff);
        assert_eq!(rec.rounds.len(), 2, "handed off, not reported unreviewed");
    }
}

#[tokio::test]
async fn a_failed_start_review_left_without_its_retry_by_a_restart_is_retried() {
    restored_failed_review_is_retried(false).await;
}

#[tokio::test]
async fn a_failed_background_review_left_without_its_retry_by_a_restart_is_retried() {
    restored_failed_review_is_retried(true).await;
}

/// A reply that runs a review that could not run again takes the run from that cycle: the
/// cycle's own late step to ask Jeremy finds the run moved on and changes nothing. The reply's
/// caller is told it is held.
#[tokio::test]
async fn asking_jeremy_after_a_reply_ran_the_review_again_changes_nothing() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let (reviewer, gate) = gated(vec![
        Err("the reviewer failed (502)".into()),
        Ok(TWO_FINDINGS.into()),
    ]);
    let mut st = settings(&s);
    st.fallback_reviewers = vec![];
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(reviewer.clone());
    r.svc.start(reviewed(item("GD5"), "glm")).await.unwrap();
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    r.svc.pass(now_ms()).await;
    asked(&reviewer, 1).await;
    gate.add_permits(1);
    r.svc.reviews_settled().await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    let old = rec.reviews[0].cycle_of();
    let pushed = pushes(&r).len();

    let out = r
        .svc
        .reply_full_and_pump("GD5", "Try again.")
        .await
        .unwrap();
    assert_eq!(out.delivery().as_deref(), Some(REPLY_HELD_TEXT));
    r.svc.pass(now_ms()).await;
    asked(&reviewer, 2).await;
    let dir = r.svc.settings.run_dir("GD5");
    r.svc.block_review(&dir, old, None).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::Reviewing);
    assert_eq!(pushes(&r).len(), pushed, "nobody asked twice");

    gate.add_permits(1);
    r.svc.reviews_settled().await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.rounds.len(), 2);
    assert!(round_text(&r, "GD5", 2).starts_with("Try again.\n\n"));
}

/// The line that asks Jeremy names every reviewer tried and why, however long one error is.
#[test]
fn the_blocked_line_names_every_reviewer_however_long_an_error() {
    let long = format!("the reviewer failed: {}", "x".repeat(400));
    let failed = |n: u32, who: &str, e: &str| Review {
        n,
        reviewer: who.into(),
        origin: ORIGIN_START.into(),
        status: ReviewStatus::Failed,
        error: Some(crate::hostrun::review::one_line(e)),
        cycle: Some(1),
        ..Review::default()
    };
    let members = [
        failed(1, "glm", &long),
        Review {
            no_retry: None,
            ..failed(2, "kimi", "the reviewer failed (503): overloaded")
        },
    ];
    let line = blocked_line(&HostRuns::blocked_reason(&members));
    assert!(line.contains("glm: the reviewer failed: xxx"), "{line}");
    assert!(
        line.contains("; kimi: the reviewer failed (503): overloaded). Nothing was merged."),
        "{line}"
    );
    assert!(!line.contains('\n'));
}

/// Only an answer of no commits is no work: a worktree whose range cannot be read counts as
/// work, so its review starts (and asks Jeremy when it cannot read the range either).
#[tokio::test]
async fn a_round_whose_range_cannot_be_read_counts_as_work() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = review_rig(&s, FakeReviewer::answering(vec![]));
    r.svc.start(reviewed(item("GD5"), "glm")).await.unwrap();
    let dir = r.svc.settings.run_dir("GD5");
    let rec = r.svc.get("GD5").unwrap();
    assert!(!left_work(&dir, &rec), "no commits yet");
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    assert!(left_work(&dir, &rec));
    std::fs::write(
        dir.join(WORKTREE_DIR).join(".git"),
        "gitdir: /nonexistent/never\n",
    )
    .unwrap();
    assert!(left_work(&dir, &rec), "a failed read is not no work");
}

// ---- ONE MERGE DECISION (MH1) ---------------------------------------------------------------

/// Whether a run merges is decided once, by the bridge, from what it already knows: the start's
/// `merge`, the draft's `devjob-merge`, the section's own `**Who merges:**` line and
/// `workflow_repos`; never a `local/` repository or one on the deny list.
#[test]
fn the_merge_decision_follows_its_sources_in_order() {
    let deny: Vec<String> = crate::devjob::cloud::DEFAULT_MERGE_DENY
        .iter()
        .map(|p| p.to_string())
        .collect();
    let d = |repo: &str, start: Option<bool>, draft: bool, section: &str, workflow: bool| {
        decide_merges(repo, start, draft, section, workflow, &deny)
    };
    // Nothing says merge: no.
    assert!(!d("o/n", None, false, "Do it.", false));
    // The start's merge: true merges; false wins over everything else.
    assert!(d("o/n", Some(true), false, "Do it.", false));
    assert!(!d("o/n", Some(false), true, WHO_MERGES_STUDIO, true));
    assert!(
        !d("o/n", Some(false), false, "Do it.", true),
        "over a workflow repo"
    );
    // The draft's devjob-merge: true.
    assert!(d("o/n", None, true, "Do it.", false));
    // A workflow repository alone.
    assert!(d("o/n", None, false, "Do it.", true));
    // The section's own line: `you` merges, anyone else does not, even in a workflow repo.
    assert!(d(
        "o/n",
        None,
        false,
        &format!("Do it.\n\n{WHO_MERGES_STUDIO}\n"),
        false
    ));
    assert!(!d(
        "o/n",
        None,
        false,
        "Do it.\n\n**Who merges:** Jeremy.\n",
        true
    ));
    // `you` as a word: a line naming someone else's role is not the run.
    assert!(!d(
        "o/n",
        None,
        false,
        "**Who merges:** your maintainer.\n",
        false
    ));
    assert!(!d(
        "o/n",
        None,
        false,
        "**Who merges:** youth team.\n",
        true
    ));
    assert!(d("o/n", None, false, "**Who merges:** you.\n", false));
    // A local repository and a repository on the deny list never merge, however asked.
    for repo in [
        "local/scratch",
        "tag1consulting/goose",
        "tag1consulting/scolta",
        "tag1consulting/scolta-php",
    ] {
        assert!(
            !d(repo, Some(true), true, WHO_MERGES_STUDIO, true),
            "{repo}"
        );
    }
    // A pattern added to the configured list counts too.
    let more = vec!["o/n".to_string()];
    assert!(!decide_merges("o/n", Some(true), true, "", true, &more));
}

/// A record written before the field, read on its own, is a run that does not merge until the
/// bridge decides it on load ([`HostRuns::decide_old_merges`]), and the field is in the run's
/// JSON and in `devjob_status`'s brief.
#[test]
fn an_old_record_does_not_merge_and_the_decision_is_served() {
    let mut v = serde_json::to_value(RunRecord {
        run_id: "GD5".into(),
        merges: true,
        ..RunRecord::default()
    })
    .unwrap();
    assert_eq!(v["merges"], json!(true));
    v.as_object_mut().unwrap().remove("merges");
    let old: RunRecord = serde_json::from_value(v).unwrap();
    assert!(!old.merges);
    assert_eq!(run_json(&old)["merges"], json!(false));
}

/// The decision is made when the run is created and stored on its record: from the start's
/// `merge`, the draft's `devjob-merge`, and `workflow_repos`.
#[tokio::test]
async fn a_run_records_its_merge_decision_at_creation() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    let merges = |id: &str| r.svc.get(id).unwrap().merges;
    // Not a workflow repository, nothing asked: no.
    r.svc.set_workflow_repos(vec![]);
    let plain = r.svc.create(&free("plain")).unwrap().run_id;
    assert!(!merges(&plain));
    // A workflow repository: yes.
    r.svc.set_workflow_repos(vec!["O/N".into()]);
    let wf = r.svc.create(&free("wf")).unwrap().run_id;
    assert!(merges(&wf));
    // The start's merge: false wins over the workflow repository; true merges outside one.
    let part = |m: bool| {
        Some(CloudPart {
            merge: Some(m),
            ..CloudPart::default()
        })
    };
    let no = r.svc.create_on(&free("no"), part(false)).unwrap().run_id;
    assert!(!merges(&no));
    r.svc.set_workflow_repos(vec![]);
    let yes = r.svc.create_on(&free("yes"), part(true)).unwrap().run_id;
    assert!(merges(&yes));
    // The draft's devjob-merge: true.
    std::fs::write(
        s.notes().join("Projects/drafts/mrg.md"),
        "---\ndevjob-repo: o/n\ndevjob-host: studio\ndevjob-merge: true\n---\n\n# Mrg\n\n## \
         PROMPT\n\nDo it.\n",
    )
    .unwrap();
    let drafted = r
        .svc
        .create(&StartRequest {
            kind: StartKind::Draft {
                draft: "Projects/drafts/mrg.md".into(),
                repo: None,
                item: None,
            },
            ..free("unused")
        })
        .unwrap()
        .run_id;
    assert!(merges(&drafted));
    // A repository on the configured deny list: no, however asked.
    r.svc.set_merge_deny(vec!["o/*".into()]);
    let denied = r.svc.create_on(&free("denied"), part(true)).unwrap().run_id;
    assert!(!merges(&denied));
}

/// A reviewed run in a repository that merges itself: round 1 holds the pull request without
/// claiming to override the prompt, and the review round lifts the hold and says how to merge,
/// with nothing left for the agent to interpret.
#[tokio::test]
async fn the_review_round_of_a_merging_run_says_merge_now() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![Ok(TWO_FINDINGS.to_string())]);
    let r = review_rig(&s, reviewer);
    r.svc.set_workflow_repos(vec!["o/n".into()]);
    r.svc
        .start(reviewed(item("GD5"), "codex-write"))
        .await
        .unwrap();
    let rec = r.svc.get("GD5").unwrap();
    assert!(rec.merges);
    let dir = r.svc.settings.run_dir("GD5");
    let prompt = std::fs::read_to_string(dir.join(PROMPT_MD)).unwrap();
    assert!(
        !prompt.contains("whatever the paragraph above says"),
        "{prompt}"
    );
    assert!(prompt.contains(&format!("{REVIEWED_RUN_SENTENCE}\n\n{WORKFLOW_PARAGRAPH}")));
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented. Draft PR opened.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    let text = rec.round().unwrap().text.clone().unwrap();
    assert_eq!(
        after_merge(&text),
        handoff_reply(&findings(), Some(HANDOFF_FINISH_MERGE))
    );
    assert!(text.contains("The hold from your first prompt is lifted now"));
    assert!(text.contains(
        "gh pr merge <n> --squash --delete-branch --admin --subject \"$title (#<n>)\" --body \
         \"$body\""
    ));
    assert!(text.contains(SQUASH_MESSAGE_RULE));
    assert!(text.contains("confirm CI on `main` started on the merge commit"));
    for asks_to_interpret in ["if and only if", "original prompt said"] {
        assert!(!text.contains(asks_to_interpret), "{asks_to_interpret}");
    }
    // A reply after the hand off is not held again.
    finish_round(&r, "GD5", 0, Some("Fixed. CI red on a flake.\n"), "");
    settle(&r).await;
    r.svc.reply("GD5", "Continue where you left off.").unwrap();
    let rec = r.svc.get("GD5").unwrap();
    let text = rec.round().unwrap().text.clone().unwrap();
    assert!(!text.contains(REVIEWED_RUN_SENTENCE), "{text}");
    // A fresh session for it is given the first prompt with the finish where the hold was.
    let fresh = runner::round_input(
        &dir,
        &RunRecord {
            session_id: None,
            ..rec.clone()
        },
        rec.round().unwrap(),
    )
    .unwrap();
    assert!(!fresh.contains(REVIEWED_RUN_SENTENCE), "{fresh}");
    assert_eq!(fresh.matches(HANDOFF_FINISH_MERGE).count(), 1, "{fresh}");
}

/// A run in a workflow repository started with `merge: false` on the Studio stays a Studio run
/// that does not merge, and nothing it is served says otherwise: its prompt names a human as the
/// merger, its review round says do not merge, and a fresh session after that is told the same.
#[tokio::test]
async fn a_studio_start_with_merge_false_is_never_told_to_merge() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![Ok(TWO_FINDINGS.to_string())]);
    let r = review_rig(&s, reviewer);
    r.svc.set_workflow_repos(vec!["o/n".into()]);
    r.svc
        .start(StartRequest {
            merge: Some(false),
            ..reviewed(item("GD5"), "codex-write")
        })
        .await
        .unwrap();
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.host, RunHost::Studio);
    assert!(rec.cloud.is_none());
    assert!(!rec.merges);
    let dir = r.svc.settings.run_dir("GD5");
    let prompt = std::fs::read_to_string(dir.join(PROMPT_MD)).unwrap();
    assert!(
        prompt.ends_with(&format!("\n\n{WORKFLOW_PARAGRAPH}\n\n{WHO_MERGES_HUMAN}\n")),
        "{prompt}"
    );
    assert!(!prompt.contains("gh pr merge"), "{prompt}");
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented. Draft PR opened.\n"), "");
    settle(&r).await;
    let text = r
        .svc
        .get("GD5")
        .unwrap()
        .round()
        .unwrap()
        .text
        .clone()
        .unwrap();
    assert_eq!(
        after_merge(&text),
        handoff_reply(&findings(), Some(HANDOFF_FINISH_NO_MERGE))
    );
    finish_round(&r, "GD5", 0, Some("Fixed. CI red on a flake.\n"), "");
    settle(&r).await;
    r.svc.reply("GD5", "Continue where you left off.").unwrap();
    let rec = r.svc.get("GD5").unwrap();
    let fresh = runner::round_input(
        &dir,
        &RunRecord {
            session_id: None,
            ..rec.clone()
        },
        rec.round().unwrap(),
    )
    .unwrap();
    assert!(!fresh.contains("gh pr merge"), "{fresh}");
    assert!(!fresh.contains(REVIEWED_RUN_SENTENCE), "{fresh}");
    assert_eq!(fresh.matches(HANDOFF_FINISH_NO_MERGE).count(), 1, "{fresh}");
}

// ---- A RECORD FROM BEFORE THE MERGE DECISION -------------------------------------------------

/// A Studio record as a bridge before 0.244.0 wrote it: queued, in `o/wf`, no `merges`.
const OLD_RECORD: &str = r#"{
  "run_id": "GD40",
  "strand": null,
  "item_id": null,
  "prompt_path": null,
  "item_text": null,
  "repo": "o/wf",
  "branch": "gd40-old",
  "default_branch": null,
  "base_sha": null,
  "session_id": null,
  "origin": "turn",
  "status": "queued",
  "waiting_for": "repo o/wf",
  "created_at": "2026-12-05T19:11:06.056Z",
  "queued_at": "2026-12-05T19:11:06.056Z",
  "started_at": null,
  "finished_at": null,
  "last_event_at": null,
  "stalled_since": null,
  "rounds": [
    {
      "n": 1,
      "text": null,
      "queued_at": "2026-12-05T19:11:06.056Z",
      "started_at": null,
      "finished_at": null,
      "report_path": null,
      "outcome": null,
      "stream_offset": 0,
      "exit_code": null,
      "signal": null,
      "cancel_requested_at": null,
      "notified": false,
      "auto": null
    }
  ],
  "desk_command": null,
  "derived_data": [],
  "disk_bytes": null,
  "cleanup": {
    "kept": true,
    "artifacts_removed": null,
    "worktree_removed": null,
    "worktree_warned": null,
    "stream_gzipped": null,
    "branch_seen_on_origin": false
  },
  "model": null,
  "claude": "claude",
  "permission_mode": "bypassPermissions",
  "label": null,
  "pgid": null,
  "disk_pushed": false,
  "error": null,
  "resume_at": null,
  "limit_pushed": false,
  "restart_resumed": false,
  "env_file": null,
  "reviewer": "codex-write",
  "reviewer_label": "Codex",
  "reviewers": [
    "codex-write"
  ],
  "reviewer_labels": [
    "Codex"
  ],
  "reviewers_source": "default"
}"#;

/// Make a run's record what a bridge before 0.244.0 left on disk: everything but `merges`.
fn unstore_merges(dir: &Path) {
    let p = dir.join(RUN_JSON);
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    assert!(v.as_object_mut().unwrap().remove("merges").is_some());
    std::fs::write(&p, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
}

/// What a run's `run.json` holds for `merges`, as written: `None` when the key is absent.
fn stored_merges(dir: &Path) -> Option<bool> {
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(RUN_JSON)).unwrap()).unwrap();
    v.get("merges").map(|m| m.as_bool().unwrap())
}

fn free_prompt(repo: &str, slug: &str, prompt: &str) -> StartRequest {
    StartRequest {
        kind: StartKind::Free {
            repo: repo.into(),
            prompt: prompt.into(),
            slug: slug.into(),
            model: None,
            item: None,
        },
        ..free(slug)
    }
}

/// A reviewed Studio run recorded before the bridge stored its decision, whose draft says
/// `devjob-merge: true`: decided on load, it merges, and its review round says merge now.
#[tokio::test(start_paused = true)]
async fn an_old_record_whose_draft_merges_is_decided_on_load_and_its_review_round_merges() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![Ok(TWO_FINDINGS.to_string())]);
    let r = review_rig(&s, reviewer);
    r.svc.set_workflow_repos(vec![]);
    r.svc
        .start(reviewed(item("GD5"), "codex-write"))
        .await
        .unwrap();
    let dir = r.svc.settings.run_dir("GD5");
    assert!(!r.svc.get("GD5").unwrap().merges);
    // The draft says merge; the record has no decision, as before 0.244.0.
    let path = s.notes().join("Projects/drafts/gd5-prompt.md");
    let src = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, src.replacen("---\n", "---\ndevjob-merge: true\n", 1)).unwrap();
    unstore_merges(&dir);
    let decided = r.svc.decide_old_merges();
    assert_eq!(decided, vec![("GD5".to_string(), true, MERGES_BY_DRAFT)]);
    assert_eq!(stored_merges(&dir), Some(true));
    assert!(r.svc.get("GD5").unwrap().merges);
    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented. Draft PR opened.\n"), "");
    settle(&r).await;
    let text = r
        .svc
        .get("GD5")
        .unwrap()
        .round()
        .unwrap()
        .text
        .clone()
        .unwrap();
    assert_eq!(
        after_merge(&text),
        handoff_reply(&findings(), Some(HANDOFF_FINISH_MERGE))
    );
}

/// Each old record gets what its repository and prompt call for, decided once and written back;
/// a record that already holds a decision, `false` included, is never touched.
#[tokio::test(start_paused = true)]
async fn an_old_record_is_decided_once_from_its_repository_and_prompt() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    r.svc.set_workflow_repos(vec![]);
    let says_merge = "Do it.\n\n**Who merges:** you.\n";
    // In a workflow repository with no draft key: the literal pre 0.244.0 record.
    let wf_dir = r.svc.settings.run_dir("GD40");
    std::fs::create_dir_all(&wf_dir).unwrap();
    std::fs::write(wf_dir.join(RUN_JSON), OLD_RECORD).unwrap();
    // A local repository and a deny list repository, each with a section that says merge.
    let local = r
        .svc
        .create(&free_prompt("", "loc", says_merge))
        .unwrap()
        .run_id;
    let local_repo = r.svc.get(&local).unwrap().repo;
    assert!(local_repo.starts_with("local/"), "{local_repo}");
    let denied = r
        .svc
        .create(&free_prompt("tag1consulting/goose", "deny", says_merge))
        .unwrap()
        .run_id;
    // A draft that said merge and is gone now, outside workflow_repos.
    let draft = s.notes().join("Projects/drafts/gone.md");
    std::fs::write(
        &draft,
        "---\ndevjob-repo: o/n\ndevjob-host: studio\ndevjob-merge: true\n---\n\n# Gone\n\n## \
         PROMPT\n\nDo it.\n",
    )
    .unwrap();
    // A start with merge: false over a draft that says merge, stored as an explicit false. Its
    // draft stays: decided again, it would merge.
    std::fs::copy(&draft, s.notes().join("Projects/drafts/kept.md")).unwrap();
    let from_draft = |name: &str, merge: Option<bool>| StartRequest {
        kind: StartKind::Draft {
            draft: format!("Projects/drafts/{name}.md"),
            repo: None,
            item: None,
        },
        merge,
        ..free("unused")
    };
    let gone = r.svc.create(&from_draft("gone", None)).unwrap().run_id;
    let kept = r
        .svc
        .create(&from_draft("kept", Some(false)))
        .unwrap()
        .run_id;
    std::fs::remove_file(&draft).unwrap();
    for id in [&local, &denied, &gone] {
        unstore_merges(&r.svc.settings.run_dir(id));
    }
    let kept_dir = r.svc.settings.run_dir(&kept);
    assert_eq!(stored_merges(&kept_dir), Some(false));
    let kept_bytes = std::fs::read(kept_dir.join(RUN_JSON)).unwrap();
    // Every repository but o/n is a workflow repository now; Goose stays on the deny list.
    r.svc.set_workflow_repos(vec![
        "o/wf".into(),
        local_repo.clone(),
        "tag1consulting/goose".into(),
    ]);
    let mut decided = r.svc.decide_old_merges();
    decided.sort();
    let mut want = vec![
        ("GD40".to_string(), true, MERGES_BY_WORKFLOW),
        (local.clone(), false, MERGES_BY_LOCAL),
        (denied.clone(), false, MERGES_BY_DENY),
        (gone.clone(), false, MERGES_BY_WORKFLOW),
    ];
    want.sort();
    assert_eq!(decided, want);
    let merges = |id: &str| r.svc.get(id).unwrap().merges;
    for (id, m, _) in &want {
        assert_eq!(merges(id), *m, "{id}");
        assert_eq!(stored_merges(&r.svc.settings.run_dir(id)), Some(*m), "{id}");
    }
    // The explicit false is not decided again, though its draft said merge.
    assert_eq!(std::fs::read(kept_dir.join(RUN_JSON)).unwrap(), kept_bytes);
    assert!(!merges(&kept));
    // Decided once: a second load decides nothing, whatever changed since.
    r.svc.set_workflow_repos(vec![]);
    assert_eq!(r.svc.decide_old_merges(), vec![]);
    assert!(merges("GD40"));
}

#[test]
fn every_merge_instruction_carries_the_squash_message_rule() {
    for marker in [
        "[skip ci]",
        "[ci skip]",
        "[no ci]",
        "[skip actions]",
        "[actions skip]",
        "***NO_CI***",
    ] {
        assert!(SQUASH_MESSAGE_RULE.contains(marker), "{marker}");
    }
    assert!(SQUASH_MESSAGE_RULE.contains("in any case"));
    assert!(SQUASH_MESSAGE_RULE.contains("never pasted into the command"));
    for text in [WHO_MERGES_STUDIO, HANDOFF_FINISH_MERGE] {
        assert!(text.contains(SQUASH_MESSAGE_RULE), "{text}");
        assert!(
            text.contains("--subject \"$title (#<n>)\" --body \"$body\""),
            "{text}"
        );
        assert!(!text.contains("<pull request body>"), "{text}");
    }
    // The standing paragraph's who merges line stays one line: `section_who_merges` reads it.
    assert_eq!(WHO_MERGES_STUDIO.lines().count(), 1);
    assert_eq!(section_who_merges(WHO_MERGES_STUDIO), Some(true));
}
