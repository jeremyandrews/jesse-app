//! A fallback reviewer (0.231.0): a reviewer that came from `[hostrun] default_reviewers` and is
//! unknown or unhealthy, at the start or when the review is about to run, is replaced by the
//! first of `[hostrun] fallback_reviewers` that can review and is not already on the run. A
//! reviewer the start, the draft or the request named is never replaced; `none` is still no
//! review; with no fallback that can review the run is unreviewed, naming every one tried. A
//! cloud run and `devjob_review` with no reviewer resolve the same way, and the run says what
//! happened: `reviewers_source: "fallback"`, `substituted`, and a first line
//! `REVIEWED BY FALLBACK:`.

use super::cloud_review::{ended, push_work};
use super::review::{commit, devjob_server, findings, pushes, settle, FakeReviewer, TWO_FINDINGS};
use super::reviewers::fallback_rig;
use super::*;
use crate::gateway::InProcessServer;
use crate::hostrun::review::*;

// ---- FIXTURES ------------------------------------------------------------------------------

const CODEX_DOWN: &str = "reviewer \"codex-write\" is unhealthy right now";

/// The body of round `i`'s Inbox report, after its front matter.
fn report_body(s: &Scratch, rec: &RunRecord, i: usize) -> String {
    let text = std::fs::read_to_string(s.notes().join(rec.rounds[i].report_path.as_ref().unwrap()))
        .unwrap();
    text.split("---\n\n").nth(1).unwrap().to_string()
}

fn sub(from: &str, to: &str, reason: &str) -> Substitution {
    Substitution {
        from: from.into(),
        to: to.into(),
        reason: reason.into(),
        retry: false,
    }
}

/// A fake reviewer with `down` unhealthy.
fn with_down(answers: Vec<Result<String, String>>, down: &[&str]) -> Arc<FakeReviewer> {
    let f = FakeReviewer::answering(answers);
    lock(&f.down).extend(down.iter().map(|d| d.to_string()));
    f
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// [`resolve_defaults`] against a registry where `up` can review and everything else is down.
fn resolve(defaults: &[&str], fallbacks: &[&str], up: &[&str]) -> DefaultPick<String> {
    resolve_defaults(
        &ids(defaults),
        &ids(fallbacks),
        |id| {
            if up.contains(&id) {
                Ok(id.to_string())
            } else {
                Err(format!("reviewer {id:?} is unhealthy right now"))
            }
        },
        |s: &String| s.as_str(),
    )
}

// ---- THE SETTING ---------------------------------------------------------------------------

#[test]
fn fallback_reviewers_is_kimi_unless_the_config_says_otherwise() {
    assert_eq!(DEFAULT_FALLBACK_REVIEWERS, ["kimi"]);
    let toml = |text: &str| -> HostRunSettings {
        let t: HostRunToml = toml::from_str(text).unwrap();
        HostRunSettings::from_toml(Some(t), "/home/u", "claude")
    };
    assert_eq!(toml("").fallback_reviewers, ["kimi"]);
    assert!(toml("fallback_reviewers = []\n")
        .fallback_reviewers
        .is_empty());
    assert_eq!(
        toml("fallback_reviewers = [\"glm\", \"kimi\"]\n").fallback_reviewers,
        ["glm", "kimi"]
    );
    let s = Scratch::new();
    let problems = |list: &str| {
        let mut st = toml(&format!("enabled = true\nfallback_reviewers = {list}\n"));
        st.root = s.root();
        st.local_checkout_root = s.base.join("checkouts");
        st.problems()
            .into_iter()
            .filter(|p| p.contains("fallback_reviewers"))
            .collect::<Vec<_>>()
    };
    assert!(problems("[]").is_empty());
    assert!(problems("[\"kimi\"]").is_empty());
    assert_eq!(
        problems("[\"kimi\", \"kimi\"]"),
        ["[hostrun] fallback_reviewers: reviewer \"kimi\" is named twice"]
    );
    assert_eq!(
        problems("[\"none\"]"),
        ["[hostrun] fallback_reviewers: write [] for no fallback, not \"none\""]
    );
}

// ---- THE RULE --------------------------------------------------------------------------------

#[test]
fn each_down_default_gets_its_own_fallback_never_a_duplicate_and_at_most_three() {
    // One down, its fallback up.
    let d = resolve(&["codex-write"], &["kimi"], &["kimi"]);
    assert_eq!(d.infos, ["kimi"]);
    assert_eq!(d.substituted, [sub("codex-write", "kimi", CODEX_DOWN)]);
    assert!(d.skipped.is_empty());
    // A healthy default keeps its place; the down one's fallback skips what is already on the
    // run, so `glm` is not taken twice.
    let d = resolve(&["codex-write", "glm"], &["glm", "kimi"], &["glm", "kimi"]);
    assert_eq!(d.infos, ["kimi", "glm"]);
    assert_eq!(d.substituted, [sub("codex-write", "kimi", CODEX_DOWN)]);
    // Two down: one fallback each, in order.
    let d = resolve(&["a", "b"], &["kimi", "glm"], &["kimi", "glm"]);
    assert_eq!(d.infos, ["kimi", "glm"]);
    assert_eq!(
        d.substituted
            .iter()
            .map(|x| x.to.as_str())
            .collect::<Vec<_>>(),
        ["kimi", "glm"]
    );
    // Two down and one fallback: the second has none, so the run is unreviewed, and both down
    // defaults are named, each with what became of the one fallback.
    let d = resolve(&["a", "b"], &["kimi"], &["kimi"]);
    assert!(d.infos.is_empty() && d.substituted.is_empty());
    assert_eq!(
        d.skipped,
        [
            Skipped {
                reviewer: "a".into(),
                reason: "reviewer \"a\" is unhealthy right now; fallback kimi could stand in, \
                         but not every down default had a fallback"
                    .into()
            },
            Skipped {
                reviewer: "b".into(),
                reason: "reviewer \"b\" is unhealthy right now; fallback kimi unavailable: it \
                         already stands in for default a"
                    .into()
            }
        ]
    );
    // A fallback that is a healthy default already reviews the run, and says so.
    let d = resolve(&["kimi", "b"], &["kimi"], &["kimi"]);
    assert_eq!(
        d.skipped,
        [Skipped {
            reviewer: "b".into(),
            reason: "reviewer \"b\" is unhealthy right now; fallback kimi unavailable: it \
                     already reviews this run"
                .into()
        }]
    );
    // No fallback configured: the reason is exactly what it always was.
    let d = resolve(&["codex-write"], &[], &[]);
    assert_eq!(
        d.skipped,
        [Skipped {
            reviewer: "codex-write".into(),
            reason: CODEX_DOWN.into()
        }]
    );
    // Default and fallback both down: both named.
    let d = resolve(&["codex-write"], &["kimi"], &[]);
    assert_eq!(
        d.skipped[0].line(),
        "default reviewer codex-write unavailable: reviewer \"codex-write\" is unhealthy right \
         now; fallback kimi unavailable: reviewer \"kimi\" is unhealthy right now"
    );
    // Never more than three, however the list reads.
    let d = resolve(&["a", "b", "c", "d"], &[], &["a", "b", "c", "d"]);
    assert_eq!(d.infos.len(), MAX_REVIEWERS);
    // The lines the report and the hand off carry.
    let one = [sub(
        "codex-write",
        "kimi",
        "reviewer \"codex-write\" is unhealthy right now.",
    )];
    assert_eq!(
        fallback_line(&one),
        "REVIEWED BY FALLBACK: kimi (default codex-write unavailable: reviewer \"codex-write\" \
         is unhealthy right now)"
    );
    assert_eq!(
        ensure_fallback("REVIEWED BY FALLBACK: whatever\n\nDone.\n", &one),
        format!("{}\n\nDone.\n", fallback_line(&one))
    );
    assert_eq!(
        FALLBACK_TEXT,
        "One check of your work was made by a stand in for a model that could not make it: \
         {line}. Make the first line of your report REVIEWED BY FALLBACK: followed by exactly \
         that, then report as usual."
    );
}

// ---- AT THE START --------------------------------------------------------------------------

#[tokio::test]
async fn a_default_down_at_the_start_is_reviewed_by_kimi_and_the_report_says_so() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = with_down(vec![Ok(TWO_FINDINGS.into())], &["codex-write"]);
    let r = fallback_rig(&s, reviewer.clone(), &["codex-write"], &["kimi"]);
    r.svc.start(item("GD5")).await.unwrap();
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviewers, ["kimi"]);
    assert_eq!(rec.reviewer.as_deref(), Some("kimi"));
    assert_eq!(rec.reviewer_label.as_deref(), Some("Kimi K3.1 Pro"));
    assert_eq!(rec.reviewers_source.as_deref(), Some(SOURCE_FALLBACK));
    assert!(rec.reviewers_skipped.is_empty());
    let want = sub("codex-write", "kimi", CODEX_DOWN);
    assert_eq!(rec.substituted, std::slice::from_ref(&want));
    // A reviewed run like any other: draft, no merge, a further round follows.
    let dir = r.svc.settings.run_dir("GD5");
    let prompt = std::fs::read_to_string(dir.join(PROMPT_MD)).unwrap();
    assert!(prompt.ends_with(&format!("\n\n{REVIEWED_RUN_SENTENCE}\n")));

    commit(&r, "GD5", "src/calc.rs", "fn sum() {}\n", "Add the sum");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    let calls = lock(&reviewer.calls).clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].reviewer, "kimi");
    let rec = r.svc.get("GD5").unwrap();
    let v = &rec.reviews[0];
    assert_eq!(
        (v.reviewer.as_str(), v.status),
        ("kimi", ReviewStatus::HandedOff)
    );
    assert_eq!(v.fallback_for, Some(want.clone()));
    // The hand off tells the session what its first line is.
    let blocks = [Block {
        tag: None,
        label: "Kimi K3.1 Pro",
        id: "kimi",
        findings: findings(),
    }];
    let text = handoff_reply_cycle_with(
        &blocks,
        &[],
        std::slice::from_ref(&want),
        Some(HANDOFF_FINISH_NO_MERGE),
    );
    assert_eq!(
        rec.round().unwrap().text.as_deref().map(after_merge),
        Some(text.as_str())
    );
    assert!(text.contains(&FALLBACK_TEXT.replace("{line}", &want.line())));

    // The answering round: the session forgot the line, the bridge puts it first.
    finish_round(
        &r,
        "GD5",
        0,
        Some("Done.\n\n| id | verdict | reason |\n|---|---|---|\n| F1 | accept | real |\n"),
        "",
    );
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::Reported);
    assert_eq!(rec.reviews.len(), 1, "one cycle");
    assert_eq!(rec.rounds.len(), 2, "one answering round");
    let first = "REVIEWED BY FALLBACK: kimi (default codex-write unavailable: reviewer \
                 \"codex-write\" is unhealthy right now)";
    let body = report_body(&s, &rec, 1);
    assert!(body.starts_with(&format!("{first}\n\nDone.\n")), "{body}");
    let p = pushes(&r);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].1, first);

    // What the routes and tools serve, and what the app decodes.
    let served = r.svc.served_one(&rec);
    assert_eq!(served["reviewers_source"], "fallback");
    assert_eq!(served["reviewers"], json!(["kimi"]));
    assert_eq!(served["reviewer"], "kimi");
    assert_eq!(served["reviewer_label"], "Kimi K3.1 Pro");
    assert_eq!(
        served["substituted"],
        json!([{ "from": "codex-write", "to": "kimi", "reason": CODEX_DOWN }])
    );
    pin_app_fixture(&s, "studio-run-fallback-served.json", &served);
    // A run with no substitution serves no `substituted`, so every earlier fixture holds.
    assert!(run_json(&RunRecord::default()).get("substituted").is_none());
}

#[tokio::test]
async fn a_named_reviewer_that_is_down_is_refused_and_none_is_no_review() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = with_down(vec![], &["codex-write"]);
    let r = fallback_rig(&s, reviewer.clone(), &["codex-write"], &["kimi"]);
    let e = r
        .svc
        .start(StartRequest {
            reviewer: Some("codex-write".into()),
            ..free("named")
        })
        .await
        .unwrap_err();
    assert_eq!(e, Refusal::Invalid(CODEX_DOWN.into()));
    // The draft's `devjob-reviewer:` is as explicit as the start's.
    let body = format!("## PROMPT\n{SECTION}");
    std::fs::write(
        s.notes().join("Projects/drafts/gd5-prompt.md"),
        draft(
            "GD5",
            &format!("{STUDIO}devjob-reviewer: codex-write\n"),
            &body,
        ),
    )
    .unwrap();
    assert_eq!(
        r.svc.start(item("GD5")).await.unwrap_err().message(),
        CODEX_DOWN
    );
    // `none` is no review, fallback or not.
    r.svc
        .start(StartRequest {
            reviewer: Some("none".into()),
            ..free("off")
        })
        .await
        .unwrap();
    let rec = r.svc.get("s-off").unwrap();
    assert!(rec.reviewers.is_empty() && rec.substituted.is_empty());
    assert_eq!(rec.reviewers_source.as_deref(), Some(SOURCE_NONE));
    commit(&r, "s-off", "a.txt", "a\n", "A");
    finish_round(&r, "s-off", 0, Some("Merged.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("s-off").unwrap();
    assert!(rec.reviews.is_empty() && lock(&reviewer.calls).is_empty());
    assert!(report_body(&s, &rec, 0).starts_with("Merged.\n"));
}

/// The first line of the report of a run whose review could not run, `why` its reason.
fn blocked(why: &str) -> String {
    format!(
        "NEEDS YOU: the review of this run could not run ({why}). Nothing was merged. Reply to \
         run the review again."
    )
}

/// The blocked report's body: the file the failed start review names.
fn blocked_body(s: &Scratch, rec: &RunRecord) -> String {
    let rel = rec.reviews[0].path.clone().unwrap();
    let text = std::fs::read_to_string(s.notes().join(rel)).unwrap();
    text.split("---\n\n").nth(1).unwrap().to_string()
}

#[tokio::test]
async fn an_empty_fallback_list_and_a_down_fallback_ask_jeremy_naming_each() {
    // `fallback_reviewers = []`: the default is still the run's reviewer, and still down.
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = with_down(vec![], &["codex-write"]);
    let r = fallback_rig(&s, reviewer.clone(), &["codex-write"], &[]);
    r.svc.start(item("GD5")).await.unwrap();
    commit(&r, "GD5", "a.txt", "a\n", "A");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert_eq!(rec.rounds.len(), 1, "nothing runs unreviewed");
    assert!(rec.substituted.is_empty());
    assert_eq!(rec.reviewers_source.as_deref(), Some(SOURCE_DEFAULT));
    assert!(blocked_body(&s, &rec).starts_with(&format!(
        "{}\n\nImplemented.\n",
        blocked(&format!(
            "codex-write: {CODEX_DOWN}; no retry: [hostrun] fallback_reviewers is empty"
        ))
    )));

    // Default and fallback both down: the line names both, and nothing is merged.
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = with_down(vec![], &["codex-write", "kimi"]);
    let r = fallback_rig(&s, reviewer.clone(), &["codex-write"], &["kimi"]);
    assert_eq!(
        r.svc.start(item("GD5")).await.unwrap().status,
        RunStatus::Running
    );
    commit(&r, "GD5", "a.txt", "a\n", "A");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert_eq!(rec.rounds.len(), 1);
    assert!(lock(&reviewer.calls).is_empty());
    let body = blocked_body(&s, &rec);
    assert!(
        body.starts_with(&blocked(
            "codex-write: default reviewer codex-write unavailable: reviewer \"codex-write\" is \
             unhealthy right now; fallback kimi unavailable: reviewer \"kimi\" is unhealthy \
             right now; no retry: fallback kimi unavailable: reviewer \"kimi\" is unhealthy \
             right now"
        )),
        "{body}"
    );
}

#[tokio::test]
async fn two_defaults_one_down_get_one_substitute_and_no_duplicate_in_one_cycle() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::per_reviewer(
        vec![
            ("kimi", vec![Ok(TWO_FINDINGS.into())]),
            ("glm", vec![Ok(TWO_FINDINGS.into())]),
        ],
        Some(2),
    );
    lock(&reviewer.down).insert("codex-write".into());
    // `glm` is both a default and the first fallback: it is not taken twice.
    let r = fallback_rig(
        &s,
        reviewer.clone(),
        &["codex-write", "glm"],
        &["glm", "kimi"],
    );
    r.svc.start(item("GD5")).await.unwrap();
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviewers, ["kimi", "glm"]);
    assert_eq!(rec.reviewer.as_deref(), Some("kimi"));
    assert_eq!(rec.reviewer_label.as_deref(), Some("Kimi K3.1 Pro + GLM 5"));
    assert_eq!(rec.substituted, [sub("codex-write", "kimi", CODEX_DOWN)]);
    commit(&r, "GD5", "src/calc.rs", "a\n", "Add calc");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviews.len(), 2);
    assert!(rec.reviews.iter().all(|v| v.cycle_of() == 1));
    assert_eq!(lock(&reviewer.calls).len(), 2);
    finish_round(&r, "GD5", 0, Some("Done.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.rounds.len(), 2, "one answering round for both");
    assert!(report_body(&s, &rec, 1).starts_with(
        "REVIEWED BY FALLBACK: kimi (default codex-write unavailable: reviewer \"codex-write\" \
         is unhealthy right now)\n\nDone.\n"
    ));
    assert_eq!(pushes(&r).len(), 1);
}

// ---- AT REVIEW TIME --------------------------------------------------------------------------

#[tokio::test]
async fn a_default_healthy_at_the_start_and_down_at_review_time_is_replaced_then() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![Ok(TWO_FINDINGS.into())]);
    let r = fallback_rig(&s, reviewer.clone(), &["codex-write"], &["kimi"]);
    r.svc.start(item("GD5")).await.unwrap();
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviewers, ["codex-write"]);
    assert_eq!(rec.reviewers_source.as_deref(), Some(SOURCE_DEFAULT));
    // Codex goes down while the run works.
    lock(&reviewer.down).insert("codex-write".into());
    commit(&r, "GD5", "src/calc.rs", "a\n", "Add calc");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    let calls = lock(&reviewer.calls).clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].reviewer, "kimi");
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.reviewers, ["kimi"]);
    assert_eq!(rec.reviewer.as_deref(), Some("kimi"));
    assert_eq!(rec.reviewer_label.as_deref(), Some("Kimi K3.1 Pro"));
    assert_eq!(rec.reviewers_source.as_deref(), Some(SOURCE_FALLBACK));
    assert_eq!(rec.substituted, [sub("codex-write", "kimi", CODEX_DOWN)]);
    assert_eq!(rec.reviews.len(), 1);
    assert_eq!(rec.reviews[0].reviewer, "kimi");
    assert_eq!(rec.reviews[0].reviewer_label, "Kimi K3.1 Pro");
    assert_eq!(rec.reviews[0].status, ReviewStatus::HandedOff);
    finish_round(&r, "GD5", 0, Some("Done.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert!(report_body(&s, &rec, 1).starts_with(
        "REVIEWED BY FALLBACK: kimi (default codex-write unavailable: reviewer \"codex-write\" \
         is unhealthy right now)\n\nDone.\n"
    ));
    // A named reviewer that goes down at review time is not replaced: it fails as before.
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = FakeReviewer::answering(vec![]);
    let r = fallback_rig(&s, reviewer.clone(), &["codex-write"], &["kimi"]);
    r.svc
        .start(StartRequest {
            reviewer: Some("codex-write".into()),
            ..item("GD5")
        })
        .await
        .unwrap();
    lock(&reviewer.down).insert("codex-write".into());
    commit(&r, "GD5", "a.txt", "a\n", "A");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert!(rec.substituted.is_empty(), "not replaced before it ran");
    assert_eq!(rec.reviews[0].status, ReviewStatus::Failed);
    assert_eq!(rec.reviews[0].error.as_deref(), Some(CODEX_DOWN));
    // Its failure is retried once by the fallback, which had nothing to say here: Jeremy is
    // asked, and nothing is handed off unreviewed.
    let calls = lock(&reviewer.calls).clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].reviewer, "kimi");
    assert_eq!(rec.reviews[1].retry_of, Some(1));
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert_eq!(rec.rounds.len(), 1);
}

#[tokio::test]
async fn a_fallback_that_fails_names_the_default_it_stood_in_for() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    // At review time, no fallback can stand in: the review fails naming both.
    let reviewer = FakeReviewer::answering(vec![]);
    let r = fallback_rig(&s, reviewer.clone(), &["codex-write"], &["kimi"]);
    r.svc.start(item("GD5")).await.unwrap();
    lock(&reviewer.down).extend(["codex-write".to_string(), "kimi".to_string()]);
    commit(&r, "GD5", "a.txt", "a\n", "A");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    assert!(lock(&reviewer.calls).is_empty());
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert!(
        blocked_body(&s, &rec).starts_with(&blocked(
            "codex-write: default reviewer codex-write unavailable: reviewer \"codex-write\" is \
             unhealthy right now; fallback kimi unavailable: reviewer \"kimi\" is unhealthy \
             right now; no retry: fallback kimi unavailable: reviewer \"kimi\" is unhealthy \
             right now"
        )),
        "{}",
        blocked_body(&s, &rec)
    );

    // The fallback was picked and then its own review failed: both are named, and a review
    // a fallback made is not retried again.
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = with_down(
        vec![Err("the reviewer failed (502)".into())],
        &["codex-write"],
    );
    let r = fallback_rig(&s, reviewer.clone(), &["codex-write"], &["kimi"]);
    r.svc.start(item("GD5")).await.unwrap();
    commit(&r, "GD5", "a.txt", "a\n", "A");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    assert_eq!(rec.rounds.len(), 1, "nothing handed off");
    assert_eq!(rec.reviews.len(), 1, "never a second review");
    assert_eq!(rec.status, RunStatus::NeedsYou);
    assert!(
        blocked_body(&s, &rec).starts_with(&blocked(&format!(
            "codex-write: default reviewer unavailable: {CODEX_DOWN}; kimi: the reviewer \
             failed (502)"
        ))),
        "{}",
        blocked_body(&s, &rec)
    );
}

#[tokio::test]
async fn the_leak_check_looks_for_the_fallback_by_id_and_label() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = with_down(vec![Ok(TWO_FINDINGS.into())], &["codex-write"]);
    let r = fallback_rig(&s, reviewer.clone(), &["codex-write"], &["kimi"]);
    r.svc.start(item("GD5")).await.unwrap();
    commit(&r, "GD5", "src/calc.rs", "a\n", "Add calc");
    finish_round(&r, "GD5", 0, Some("Implemented.\n"), "");
    settle(&r).await;
    let terms = leak_terms_all(&r.svc.get("GD5").unwrap().reviews);
    assert!(terms.contains(&"kimi".to_string()));
    assert!(terms.contains(&"Kimi K3.1 Pro".to_string()));
    // The default it stood in for is named in the hand off, so it is looked for too.
    assert!(terms.contains(&"codex-write".to_string()));
    let head = commit(
        &r,
        "GD5",
        "src/calc.rs",
        "b\n",
        "Fix the bound Kimi K3.1 Pro found in place of codex-write",
    );
    finish_round(&r, "GD5", 0, Some("Done.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("GD5").unwrap();
    let body = report_body(&s, &rec, 1);
    // The fallback line stays first; the leak follows it.
    let mut lines = body.lines().filter(|l| !l.is_empty());
    assert!(lines.next().unwrap().starts_with(FALLBACK_PREFIX), "{body}");
    assert_eq!(
        lines.next().unwrap(),
        format!(
            "{REVIEW_LEAK_PREFIX} commit {} message: kimi, Kimi K3.1 Pro, codex-write",
            &head[..7]
        )
    );
}

// ---- THE CLOUD, AND AFTER THE FACT -------------------------------------------------------------

#[tokio::test]
async fn a_cloud_run_substitutes_exactly_as_a_studio_run() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = with_down(vec![Ok(TWO_FINDINGS.into())], &["codex-write"]);
    let r = fallback_rig(&s, reviewer.clone(), &["codex-write"], &["kimi"]);
    let id = r
        .svc
        .create_on(
            &free_in("o/n", "calc"),
            Some(CloudPart {
                merge: Some(true),
                ..CloudPart::default()
            }),
        )
        .unwrap()
        .run_id;
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.host, RunHost::Cloud);
    assert_eq!(rec.reviewer_ids(), ["kimi"]);
    assert_eq!(rec.reviewers_source.as_deref(), Some(SOURCE_FALLBACK));
    assert_eq!(rec.substituted, [sub("codex-write", "kimi", CODEX_DOWN)]);
    // The Studio's start of the same request resolves the same.
    r.svc.start(free("studio")).await.unwrap();
    let studio = r.svc.get("s-studio").unwrap();
    assert_eq!(
        (studio.reviewers.clone(), studio.substituted.clone()),
        (rec.reviewers.clone(), rec.substituted.clone())
    );
    // Its Job pushes, the fallback reads the pushed branch, and the answer's report says so.
    let taken = r.svc.take_for_cloud(&s.notes()).unwrap();
    assert_eq!(taken.run_id, id);
    r.svc.note_job(&id, "job-1", "jesse/calc").unwrap();
    push_work(
        &s,
        "jesse/calc",
        "src/calc.rs",
        "fn sum() {}\n",
        "Add the sum",
        Some(1),
    );
    let rec = r
        .svc
        .cloud_ended(&ended(
            "job-1",
            RunStatus::Reported,
            "Inbox/x-run-s-calc.md",
        ))
        .unwrap();
    assert_eq!(rec.status, RunStatus::Reviewing);
    settle(&r).await;
    let calls = lock(&reviewer.calls).clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].reviewer, "kimi");
    r.svc.take_for_cloud(&s.notes()).unwrap();
    r.svc.note_job(&id, "job-2", "jesse/calc").unwrap();
    push_work(
        &s,
        "jesse/calc",
        "src/calc.rs",
        "fn sum() { 1 }\n",
        "Sum all",
        Some(1),
    );
    let (report, leaks) = r
        .svc
        .cloud_report_marks(
            "job-2",
            "Done.\n".into(),
            RunStatus::Reported,
            Some("https://github.com/o/n/pull/1"),
        )
        .await;
    assert!(leaks.is_empty(), "{leaks:?}");
    assert!(
        report.starts_with(
            "REVIEWED BY FALLBACK: kimi (default codex-write unavailable: reviewer \
             \"codex-write\" is unhealthy right now)\n\nDone.\n"
        ),
        "{report}"
    );
}

#[tokio::test]
async fn devjob_review_with_no_reviewer_takes_the_defaults_and_their_fallback() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let reviewer = with_down(
        vec![Ok(TWO_FINDINGS.into()), Ok(TWO_FINDINGS.into())],
        &["codex-write"],
    );
    // A run that shipped unreviewed (one from before DJ48, when a run could start with no
    // reviewer), reviewed after the fact.
    let mut st = settings(&s);
    st.default_reviewers = vec![];
    st.fallback_reviewers = vec![];
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(reviewer.clone());
    r.svc.start(free("old")).await.unwrap();
    commit(&r, "s-old", "a.txt", "a\n", "A");
    finish_round(&r, "s-old", 0, Some("Merged.\n"), "");
    settle(&r).await;
    assert!(r.svc.get("s-old").unwrap().reviews.is_empty());
    let mut st = settings(&s);
    st.default_reviewers = vec!["codex-write".into()];
    st.fallback_reviewers = vec![];
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(reviewer.clone());
    // With no fallback, nothing named and the default down is refused, by name.
    assert_eq!(
        r.svc.request_review("s-old", "", None, true).unwrap_err(),
        Refusal::Invalid(format!(
            "default reviewer codex-write unavailable: {CODEX_DOWN}"
        ))
    );

    let mut st = settings(&s);
    st.default_reviewers = vec!["codex-write".into()];
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(reviewer.clone());
    let rec = r.svc.request_review("s-old", "", None, true).unwrap();
    assert_eq!(rec.status, RunStatus::Reviewing);
    let v = rec.reviews.last().unwrap();
    assert_eq!(
        (v.reviewer.as_str(), v.origin.as_str()),
        ("kimi", ORIGIN_REQUEST)
    );
    assert_eq!(v.fallback_for, Some(sub("codex-write", "kimi", CODEX_DOWN)));
    assert_eq!(rec.substituted, [sub("codex-write", "kimi", CODEX_DOWN)]);
    // The run's own reviewers are untouched: it was never a reviewed run.
    assert!(rec.reviewers.is_empty());
    r.svc.start_reviews();
    r.svc.reviews_settled().await;
    assert_eq!(lock(&reviewer.calls).last().unwrap().reviewer, "kimi");
    finish_round(&r, "s-old", 0, Some("Checked.\n"), "");
    settle(&r).await;
    let rec = r.svc.get("s-old").unwrap();
    let last = rec.rounds.len() - 1;
    assert!(
        report_body(&s, &rec, last).starts_with(
            "REVIEWED BY FALLBACK: kimi (default codex-write unavailable: reviewer \
             \"codex-write\" is unhealthy right now)\n\nChecked.\n"
        ),
        "{}",
        report_body(&s, &rec, last)
    );

    // The tool, with no reviewer at all, takes the same path.
    commit(&r, "s-old", "b.txt", "b\n", "B");
    let dj = devjob_server(&s, &r).await;
    let out = dj
        .call(devjob::TOOL_REVIEW, json!({ "run_id": "s-old" }))
        .await
        .unwrap();
    assert_ne!(out["isError"], true, "{out}");
    let rec = r.svc.get("s-old").unwrap();
    assert_eq!(rec.reviews.last().unwrap().reviewer, "kimi");
}
