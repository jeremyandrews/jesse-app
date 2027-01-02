//! The author (DJ44): a Studio run is written by Claude, Codex or Kimi, and an `any` run
//! overflows to Codex or Kimi while Claude is held. The agents are fakes ([`FakeAuthors`],
//! [`AuthorReviewer`]): nothing here calls Codex, Claude or Fireworks. The queue, the records,
//! the job files and the pushes are real. No test sleeps: every clock is a value the test passes.

use super::*;
use crate::hostrun::author::*;
use crate::hostrun::pace::*;
use crate::quota::{QuotaScopeId, QuotaSnapshot, QuotaSource, QuotaWindow};

const KIMI_KEY: &str = "fw-test-key-never-on-disk";
const GEMINI_KEY: &str = "gemini-test-key-never-on-disk";
const HOUR: u64 = 3_600_000;

/// The registry as the reviewers see it: Codex on the Codex harness, Kimi and Claude on Claude
/// Code. Any of them can be marked down.
#[derive(Default)]
struct AuthorReviewer {
    down: Mutex<HashSet<String>>,
    /// Every reviewer a review was dispatched to.
    calls: Mutex<Vec<String>>,
}

impl AuthorReviewer {
    fn down(&self, id: &str) {
        lock(&self.down).insert(id.to_string());
    }
    fn up(&self, id: &str) {
        lock(&self.down).remove(id);
    }
}

impl Reviewer for AuthorReviewer {
    fn check(&self, id: &str) -> Result<ReviewerInfo, String> {
        if lock(&self.down).contains(id) {
            return Err(format!("reviewer {id:?} is unhealthy right now"));
        }
        let (label, harness) = match id {
            "codex-write" => ("Codex", "codex"),
            "kimi" => ("Kimi K3.1 Pro", "claude-code"),
            "opus" => ("Claude Opus", "claude-code"),
            "gemini-pro" => ("Gemini 4 Neon", "antigravity"),
            _ => return Err(format!("reviewer {id:?} is not a model this bridge knows")),
        };
        Ok(ReviewerInfo {
            id: id.to_string(),
            label: label.to_string(),
            harness: harness.to_string(),
        })
    }

    fn review(
        &self,
        call: ReviewCall,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
        lock(&self.calls).push(call.reviewer.clone());
        Box::pin(async { Err("no review in these tests".to_string()) })
    }
}

/// Launch material for both agents, and Kimi's key.
struct FakeAuthors;

impl Authors for FakeAuthors {
    fn kit(&self, a: Author) -> Result<AuthorKit, String> {
        match a {
            Author::Codex => Ok(AuthorKit {
                launch: AuthorLaunch {
                    program: "/bin/echo".into(),
                    model: Some("gpt-test".into()),
                    args: vec!["-c".into(), "model=\"gpt-test\"".into()],
                    codex_login_home: Some("/nonexistent/.codex".into()),
                    ..AuthorLaunch::default()
                },
                token: None,
            }),
            Author::Kimi => Ok(AuthorKit {
                launch: AuthorLaunch {
                    program: "/bin/echo".into(),
                    model: Some("kimi-test".into()),
                    base_url: Some("https://fw.example/inference".into()),
                    ..AuthorLaunch::default()
                },
                token: Some(KIMI_KEY.into()),
            }),
            Author::Antigravity => Ok(AuthorKit {
                launch: AuthorLaunch {
                    program: "/bin/echo".into(),
                    model: Some("gemini-test".into()),
                    args: vec!["high".into()],
                    base_url: Some("https://gemini.example".into()),
                    ..AuthorLaunch::default()
                },
                token: Some(GEMINI_KEY.into()),
            }),
            Author::Claude => Err("claude needs no kit".into()),
        }
    }
}

/// The Studio's account, as the usage store shows it: `five` percent of the five hour window,
/// fresh, resetting at `reset`.
struct ShownUsage {
    five: Mutex<f64>,
    reset: u64,
}

impl UsageReader for ShownUsage {
    fn latest(&self) -> Option<QuotaSnapshot> {
        let mut s = QuotaSnapshot::new(
            QuotaScopeId::ClaudeSubscription,
            now_ms() as i64,
            QuotaSource::Fetched,
        );
        s.windows = vec![QuotaWindow {
            id: FIVE_HOUR.into(),
            label: "5 hour".into(),
            used_percent: *lock(&self.five),
            resets_at_ms: Some(self.reset as i64),
            status: None,
        }];
        Some(s)
    }
    fn refresh(
        &self,
        _now_ms: u64,
    ) -> Pin<Box<dyn Future<Output = Result<QuotaSnapshot, String>> + Send + '_>> {
        let s = self.latest();
        Box::pin(async move { s.ok_or_else(|| "no usage".to_string()) })
    }
}

/// A rig with room for three runs on `o/n`, the fake registry and both agents attached.
fn author_rig(s: &Scratch) -> (Rig, Arc<AuthorReviewer>) {
    vault_fixture(s);
    remote_fixture(s);
    let mut st = settings(s);
    st.max_per_repo = 3;
    let r = rig_with(s, st);
    let reviewer = Arc::new(AuthorReviewer::default());
    r.svc.attach_reviewer(reviewer.clone());
    r.svc.attach_authors(Arc::new(FakeAuthors));
    (r, reviewer)
}

/// Pacing holds the Studio's Claude account: 90% of its five hour window.
fn pace(r: &Rig) -> u64 {
    let reset = now_ms() + 2 * HOUR;
    r.svc.attach_usage(
        PaceAccount::Studio,
        Arc::new(ShownUsage {
            five: Mutex::new(90.0),
            reset,
        }),
    );
    reset
}

/// A run paused for the usage limit holds Claude: `GD5`, on Claude.
async fn pause_claude(r: &Rig) {
    r.svc.start(item("GD5")).await.unwrap();
    let reset_secs = now_ms() / 1000 + 2 * 3600;
    let stream = LIMIT_FIXTURE.replace(&FIXTURE_RESET_SECS.to_string(), &reset_secs.to_string());
    finish_round(r, "GD5", 1, None, &stream);
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("GD5").unwrap().status, RunStatus::Paused);
}

fn started_pushes(r: &Rig) -> Vec<(String, String, String)> {
    lock(&r.rec.pushes)
        .iter()
        .filter(|p| p.0.starts_with("Run started on"))
        .cloned()
        .collect()
}

#[tokio::test(start_paused = true)]
async fn any_overflows_to_codex_while_claude_is_paused() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    pause_claude(&r).await;
    let b = r.svc.start(free("b")).await.unwrap();
    assert_eq!(b.status, RunStatus::Running, "{b:?}");
    let rec = r.svc.get("s-b").unwrap();
    assert_eq!(rec.author, Some(Author::Codex));
    assert_eq!(rec.fixed_author(), Some(Author::Codex));
    assert_eq!(rec.author_model().as_deref(), Some("gpt-test"));
    assert_eq!(
        rec.overflow.as_deref(),
        Some("Claude is paused for the usage limit")
    );
    let pushes = started_pushes(&r);
    assert_eq!(
        pushes,
        vec![(
            "Run started on Codex".to_string(),
            "s-b started on Codex (gpt-test): Claude is paused for the usage limit".to_string(),
            "s-b".to_string()
        )]
    );
    // The Runs JSON and devjob_list name the author and the model.
    let row = run_json(&rec);
    assert_eq!(row["agent"], "any");
    assert_eq!(row["author"], "codex");
    assert_eq!(row["author_model"], "gpt-test");
    // The paused Claude run stays Claude's.
    let gd5 = r.svc.get("GD5").unwrap();
    assert_eq!(gd5.author, None);
    assert_eq!(gd5.fixed_author(), Some(Author::Claude));
}

#[tokio::test(start_paused = true)]
async fn any_overflows_to_codex_while_claude_is_paced() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    pace(&r);
    let a = r.svc.start(free("a")).await.unwrap();
    assert_eq!(a.status, RunStatus::Running);
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.author, Some(Author::Codex));
    let why = rec.overflow.clone().unwrap();
    assert!(
        why.starts_with("Claude is paced (five_hour at 90%) until "),
        "{why}"
    );
    assert_eq!(started_pushes(&r).len(), 1);
    assert!(started_pushes(&r)[0].1.contains("Claude is paced"));
}

#[tokio::test(start_paused = true)]
async fn codex_unhealthy_falls_through_to_kimi_whose_key_reaches_the_job_only() {
    let s = Scratch::new();
    let (r, reviewer) = author_rig(&s);
    reviewer.down("codex-write");
    pace(&r);
    r.svc.start(free("a")).await.unwrap();
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.status, RunStatus::Running);
    assert_eq!(rec.author, Some(Author::Kimi));
    let launch = rec.author_launch.clone().unwrap();
    assert_eq!(
        launch.base_url.as_deref(),
        Some("https://fw.example/inference")
    );
    assert_eq!(launch.model.as_deref(), Some("kimi-test"));
    assert_eq!(started_pushes(&r)[0].0, "Run started on Kimi");
    // The key went to launchd and stayed nowhere: not the record, not the job file.
    let dir = r.svc.settings.run_dir("s-a");
    let run_json = std::fs::read_to_string(dir.join(RUN_JSON)).unwrap();
    assert!(!run_json.contains(KIMI_KEY));
    let plist = std::fs::read_to_string(dir.join(JOB_PLIST)).unwrap();
    assert!(!plist.contains(KIMI_KEY), "{plist}");
    assert!(!plist.contains(AUTHOR_TOKEN_ENV), "{plist}");
}

#[tokio::test(start_paused = true)]
async fn with_every_overflow_agent_unhealthy_an_any_run_waits_as_today() {
    let s = Scratch::new();
    let (r, reviewer) = author_rig(&s);
    reviewer.down("codex-write");
    reviewer.down("kimi");
    let reset = pace(&r);
    let a = r.svc.start(free("a")).await.unwrap();
    assert_eq!(a.status, RunStatus::Queued);
    assert_eq!(a.waiting_for.as_deref(), Some(WAITING_PACING));
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.resume_at, Some(rfc(reset)));
    assert_eq!(rec.author, None);
    assert_eq!(rec.fixed_author(), None, "not started, so not fixed");
    assert!(started_pushes(&r).is_empty());
    assert!(lock(&r.launcher.bootstrapped).is_empty());
    // And while the reactive hold stands too: it waits for the limit.
    let s2 = Scratch::new();
    let (r2, reviewer2) = author_rig(&s2);
    reviewer2.down("codex-write");
    reviewer2.down("kimi");
    pause_claude(&r2).await;
    let b = r2.svc.start(free("b")).await.unwrap();
    assert_eq!(b.waiting_for.as_deref(), Some("limit"));
}

#[tokio::test(start_paused = true)]
async fn without_author_agents_attached_nothing_overflows() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.max_per_repo = 3;
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(Arc::new(AuthorReviewer::default()));
    pace(&r);
    let a = r.svc.start(free("a")).await.unwrap();
    assert_eq!(a.waiting_for.as_deref(), Some(WAITING_PACING));
    let e = r
        .svc
        .start_as(free("b"), None, Some(AgentChoice::Codex))
        .await
        .unwrap_err();
    assert!(e.message().contains("no author agents"), "{}", e.message());
}

#[tokio::test(start_paused = true)]
async fn claude_never_overflows() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    pace(&r);
    let a = r
        .svc
        .start_as(free("a"), None, Some(AgentChoice::Claude))
        .await
        .unwrap();
    assert_eq!(a.status, RunStatus::Queued);
    assert_eq!(a.waiting_for.as_deref(), Some(WAITING_PACING));
    // A draft's `devjob-agent: claude` does the same.
    std::fs::write(
        s.notes().join("Projects/drafts/stay.md"),
        "---\ndevjob-repo: o/n\ndevjob-agent: claude # keep it on Claude\n---\n\n# Stay\n\n## PROMPT\n\nStay on Claude.\n",
    )
    .unwrap();
    let d = r
        .svc
        .start(StartRequest {
            kind: StartKind::Draft {
                draft: "Projects/drafts/stay.md".into(),
                repo: None,
                item: None,
            },
            origin: "app".into(),
            again: false,
            reviewer: None,
            review_focus: None,
            priority: None,
            merge: None,
        })
        .await
        .unwrap();
    assert_eq!(d.waiting_for.as_deref(), Some(WAITING_PACING));
    assert_eq!(
        r.svc.get(&d.run_id).unwrap().agent,
        Some(AgentChoice::Claude)
    );
    for _ in 0..3 {
        r.svc.pass(now_ms()).await;
    }
    assert!(lock(&r.launcher.bootstrapped).is_empty());
    assert!(started_pushes(&r).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_started_any_run_returns_to_claude_and_a_paused_claude_run_resumes_on_claude() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    let usage = Arc::new(ShownUsage {
        five: Mutex::new(90.0),
        reset: now_ms() + 2 * HOUR,
    });
    r.svc.attach_usage(PaceAccount::Studio, usage.clone());
    r.svc.start(free("a")).await.unwrap();
    assert_eq!(r.svc.get("s-a").unwrap().author, Some(Author::Codex));
    finish_round(&r, "s-a", 0, Some("NEEDS YOU: which name?\n"), "");
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-a").unwrap().status, RunStatus::NeedsYou);
    // Claude is no longer held: the `any` run's next round is Claude's (DJ57).
    *lock(&usage.five) = 10.0;
    r.svc.reply("s-a", "Call it Ada.").unwrap();
    r.svc.pass(now_ms()).await;
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.status, RunStatus::Running);
    assert_eq!(rec.rounds.len(), 2);
    assert_eq!(rec.author, None);
    assert_eq!(rec.rounds[0].author, Some(Author::Codex));
    assert_eq!(rec.rounds[1].author, Some(Author::Claude));
    assert_eq!(rec.author_model(), None);
    assert_eq!(
        started_pushes(&r).len(),
        1,
        "\"Run started on\" once, at the first start"
    );
    // A Claude run that gets paused stays on Claude when it resumes, overflow agents healthy.
    let s2 = Scratch::new();
    let (r2, _) = author_rig(&s2);
    pause_claude(&r2).await;
    let reset = ms_of(r2.svc.get("GD5").unwrap().resume_at.as_deref().unwrap()).unwrap();
    r2.svc.pass(reset + 1000).await;
    let gd5 = r2.svc.get("GD5").unwrap();
    assert_eq!(gd5.status, RunStatus::Running);
    assert_eq!(gd5.rounds.len(), 2);
    assert_eq!(gd5.author, None);
    assert_eq!(gd5.fixed_author(), Some(Author::Claude));
}

#[tokio::test(start_paused = true)]
async fn a_codex_or_kimi_round_never_pauses_the_studio_for_claudes_limit() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    r.svc
        .start_as(free("a"), None, Some(AgentChoice::Codex))
        .await
        .unwrap();
    let stream = LIMIT_FIXTURE.to_string();
    finish_round(&r, "s-a", 1, Some("NEEDS YOU: stuck\n"), &stream);
    r.svc.pass(now_ms()).await;
    let rec = r.svc.get("s-a").unwrap();
    assert_ne!(rec.status, RunStatus::Paused);
    assert_eq!(r.svc.list_json()["counts"]["paused"], 0);
}

#[tokio::test(start_paused = true)]
async fn the_author_is_never_its_own_reviewer() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    // Default reviewers apply: Codex reviews by default.
    let svc_settings = &r.svc.settings;
    assert!(
        svc_settings.default_reviewers.is_empty(),
        "the rig has none"
    );
    // Naming the author as reviewer is refused, by name.
    let mut req = free("a");
    req.reviewer = Some(crate::hostrun::review::ReviewerArg::One(
        "codex-write".into(),
    ));
    let e = r
        .svc
        .start_as(req, None, Some(AgentChoice::Codex))
        .await
        .unwrap_err();
    assert!(
        e.message()
            .contains("is Codex, the run's own author: an author never reviews its own run"),
        "{}",
        e.message()
    );
    let mut req = free("k");
    req.reviewer = Some(crate::hostrun::review::ReviewerArg::One("kimi".into()));
    let e = r
        .svc
        .start_as(req, None, Some(AgentChoice::Kimi))
        .await
        .unwrap_err();
    assert!(e.message().contains("is Kimi"), "{}", e.message());

    // An `any` run that names Codex as its reviewer overflows to Kimi, not Codex.
    pace(&r);
    let mut req = free("b");
    req.reviewer = Some(crate::hostrun::review::ReviewerArg::One(
        "codex-write".into(),
    ));
    r.svc.start(req).await.unwrap();
    let b = r.svc.get("s-b").unwrap();
    assert_eq!(b.author, Some(Author::Kimi));
    assert_eq!(b.reviewer_ids(), vec!["codex-write".to_string()]);
}

#[tokio::test(start_paused = true)]
async fn default_reviewers_stand_aside_for_the_author() {
    // Codex authored while Claude is held: Kimi reviews in Codex's place.
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.max_per_repo = 3;
    st.default_reviewers = vec!["codex-write".into()];
    let r = rig_with(&s, st.clone());
    r.svc.attach_reviewer(Arc::new(AuthorReviewer::default()));
    r.svc.attach_authors(Arc::new(FakeAuthors));
    pace(&r);
    r.svc.start(free("a")).await.unwrap();
    let a = r.svc.get("s-a").unwrap();
    assert_eq!(a.author, Some(Author::Codex));
    assert_eq!(a.reviewer_ids(), vec!["kimi".to_string()]);
    assert_eq!(a.substituted.len(), 1);
    assert_eq!(a.substituted[0].from, "codex-write");
    assert!(a.substituted[0]
        .reason
        .contains("never reviews its own run"));
    // The served prompt still says the run is reviewed.
    let prompt = std::fs::read_to_string(r.svc.settings.run_dir("s-a").join(PROMPT_MD)).unwrap();
    assert!(
        prompt.contains("hold it as a draft until the review round"),
        "{prompt}"
    );

    // Codex asked for while Claude is free: Claude reviews.
    let s2 = Scratch::new();
    vault_fixture(&s2);
    remote_fixture(&s2);
    let mut st2 = settings(&s2);
    st2.default_reviewers = vec!["codex-write".into()];
    let r2 = rig_with(&s2, st2);
    r2.svc.attach_reviewer(Arc::new(AuthorReviewer::default()));
    r2.svc.attach_authors(Arc::new(FakeAuthors));
    r2.svc
        .start_as(free("c"), None, Some(AgentChoice::Codex))
        .await
        .unwrap();
    let c = r2.svc.get("s-c").unwrap();
    assert_eq!(c.status, RunStatus::Running);
    assert_eq!(c.reviewer_ids(), vec!["opus".to_string()]);
    // A Kimi run keeps Codex as its reviewer.
    r2.svc
        .start_as(free("k"), None, Some(AgentChoice::Kimi))
        .await
        .unwrap();
    let k = r2.svc.get("s-k").unwrap();
    assert_eq!(
        k.fixed_author(),
        Some(Author::Kimi),
        "fixed at the start, before it runs"
    );
    assert_eq!(k.reviewer_ids(), vec!["codex-write".to_string()]);
    assert!(k.substituted.is_empty());
}

/// An author whose run's only reviewer is its own model, with nobody to stand in: the reviewer
/// stays on the run, so the run is still reviewed. Its review fails without running (an author
/// never reviews its own run), the fallback is tried, and with none the run asks Jeremy: the
/// work is never handed on unreviewed.
#[tokio::test]
async fn an_author_with_nobody_to_stand_in_keeps_the_run_reviewed_and_asks_jeremy() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.default_reviewers = vec!["codex-write".into()];
    let r = rig_with(&s, st);
    let reviewer = Arc::new(AuthorReviewer::default());
    reviewer.down("kimi");
    r.svc.attach_reviewer(reviewer.clone());
    r.svc.attach_authors(Arc::new(FakeAuthors));
    pace(&r);
    r.svc.start(free("a")).await.unwrap();
    let a = r.svc.get("s-a").unwrap();
    assert_eq!(a.author, Some(Author::Codex));
    assert_eq!(a.reviewer_ids(), vec!["codex-write".to_string()]);
    assert!(a.held_for_review());

    super::review::commit(&r, "s-a", "a.txt", "a\n", "A");
    finish_round(&r, "s-a", 0, Some("Done.\n"), "");
    super::review::settle(&r).await;
    super::review::settle(&r).await;
    let a = r.svc.get("s-a").unwrap();
    assert!(lock(&reviewer.calls).is_empty(), "the author never reviews");
    assert_eq!(a.status, RunStatus::NeedsYou);
    assert_eq!(a.rounds.len(), 1, "nothing handed on");
    assert!(a.reviews[0]
        .error
        .as_deref()
        .is_some_and(|e| e.contains("the run's own author")));
    assert!(a.reviews[0]
        .no_retry
        .as_deref()
        .is_some_and(|w| w.contains("fallback kimi unavailable")));
}

#[test]
fn devjob_agent_parses_from_the_draft_and_refuses_what_it_does_not_know() {
    let d = |fm: &str| draft_agent("Projects/drafts/x.md", &format!("---\n{fm}\n---\n\n# X\n"));
    assert_eq!(d("devjob-agent: codex").unwrap(), Some(AgentChoice::Codex));
    assert_eq!(
        d("devjob-agent: \"kimi\"").unwrap(),
        Some(AgentChoice::Kimi)
    );
    assert_eq!(
        d("devjob-agent: claude # stay").unwrap(),
        Some(AgentChoice::Claude)
    );
    assert_eq!(d("devjob-agent: any").unwrap(), Some(AgentChoice::Any));
    assert_eq!(d("devjob-agent:").unwrap(), None);
    assert_eq!(d("devjob-repo: o/n").unwrap(), None);
    let e = d("devjob-agent: gpt").unwrap_err();
    assert!(
        e.starts_with("Projects/drafts/x.md: devjob-agent \"gpt\""),
        "{e}"
    );
    let e = d("devjob-agent: gemini").unwrap_err();
    assert!(e.contains("gemini runs on the cluster only"), "{e}");
    // `[devjob] overflow_agents`.
    assert_eq!(
        parse_overflow(&["kimi".into(), "codex".into()]).unwrap(),
        vec![Author::Kimi, Author::Codex]
    );
    assert!(parse_overflow(&[]).unwrap().is_empty());
    assert!(parse_overflow(&["claude".into()]).is_err());
    assert!(parse_overflow(&["codex".into(), "codex".into()]).is_err());
    let st = devjob::DevJobSettings::from_toml(None, "/home/u");
    assert_eq!(st.overflow(), vec![Author::Codex, Author::Kimi]);
    let bad = devjob::DevJobSettings::from_toml(
        Some(devjob::DevJobToml {
            overflow_agents: Some(vec!["gemini".into()]),
            ..devjob::DevJobToml::default()
        }),
        "/home/u",
    );
    assert!(bad
        .problems(false)
        .iter()
        .any(|p| p.starts_with("[devjob] overflow_agents")));
}

#[test]
fn devjob_start_takes_kimi_and_any_on_the_studio_and_refuses_gemini() {
    let args = |v: Value| serde_json::from_value::<DevJobArgs>(v).unwrap();
    for (a, want) in [
        ("claude", AgentChoice::Claude),
        ("codex", AgentChoice::Codex),
        ("kimi", AgentChoice::Kimi),
        ("antigravity", AgentChoice::Antigravity),
        ("any", AgentChoice::Any),
    ] {
        let v = json!({ "host": "studio", "prompt": "x", "branch_slug": "x", "repo": "o/n", "agent": a });
        assert_eq!(devjob::studio_agent(&args(v.clone())).unwrap(), Some(want));
        assert!(
            devjob::plan_start(args(v), devjob::Agent::Claude).is_ok(),
            "{a}"
        );
    }
    let v = json!({ "host": "studio", "prompt": "x", "branch_slug": "x", "repo": "o/n", "agent": "gemini" });
    let e = devjob::plan_start(args(v), devjob::Agent::Claude).unwrap_err();
    assert!(e.contains("gemini runs on the cluster only"), "{e}");
    // The cluster still runs its own three, and not kimi.
    let v = json!({ "repo": "o/n", "prompt": "x", "branch_slug": "x", "agent": "kimi" });
    assert!(devjob::plan_start(args(v), devjob::Agent::Claude).is_err());
    let v = json!({ "repo": "o/n", "prompt": "x", "branch_slug": "x", "agent": "antigravity" });
    let e = devjob::plan_start(args(v), devjob::Agent::Claude).unwrap_err();
    assert!(e.contains("applies only with host"), "{e}");
    // The tool's enum names all six, and its description says what overflow does.
    let tools = devjob::tool_descriptors_with_studio();
    let start = &tools[0];
    assert_eq!(
        start["inputSchema"]["properties"]["agent"]["enum"],
        json!(["claude", "codex", "gemini", "kimi", "antigravity", "any"])
    );
    let d = start["description"].as_str().unwrap();
    assert!(d.contains("while Claude is paused or paced an any run starts on the first healthy of Codex and Kimi"), "{d}");
}

/// Gemini writes a Studio run only when it is named, is reviewed by another agent, and never by
/// itself; its key reaches the runner's job and no file. The cloud refuses it.
#[tokio::test(start_paused = true)]
async fn antigravity_authors_by_name_only_and_never_reviews_itself() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.max_per_repo = 3;
    st.default_reviewers = vec!["gemini-pro".into()];
    let r = rig_with(&s, st);
    let reviewer = Arc::new(AuthorReviewer::default());
    r.svc.attach_reviewer(reviewer.clone());
    r.svc.attach_authors(Arc::new(FakeAuthors));
    assert!(!DEFAULT_OVERFLOW_AGENTS.contains(&"antigravity"));

    let mut req = free("a");
    req.reviewer = Some(crate::hostrun::review::ReviewerArg::One(
        "gemini-pro".into(),
    ));
    let pick = Some(AgentChoice::Antigravity);
    let e = r.svc.start_as(req, None, pick).await.unwrap_err();
    assert!(e.message().contains("is Antigravity"), "{}", e.message());

    r.svc.start_as(free("g"), None, pick).await.unwrap();
    let g = r.svc.get("s-g").unwrap();
    assert_eq!(g.author, Some(Author::Antigravity));
    assert_eq!(g.author_model().as_deref(), Some("gemini-test"));
    assert_eq!(g.reviewer_ids(), vec!["codex-write".to_string()]);
    assert_eq!(
        r.svc.author_secret(&g).unwrap().as_deref(),
        Some(GEMINI_KEY)
    );
    let record = std::fs::read_to_string(r.svc.settings.run_dir("s-g").join("run.json")).unwrap();
    assert!(!record.contains(GEMINI_KEY));

    // Another author's run it may review.
    let pick = Some(AgentChoice::Claude);
    r.svc.start_as(free("c"), None, pick).await.unwrap();
    let c = r.svc.get("s-c").unwrap();
    assert_eq!(c.reviewer_ids(), vec!["gemini-pro".to_string()]);

    assert!(CloudChoice::parse("antigravity").is_err());
    let one = ["antigravity".to_string()];
    assert!(parse_overflow_in("[devjob.cloud]", &one).is_err());
    assert_eq!(parse_overflow(&one).unwrap(), vec![Author::Antigravity]);
}

/// One Antigravity author round on disk: the sandbox stands whatever the permission mode, writes
/// stop at the run, its repository and the build directories, and the key is in no file, argument
/// or variable.
#[test]
fn an_antigravity_round_keeps_the_sandbox_and_hides_the_key() {
    let s = Scratch::new();
    let run = s.base.join("run");
    let tree = run.join("worktree");
    std::fs::create_dir_all(&tree).unwrap();
    let git = s.base.join("repo.git");
    let home = s.base.join("user");
    let round = |mode: &str, conversation: Option<&str>| {
        crate::antigravity_author(&crate::AntigravityAuthor {
            run_dir: &run,
            worktree: &tree,
            git_dir: Some(&git),
            build_dirs: &[],
            user_home: &home,
            permission_mode: mode,
            origin: "https://gemini.example".into(),
            slug: "gemini-test",
            key: GEMINI_KEY,
            effort: Some("high"),
            hook: Some(std::path::Path::new("/x/jesse-hook")),
            conversation,
        })
    };
    let built = round("bypassPermissions", None).unwrap();
    assert!(!built.args.iter().any(|a| a.contains("dangerously")));
    assert!(!format!("{:?} {:?}", built.args, built.env).contains(GEMINI_KEY));
    let mut all = String::new();
    let mut dirs = vec![run.join(crate::ANTIGRAVITY_AUTHOR_HOME)];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            match e.file_type().unwrap().is_dir() {
                true => dirs.push(e.path()),
                false => all.push_str(&String::from_utf8_lossy(&std::fs::read(e.path()).unwrap())),
            }
        }
    }
    assert!(!all.contains(GEMINI_KEY));
    assert!(all.contains(&format!("write_file({})", run.display())));
    assert!(all.contains(&format!("write_file({})", git.display())));
    assert!(!all.contains(&format!("write_file({})", home.display())));
    assert!(!all.contains("write_file(*)") && !all.contains("unsandboxed"));

    // A `plan` run writes nothing.
    round("plan", None).unwrap();
    let settings = run
        .join(crate::ANTIGRAVITY_AUTHOR_HOME)
        .join(".gemini/antigravity-cli/settings.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(settings).unwrap()).unwrap();
    let allow = doc["permissions"]["allow"].to_string();
    assert!(!allow.contains("write_file("), "{allow}");

    // A conversation that is not there is an error, never a fresh start under its name.
    let gone = Some("0b0f2c1e-3c5e-4a52-8f0a-6b1d5a0c9e11");
    let e = round("bypassPermissions", gone).err().unwrap();
    assert!(e.contains("is not in"), "{e}");
}

#[test]
fn an_antigravity_stream_gives_its_conversation_its_report_and_readable_lines() {
    let id = "0b0f2c1e-3c5e-4a52-8f0a-6b1d5a0c9e11";
    let stream = [
        json!({ "event": "init", "conversation_id": id, "init": { "model": "m" } }),
        json!({ "step_update": { "step_index": 1, "state": "DONE", "tool_name": "run_command",
            "tool_info": { "parameters": { "CommandLine": "git status" } } } }),
        json!({ "step_update": { "step_index": 2, "state": "ACTIVE", "text_delta": "Added the " } }),
        json!({ "step_update": { "step_index": 2, "state": "DONE", "text_delta": "line." } }),
        json!({ "result": { "status": "SUCCESS", "response": "Added the line." } }),
    ]
    .map(|v| v.to_string())
    .join("\n");
    assert_eq!(
        stream
            .lines()
            .find_map(crate::antigravity_conversation_of)
            .as_deref(),
        Some(id)
    );
    assert_eq!(
        stream::last_result(&stream).as_deref(),
        Some("Added the line.")
    );
    assert_eq!(
        stream::readable_lines(&stream),
        ["Bash: git status", "Added the line."]
    );
}

#[test]
fn the_codex_and_kimi_rounds_are_built_as_the_reviewer_runs_them() {
    let launch = AuthorLaunch {
        program: "/x/codex".into(),
        model: Some("gpt-test".into()),
        args: vec!["-c".into(), "model=\"gpt-test\"".into()],
        ..AuthorLaunch::default()
    };
    let dir = Path::new("/runs/R1");
    let wt = dir.join(WORKTREE_DIR);
    let open = codex_posture_args("bypassPermissions", dir, None);
    assert_eq!(
        open,
        [
            "-c",
            "sandbox_mode=\"danger-full-access\"",
            "-c",
            "approval_policy=\"never\"",
            "-c",
            "tools.web_search=false",
            "-c",
            "features.apps=false"
        ]
    );
    let first = codex_args(&launch, &open, &wt, None);
    assert_eq!(
        first[..2],
        ["-C".to_string(), "/runs/R1/worktree".to_string()]
    );
    assert_eq!(first[first.len() - 3..], ["exec", "--json", "-"]);
    assert!(first.contains(&"model=\"gpt-test\"".to_string()));
    let again = codex_args(&launch, &open, &wt, Some("th-1"));
    assert_eq!(
        again[again.len() - 5..],
        ["exec", "resume", "--json", "th-1", "-"]
    );
    let boxed = codex_posture_args("acceptEdits", dir, Some(Path::new("/repos/o/n.git")));
    assert!(boxed.contains(&"sandbox_mode=\"workspace-write\"".to_string()));
    assert!(boxed.contains(
        &"sandbox_workspace_write.writable_roots=[\"/runs/R1\",\"/repos/o/n.git\"]".to_string()
    ));
    assert!(boxed.contains(&"sandbox_workspace_write.network_access=true".to_string()));
    // Kimi: Fireworks' URL, the key and the model, for the turn and its subagents.
    let kimi = AuthorLaunch {
        program: "/x/claude".into(),
        model: Some("accounts/fireworks/models/kimi".into()),
        base_url: Some("https://api.fireworks.ai/inference".into()),
        ..AuthorLaunch::default()
    };
    let env = kimi_env(&kimi, "k");
    assert_eq!(
        env,
        [
            (
                "ANTHROPIC_BASE_URL".to_string(),
                "https://api.fireworks.ai/inference".to_string()
            ),
            ("ANTHROPIC_AUTH_TOKEN".to_string(), "k".to_string()),
            (
                "ANTHROPIC_MODEL".to_string(),
                "accounts/fireworks/models/kimi".to_string()
            ),
            (
                "CLAUDE_CODE_SUBAGENT_MODEL".to_string(),
                "accounts/fireworks/models/kimi".to_string()
            ),
        ]
    );
    // The Debug of a kit never shows the key.
    let kit = AuthorKit {
        launch: kimi,
        token: Some("secret-value".into()),
    };
    assert!(!format!("{kit:?}").contains("secret-value"));
    // Who stands in for the author as reviewer.
    assert_eq!(Author::Codex.stand_in_reviewers(false), ["opus", "kimi"]);
    assert_eq!(Author::Codex.stand_in_reviewers(true), ["kimi"]);
    assert_eq!(
        Author::Kimi.stand_in_reviewers(false),
        ["codex-write", "opus"]
    );
    // A round 2 with no thread to resume carries the prompt and the last report.
    let t = fresh_round_text("Do X.\n", Some("Did half of X."), "Finish X.", None);
    assert_eq!(
        t,
        "Do X.\n\n## What the previous round reported\n\nDid half of X.\n\n## The next message\n\nFinish X."
    );
}

/// A Codex round with no thread to resume starts a fresh session from the first prompt. That
/// prompt held round 1, so its hold is left out: a held round carries its own, once; the round
/// that answers the review carries its finish once, from the hand off; and every round after it
/// is told the finish where the hold was, never the hold.
#[test]
fn a_fresh_codex_session_is_held_once_while_held_and_never_after() {
    use crate::hostrun::review::{
        HANDOFF_FINISH_LOCAL, HANDOFF_FINISH_MERGE, HANDOFF_FINISH_NO_MERGE, LEGACY_HOLDS,
        REVIEWED_RUN_SENTENCE, REVIEWED_RUN_SENTENCE_LOCAL,
    };
    let prompt = |hold: &str| format!("Do X.\n\n### Run ID and report\n\nRules.\n\n{hold}\n");
    let held_reply = format!("Yes, go on.\n\n{REVIEWED_RUN_SENTENCE}");
    let held = fresh_round_text(
        &prompt(REVIEWED_RUN_SENTENCE),
        Some("Asked."),
        &held_reply,
        None,
    );
    assert_eq!(held.matches(REVIEWED_RUN_SENTENCE).count(), 1, "{held}");
    assert!(held.ends_with(&held_reply));
    // The hand off itself ends with the finish: it is not told twice.
    let handoff = format!("Verify each finding.\n\n{HANDOFF_FINISH_NO_MERGE}\n");
    let answer = fresh_round_text(
        &prompt(REVIEWED_RUN_SENTENCE),
        Some("Done."),
        &handoff,
        Some(HANDOFF_FINISH_NO_MERGE),
    );
    assert!(!answer.contains(REVIEWED_RUN_SENTENCE), "{answer}");
    assert_eq!(
        answer.matches(HANDOFF_FINISH_NO_MERGE).count(),
        1,
        "{answer}"
    );
    assert!(answer.starts_with("Do X.\n\n### Run ID and report\n\nRules.\n\n## What"));
    // A reply after the review is answered: the finish where the hold was, and no hold.
    let later = fresh_round_text(
        &prompt(REVIEWED_RUN_SENTENCE),
        Some("Fixed, CI red."),
        "Continue where you left off.",
        Some(HANDOFF_FINISH_MERGE),
    );
    assert!(!later.contains(REVIEWED_RUN_SENTENCE), "{later}");
    assert!(
        later.starts_with(&format!(
            "Do X.\n\n### Run ID and report\n\nRules.\n\n{HANDOFF_FINISH_MERGE}\n\n## What"
        )),
        "{later}"
    );
    assert_eq!(later.matches(HANDOFF_FINISH_MERGE).count(), 1);
    // A task that quotes a hold keeps it byte for byte: only the generated section changes.
    let quoting = format!(
        "Quote:\n\n{}\n\n### Run ID and report\n\nRules.\n\n{REVIEWED_RUN_SENTENCE}\n",
        LEGACY_HOLDS[0]
    );
    let t = fresh_round_text(&quoting, None, "Go on.", Some(HANDOFF_FINISH_MERGE));
    assert!(
        t.starts_with(&format!(
            "Quote:\n\n{}\n\n### Run ID and report\n\nRules.\n\n{HANDOFF_FINISH_MERGE}\n\n",
            LEGACY_HOLDS[0]
        )),
        "{t}"
    );
    assert!(!t.contains(REVIEWED_RUN_SENTENCE), "{t}");
    // A prompt served before the hold was reworded loses its hold the same way.
    for old in LEGACY_HOLDS {
        let t = fresh_round_text(&prompt(old), None, "Go on.", Some(HANDOFF_FINISH_MERGE));
        assert!(!t.contains(old), "{t}");
        assert!(t.contains(HANDOFF_FINISH_MERGE), "{t}");
    }
    let local = fresh_round_text(&prompt(REVIEWED_RUN_SENTENCE_LOCAL), None, "Finish.", None);
    assert!(!local.contains(REVIEWED_RUN_SENTENCE_LOCAL));
    let local = fresh_round_text(
        &prompt(REVIEWED_RUN_SENTENCE_LOCAL),
        None,
        "Finish.",
        Some(HANDOFF_FINISH_LOCAL),
    );
    assert!(!local.contains(REVIEWED_RUN_SENTENCE_LOCAL));
    assert!(local.contains(HANDOFF_FINISH_LOCAL));
}

#[test]
fn a_codex_stream_gives_its_thread_its_report_and_readable_lines() {
    let stream = concat!(
        r#"{"type":"thread.started","thread_id":"019a-thread"}"#,
        "\n",
        r#"{"type":"turn.started"}"#,
        "\n",
        r#"{"type":"item.completed","item":{"id":"i0","type":"command_execution","command":"/bin/zsh -lc 'git status'","aggregated_output":"secret output","exit_code":0}}"#,
        "\n",
        r#"{"type":"item.completed","item":{"id":"i1","type":"file_change","changes":[{"path":"/runs/R1/worktree/README.md","kind":"update"}]}}"#,
        "\n",
        r#"{"type":"item.completed","item":{"id":"i2","type":"agent_message","text":"Added the line.\nCommitted it."}}"#,
        "\n",
        r#"{"type":"turn.completed","usage":{"input_tokens":1}}"#,
        "\n"
    );
    assert_eq!(
        stream.lines().find_map(codex_thread_of).as_deref(),
        Some("019a-thread")
    );
    assert_eq!(
        stream::last_result(stream).as_deref(),
        Some("Added the line.\nCommitted it.")
    );
    assert_eq!(
        stream::readable_lines(stream),
        [
            "Bash: /bin/zsh -lc 'git status'",
            "Edit: README.md",
            "Added the line.",
            "Committed it."
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn the_inbox_report_names_the_author_and_model() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    pace(&r);
    r.svc.start(free("a")).await.unwrap();
    finish_round(&r, "s-a", 0, Some("Done.\n"), "");
    r.svc.pass(now_ms()).await;
    let files = inbox_files(&s);
    assert_eq!(files.len(), 1, "{files:?}");
    let text = std::fs::read_to_string(s.notes().join("Inbox").join(&files[0])).unwrap();
    assert!(
        text.contains(
            "host: studio\nauthor: codex\nauthor-model: gpt-test\noverflow: Claude is paced"
        ),
        "{text}"
    );
    // A Claude run's report is what it always was: no author lines.
    let rec = RunRecord {
        run_id: "C1".into(),
        started_at: Some(rfc(now_ms())),
        model: Some("claude-opus-5-5".into()),
        ..RunRecord::default()
    };
    let inbox = render_inbox(&rec, 1, RunStatus::Reported, "ok\n");
    assert!(inbox.contains("host: studio\nsession:"), "{inbox}");
    assert!(!run_json(&rec).as_object().unwrap().contains_key("author"));
}

/// [`FakeAuthors`], counting how often launch material is asked for.
#[derive(Default)]
struct CountingAuthors {
    calls: Mutex<u32>,
}

impl Authors for CountingAuthors {
    fn kit(&self, a: Author) -> Result<AuthorKit, String> {
        *lock(&self.calls) += 1;
        FakeAuthors.kit(a)
    }
}

/// A launcher that keeps what each job file said when launchd was handed it.
#[derive(Default)]
struct ReadingLauncher {
    read: Mutex<Vec<String>>,
}

impl Launcher for ReadingLauncher {
    fn bootstrap(&self, plist: &Path, _label: &str) -> Result<(), String> {
        lock(&self.read).push(std::fs::read_to_string(plist).unwrap());
        Ok(())
    }
    fn bootout(&self, _label: &str) -> Result<(), String> {
        Ok(())
    }
    fn is_running(&self, _label: &str) -> bool {
        true
    }
    fn loaded_labels(&self, _prefix: &str) -> Vec<String> {
        Vec::new()
    }
    fn plist_of(&self, _label: &str) -> Option<PathBuf> {
        None
    }
}

#[tokio::test(start_paused = true)]
async fn launchd_is_handed_kimis_key_and_the_file_keeps_none() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let launcher = Arc::new(ReadingLauncher::default());
    let svc = Arc::new(HostRuns::new(
        settings(&s),
        s.notes(),
        launcher.clone(),
        Arc::new(FakeForge::default()),
    ));
    let rec = Arc::new(Recorder::default());
    svc.attach(RunSink {
        broker: Arc::new(LockBroker::new()),
        notifier: Some(rec.clone()),
        turns: Some(rec),
    });
    svc.attach_reviewer(Arc::new(AuthorReviewer::default()));
    svc.attach_authors(Arc::new(FakeAuthors));
    svc.start_as(free("k"), None, Some(AgentChoice::Kimi))
        .await
        .unwrap();
    let read = lock(&launcher.read).clone();
    assert_eq!(read.len(), 1);
    assert!(read[0].contains(AUTHOR_TOKEN_ENV), "{}", read[0]);
    assert!(read[0].contains(KIMI_KEY));
    let on_disk = std::fs::read_to_string(svc.settings.run_dir("s-k").join(JOB_PLIST)).unwrap();
    assert!(!on_disk.contains(KIMI_KEY), "{on_disk}");
}

#[tokio::test(start_paused = true)]
async fn an_author_is_refused_as_a_later_reviewer_and_never_a_review_time_fallback() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.max_per_repo = 3;
    st.default_reviewers = vec!["codex-write".into()];
    st.fallback_reviewers = vec!["kimi".into()];
    let r = rig_with(&s, st);
    let reviewer = Arc::new(AuthorReviewer::default());
    r.svc.attach_reviewer(reviewer.clone());
    r.svc.attach_authors(Arc::new(FakeAuthors));
    // A later review of a Codex run naming Codex is refused.
    let mut req = free("c");
    req.reviewer = Some(crate::hostrun::review::ReviewerArg::One("none".into()));
    r.svc
        .start_as(req, None, Some(AgentChoice::Codex))
        .await
        .unwrap();
    finish_round(&r, "s-c", 0, Some("NEEDS YOU: which?\n"), "");
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-c").unwrap().status, RunStatus::NeedsYou);
    let e = r
        .svc
        .request_review("s-c", "codex-write", None, false)
        .unwrap_err();
    assert!(
        e.message().contains("the run's own author"),
        "{}",
        e.message()
    );
    // A Kimi run reviewed by default by Codex: Codex goes down before the review, and the
    // fallback is not Kimi.
    r.svc
        .start_as(free("k"), None, Some(AgentChoice::Kimi))
        .await
        .unwrap();
    assert_eq!(
        r.svc.get("s-k").unwrap().reviewer_ids(),
        vec!["codex-write".to_string()]
    );
    reviewer.down("codex-write");
    finish_round(&r, "s-k", 0, Some("Done.\n"), "");
    r.svc.pass(now_ms()).await;
    r.svc.reviews_settled().await;
    let k = r.svc.get("s-k").unwrap();
    assert!(
        k.reviews.iter().all(|v| v.reviewer != "kimi"),
        "{:?}",
        k.reviews
    );
    assert!(!lock(&reviewer.calls).contains(&"kimi".to_string()));
}

#[tokio::test(start_paused = true)]
async fn an_author_that_cannot_be_recorded_does_not_start() {
    let s = Scratch::new();
    let (r, reviewer) = author_rig(&s);
    reviewer.down("codex-write");
    reviewer.down("kimi");
    pace(&r);
    r.svc.start(free("a")).await.unwrap();
    assert_eq!(r.svc.get("s-a").unwrap().status, RunStatus::Queued);
    // The record cannot be written now; Codex comes back.
    let dir = r.svc.settings.run_dir("s-a");
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    reviewer.up("codex-write");
    r.svc.pass(now_ms()).await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        lock(&r.launcher.bootstrapped).is_empty(),
        "nothing launched"
    );
    assert!(started_pushes(&r).is_empty());
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(rec.author, None);
    // Once it can be written, it starts on Codex.
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-a").unwrap().author, Some(Author::Codex));
    assert_eq!(started_pushes(&r).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_run_that_fails_to_start_pushes_no_started_on() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.runner = PathBuf::from("/nonexistent/jesse-runner");
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(Arc::new(AuthorReviewer::default()));
    r.svc.attach_authors(Arc::new(FakeAuthors));
    pace(&r);
    r.svc.start(free("a")).await.unwrap();
    assert!(lock(&r.launcher.bootstrapped).is_empty());
    assert!(started_pushes(&r).is_empty(), "{:?}", started_pushes(&r));
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_asks_for_no_overflow_however_long_it_grows() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.max_concurrent = 1;
    st.max_per_repo = 3;
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(Arc::new(AuthorReviewer::default()));
    let authors = Arc::new(CountingAuthors::default());
    r.svc.attach_authors(authors.clone());
    pace(&r);
    r.svc.start(free("a")).await.unwrap();
    assert_eq!(r.svc.get("s-a").unwrap().author, Some(Author::Codex));
    let after_first = *lock(&authors.calls);
    for slug in ["b", "c", "d", "e", "f"] {
        r.svc.start(free(slug)).await.unwrap();
    }
    for _ in 0..3 {
        r.svc.pass(now_ms()).await;
    }
    assert_eq!(
        *lock(&authors.calls),
        after_first,
        "no slot, no overflow asked"
    );
    let b = r.svc.get("s-b").unwrap();
    assert_eq!(b.waiting_for.as_deref(), Some(WAITING_PACING));
    assert_eq!(b.author, None);
}

#[test]
fn a_cloud_run_is_served_with_the_clouds_own_agent() {
    let rec = RunRecord {
        run_id: "C1".into(),
        host: RunHost::Cloud,
        started_at: Some(rfc(now_ms())),
        cloud: Some(CloudPart {
            agent: Some("codex".into()),
            ..CloudPart::default()
        }),
        ..RunRecord::default()
    };
    let (agent, author, _) = rec.served_author();
    assert_eq!(agent, json!("codex"));
    assert_eq!(author, json!("codex"));
}

#[test]
fn plan_mode_codex_is_read_only_and_a_provider_entry_is_refused() {
    let plan = codex_posture_args("plan", Path::new("/runs/R1"), None);
    assert!(
        plan.contains(&"sandbox_mode=\"read-only\"".to_string()),
        "{plan:?}"
    );
    assert!(!plan.iter().any(|a| a.contains("network_access")));
    // A Codex entry on its own provider is not run on the login.
    let mut m = crate::ModelRegistry::opus_only().default_model().clone();
    m.id = "codex-write".into();
    m.kind = crate::ModelKind::OpenAi;
    m.harness = "codex".into();
    m.backend = Some((
        "https://api.example/v1".into(),
        "key".into(),
        "gpt-provider".into(),
    ));
    m.configured = true;
    let active = crate::ActiveModel::from_registry(&m);
    let e = codex_launch(&active, "/x/codex", "/home/.codex").unwrap_err();
    assert!(e.contains("own provider"), "{e}");
    // On the login it is the entry's slug.
    m.kind = crate::ModelKind::Hosted;
    let l = codex_launch(&crate::ActiveModel::from_registry(&m), "/x/codex", "/h").unwrap();
    assert_eq!(l.model.as_deref(), Some("gpt-provider"));
    assert_eq!(l.args, ["-c", "model=\"gpt-provider\""]);
    // Each author's registry entry is its own, not a reviewer list's first.
    assert_eq!(Author::Codex.registry_id(), Some(CODEX_REGISTRY_ID));
    assert_eq!(Author::Kimi.registry_id(), Some(KIMI_REGISTRY_ID));
}

#[test]
fn the_codex_login_copy_never_outlives_the_login_or_the_round() {
    let base = std::env::temp_dir().join(format!("dj44-seed-{}", random_hex()));
    let login = base.join("login");
    std::fs::create_dir_all(&login).unwrap();
    std::fs::write(login.join("auth.json"), "{}").unwrap();
    let run = base.join("run");
    let home = seed_codex_home(&run, login.to_str()).unwrap();
    assert!(home.join("auth.json").is_file());
    clear_codex_login(&run);
    assert!(!home.join("auth.json").exists(), "gone after the round");
    seed_codex_home(&run, login.to_str()).unwrap();
    std::fs::remove_file(login.join("auth.json")).unwrap();
    seed_codex_home(&run, login.to_str()).unwrap();
    assert!(
        !home.join("auth.json").exists(),
        "a removed login is not reused"
    );
    let _ = std::fs::remove_dir_all(&base);
}

// ---- DJ57: AN `any` RUN PICKS ITS AUTHOR AGAIN AT EVERY ROUND ---------------------------------

/// Claude is no longer held: the paused run that held it is closed.
fn free_claude(r: &Rig) {
    update_run(&r.svc.settings.run_dir("GD5"), |x| {
        x.status = RunStatus::Closed;
        x.resume_at = None;
    })
    .unwrap();
}

/// Round `n` of `id` ends asking a question, with no work pushed, and the run waits on Jeremy.
async fn ask(r: &Rig, id: &str, n: u32) {
    finish_round(r, id, 0, Some(&format!("NEEDS YOU: question {n}?\n")), "");
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get(id).unwrap().status, RunStatus::NeedsYou, "{id}");
}

/// What the runner would start round `rec.round()` with: a new session or a resumed one, and
/// the text on its stdin.
fn runner_start(r: &Rig, rec: &RunRecord) -> (bool, String) {
    let dir = r.svc.settings.run_dir(&rec.run_id);
    let round = rec.round().unwrap();
    (
        runner::new_session(rec),
        runner::round_input(&dir, rec, round).unwrap(),
    )
}

#[test]
fn round_author_prefers_claude_then_the_current_overflow_agent_then_the_first_healthy() {
    let both = [Author::Codex, Author::Kimi];
    let all = |_: Author| true;
    // Claude free: Claude, whoever authored the last round.
    for cur in [
        None,
        Some(Author::Claude),
        Some(Author::Codex),
        Some(Author::Kimi),
    ] {
        assert_eq!(round_author(false, cur, &both, all), Some(Author::Claude));
    }
    // Claude held: the current overflow agent stays while healthy, even when it is not first.
    assert_eq!(
        round_author(true, Some(Author::Kimi), &both, all),
        Some(Author::Kimi)
    );
    assert_eq!(
        round_author(true, Some(Author::Claude), &both, all),
        Some(Author::Codex)
    );
    // An unhealthy current agent gives way to the first healthy one.
    let no_kimi = |a: Author| a != Author::Kimi;
    assert_eq!(
        round_author(true, Some(Author::Kimi), &both, no_kimi),
        Some(Author::Codex)
    );
    // A current agent no longer in overflow_agents is passed over.
    assert_eq!(
        round_author(true, Some(Author::Kimi), &[Author::Codex], all),
        Some(Author::Codex)
    );
    // Nobody healthy: wait.
    assert_eq!(
        round_author(true, Some(Author::Codex), &both, |_| false),
        None
    );
    assert_eq!(round_author(true, None, &[], all), None);
    // The reasons.
    assert_eq!(
        switch_reason(Author::Codex, Author::Claude, "x").as_deref(),
        Some("Claude free again")
    );
    assert_eq!(
        switch_reason(
            Author::Claude,
            Author::Codex,
            "Claude is paused for the usage limit"
        )
        .as_deref(),
        Some("Claude is paused for the usage limit")
    );
    assert_eq!(
        switch_reason(
            Author::Codex,
            Author::Kimi,
            "Claude is paused for the usage limit"
        )
        .as_deref(),
        Some("Claude is paused for the usage limit, and Codex is not available")
    );
    assert_eq!(switch_reason(Author::Codex, Author::Codex, "x"), None);
}

#[tokio::test(start_paused = true)]
async fn an_any_run_on_codex_goes_back_to_claude_once_claude_is_free() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    pause_claude(&r).await;
    r.svc.start(free("a")).await.unwrap();
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.author, Some(Author::Codex));
    assert_eq!(rec.rounds[0].author, Some(Author::Codex));
    assert_eq!(
        rec.rounds[0].author_reason.as_deref(),
        Some("Claude is paused for the usage limit")
    );
    ask(&r, "s-a", 1).await;
    assert!(
        r.svc.get("s-a").unwrap().session_id.is_some(),
        "Codex's thread"
    );
    free_claude(&r);
    r.svc.reply("s-a", "Call it Ada.").unwrap();
    r.svc.pass(now_ms()).await;
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.status, RunStatus::Running);
    assert_eq!(rec.rounds.len(), 2);
    // Round 2 is Claude's, and says why; the run's author is the latest round's.
    assert_eq!(rec.rounds[1].author, Some(Author::Claude));
    assert_eq!(
        rec.rounds[1].author_reason.as_deref(),
        Some("Claude free again")
    );
    assert_eq!(rec.author, None);
    assert_eq!(rec.author(), Author::Claude);
    assert_eq!(rec.author_launch, None);
    assert_eq!(rec.overflow, None, "no longer an overflow");
    assert_eq!(served_agent(&rec)["overflow"], Value::Null);
    assert_eq!(served_agent(&rec)["author"], "claude");
    // A fresh session: Codex's thread is not resumed, and Claude is given the first prompt,
    // what round 1 reported and the reply.
    assert_eq!(rec.session_id, None);
    let (new, text) = runner_start(&r, &rec);
    assert!(new, "a new session");
    let dir = r.svc.settings.run_dir("s-a");
    let prompt = std::fs::read_to_string(dir.join(PROMPT_MD)).unwrap();
    assert_eq!(
        text,
        fresh_round_text(
            &prompt,
            Some("NEEDS YOU: question 1?\n"),
            &with_merge("Call it Ada."),
            None
        )
    );
    let args = runner::claude_args_with(&rec, new, "s", None);
    assert!(args.contains(&"--session-id".to_string()), "{args:?}");
    assert!(!args.contains(&"--resume".to_string()), "{args:?}");
    // Only the first start pushes "Run started on".
    assert_eq!(started_pushes(&r).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_any_run_on_claude_goes_to_codex_when_claude_is_held_at_its_next_round() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    r.svc.start(free("a")).await.unwrap();
    assert_eq!(r.svc.get("s-a").unwrap().author, None);
    ask(&r, "s-a", 1).await;
    assert!(r.svc.get("s-a").unwrap().session_id.is_some());
    pause_claude(&r).await;
    r.svc.reply("s-a", "Go on.").unwrap();
    r.svc.pass(now_ms()).await;
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.status, RunStatus::Running, "{:?}", rec.waiting_for);
    assert_eq!(rec.rounds[0].author, Some(Author::Claude));
    assert_eq!(rec.rounds[0].author_reason, None);
    assert_eq!(rec.rounds[1].author, Some(Author::Codex));
    assert_eq!(
        rec.rounds[1].author_reason.as_deref(),
        Some("Claude is paused for the usage limit")
    );
    assert_eq!(rec.author, Some(Author::Codex));
    assert_eq!(
        rec.author_launch.as_ref().and_then(|l| l.model.as_deref()),
        Some("gpt-test")
    );
    assert_eq!(
        rec.overflow.as_deref(),
        Some("Claude is paused for the usage limit")
    );
    // Claude's session is not resumed: Codex starts a thread of its own on the same text a
    // Codex run with no thread is given.
    assert_eq!(rec.session_id, None);
    assert_eq!(rec.desk_command, None);
    let (new, text) = runner_start(&r, &rec);
    assert!(new, "a new session: Codex names its own thread");
    let prompt = std::fs::read_to_string(r.svc.settings.run_dir("s-a").join(PROMPT_MD)).unwrap();
    assert_eq!(
        text,
        fresh_round_text(
            &prompt,
            Some("NEEDS YOU: question 1?\n"),
            &with_merge("Go on."),
            None
        )
    );
    let launch = rec.author_launch.clone().unwrap();
    let args = codex_args(&launch, &[], Path::new("/w"), rec.session_id.as_deref());
    assert!(!args.contains(&"resume".to_string()), "{args:?}");
    // Claude still held at round 3: it stays on Codex, with no reason (no change).
    ask(&r, "s-a", 2).await;
    r.svc.reply("s-a", "And again.").unwrap();
    r.svc.pass(now_ms()).await;
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.status, RunStatus::Running);
    assert_eq!(rec.rounds[2].author, Some(Author::Codex));
    assert_eq!(rec.rounds[2].author_reason, None);
    assert!(rec.session_id.is_some(), "Codex's own thread is resumed");
}

#[tokio::test(start_paused = true)]
async fn an_any_round_with_claude_held_and_no_overflow_agent_healthy_waits_as_today() {
    let s = Scratch::new();
    let (r, reviewer) = author_rig(&s);
    r.svc.start(free("a")).await.unwrap();
    ask(&r, "s-a", 1).await;
    reviewer.down("codex-write");
    reviewer.down("kimi");
    pause_claude(&r).await;
    r.svc.reply("s-a", "Go on.").unwrap();
    r.svc.pass(now_ms()).await;
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(rec.waiting_for.as_deref(), Some("limit"));
    assert_eq!(rec.author, None);
    assert_eq!(rec.rounds[1].author, None, "not started");
    // A run on Codex whose Codex went down meanwhile goes to Kimi, and says why.
    let s2 = Scratch::new();
    let (r2, reviewer2) = author_rig(&s2);
    pause_claude(&r2).await;
    r2.svc.start(free("b")).await.unwrap();
    assert_eq!(r2.svc.get("s-b").unwrap().author, Some(Author::Codex));
    ask(&r2, "s-b", 1).await;
    reviewer2.down("codex-write");
    r2.svc.reply("s-b", "Go on.").unwrap();
    r2.svc.pass(now_ms()).await;
    let rec = r2.svc.get("s-b").unwrap();
    assert_eq!(rec.status, RunStatus::Running);
    assert_eq!(rec.author, Some(Author::Kimi));
    assert_eq!(rec.rounds[1].author, Some(Author::Kimi));
    assert_eq!(
        rec.rounds[1].author_reason.as_deref(),
        Some("Claude is paused for the usage limit, and Codex is not available")
    );
    assert_eq!(rec.session_id, None, "Codex's thread is not Kimi's");
    // And with Kimi down too, the next round waits for Claude.
    ask(&r2, "s-b", 2).await;
    reviewer2.down("kimi");
    r2.svc.reply("s-b", "Again.").unwrap();
    r2.svc.pass(now_ms()).await;
    let rec = r2.svc.get("s-b").unwrap();
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(rec.waiting_for.as_deref(), Some("limit"));
}

#[tokio::test(start_paused = true)]
async fn a_run_pinned_to_an_agent_never_changes_author() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    // Claude by name: held at its next round, it waits; it never overflows.
    r.svc
        .start_as(free("c"), None, Some(AgentChoice::Claude))
        .await
        .unwrap();
    ask(&r, "s-c", 1).await;
    // Codex and Kimi by name, started while Claude is free.
    for (slug, agent) in [("x", AgentChoice::Codex), ("k", AgentChoice::Kimi)] {
        r.svc.start_as(free(slug), None, Some(agent)).await.unwrap();
        ask(&r, &format!("s-{slug}"), 1).await;
    }
    pause_claude(&r).await;
    r.svc.reply("s-c", "Go on.").unwrap();
    r.svc.pass(now_ms()).await;
    let c = r.svc.get("s-c").unwrap();
    assert_eq!(c.status, RunStatus::Queued);
    assert_eq!(c.waiting_for.as_deref(), Some("limit"));
    assert_eq!(c.author, None);
    // Claude free again: Codex and Kimi runs stay theirs, their sessions resumed.
    free_claude(&r);
    for (slug, a) in [("x", Author::Codex), ("k", Author::Kimi)] {
        let id = format!("s-{slug}");
        let session = r.svc.get(&id).unwrap().session_id.clone();
        r.svc.reply(&id, "Go on.").unwrap();
        r.svc.pass(now_ms()).await;
        let rec = r.svc.get(&id).unwrap();
        assert_eq!(rec.status, RunStatus::Running, "{id}");
        assert_eq!(rec.author, Some(a), "{id}");
        assert_eq!(rec.rounds[1].author, Some(a), "{id}");
        assert_eq!(rec.rounds[1].author_reason, None, "{id}");
        assert!(session.is_some());
        assert_eq!(rec.session_id, session, "{id}: its own session resumed");
        assert!(!runner_start(&r, &rec).0, "{id}");
    }
    let c = r.svc.get("s-c").unwrap();
    assert_eq!(c.status, RunStatus::Running);
    assert_eq!(c.rounds[1].author, Some(Author::Claude));
    assert!(c.session_id.is_some(), "Claude's session resumed");
    assert_eq!(after_merge(&runner_start(&r, &c).1), "Go on.");
    // And a pinned Codex run while Claude is held stays on Codex too, with nothing to say.
    assert_eq!(
        started_pushes(&r).len(),
        2,
        "the Codex and Kimi first starts only"
    );
}

#[tokio::test(start_paused = true)]
async fn the_reviewer_is_never_the_author_of_the_round_whose_head_it_reviews() {
    // Claude wrote round 1 (no work), Codex round 2 (the work): the default reviewer, Codex,
    // stands down for the round that made the head.
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.max_per_repo = 3;
    st.default_reviewers = vec!["codex-write".into()];
    let r = rig_with(&s, st.clone());
    let reviewer = Arc::new(AuthorReviewer::default());
    r.svc.attach_reviewer(reviewer.clone());
    r.svc.attach_authors(Arc::new(FakeAuthors));
    r.svc.start(free("a")).await.unwrap();
    assert_eq!(
        r.svc.get("s-a").unwrap().reviewer_ids(),
        vec!["codex-write".to_string()],
        "a Claude round keeps Codex as its reviewer"
    );
    ask(&r, "s-a", 1).await;
    pause_claude(&r).await;
    r.svc.reply("s-a", "Go on.").unwrap();
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-a").unwrap().author, Some(Author::Codex));
    super::review::commit(&r, "s-a", "a.txt", "a\n", "A");
    finish_round(&r, "s-a", 0, Some("Done.\n"), "");
    super::review::settle(&r).await;
    let a = r.svc.get("s-a").unwrap();
    assert!(!a.reviews.is_empty(), "{:?}", a.status);
    for v in &a.reviews {
        assert_ne!(v.reviewer, "codex-write", "{v:?}");
    }
    assert!(!lock(&reviewer.calls).contains(&"codex-write".to_string()));

    // Codex wrote round 1 (no work) with Kimi as its reviewer, and Kimi round 2 (the work),
    // Codex being down then. By the time the review is asked for Codex is back: it reviews
    // Kimi's head, picked when the review is asked for, not Kimi.
    let s2 = Scratch::new();
    vault_fixture(&s2);
    remote_fixture(&s2);
    let mut st2 = settings(&s2);
    st2.max_per_repo = 3;
    st2.default_reviewers = vec!["kimi".into()];
    let r2 = rig_with(&s2, st2);
    let reviewer2 = Arc::new(AuthorReviewer::default());
    r2.svc.attach_reviewer(reviewer2.clone());
    r2.svc.attach_authors(Arc::new(FakeAuthors));
    pause_claude(&r2).await;
    r2.svc.start(free("b")).await.unwrap();
    assert_eq!(r2.svc.get("s-b").unwrap().author, Some(Author::Codex));
    assert_eq!(
        r2.svc.get("s-b").unwrap().reviewer_ids(),
        vec!["kimi".to_string()]
    );
    ask(&r2, "s-b", 1).await;
    reviewer2.down("codex-write");
    r2.svc.reply("s-b", "Go on.").unwrap();
    r2.svc.pass(now_ms()).await;
    assert_eq!(r2.svc.get("s-b").unwrap().author, Some(Author::Kimi));
    reviewer2.up("codex-write");
    super::review::commit(&r2, "s-b", "b.txt", "b\n", "B");
    finish_round(&r2, "s-b", 0, Some("Done.\n"), "");
    super::review::settle(&r2).await;
    let b = r2.svc.get("s-b").unwrap();
    assert_eq!(b.reviews.len(), 1, "{:?}", b.reviews);
    assert_eq!(b.reviews[0].reviewer, "codex-write");
    assert!(!lock(&reviewer2.calls).contains(&"kimi".to_string()));
}

#[tokio::test(start_paused = true)]
async fn a_record_from_before_per_round_authors_gets_its_author_picked_at_its_next_round() {
    let s = Scratch::new();
    let (r, _) = author_rig(&s);
    pause_claude(&r).await;
    r.svc.start(free("a")).await.unwrap();
    ask(&r, "s-a", 1).await;
    // The record as 0.242.0 wrote it: one author for the run, none on its rounds.
    let dir = r.svc.settings.run_dir("s-a");
    let mut v: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(RUN_JSON)).unwrap()).unwrap();
    for round in v["rounds"].as_array_mut().unwrap() {
        let o = round.as_object_mut().unwrap();
        o.remove("author");
        o.remove("author_reason");
    }
    assert_eq!(v["author"], "codex");
    std::fs::write(dir.join(RUN_JSON), serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    let old = r.svc.get("s-a").unwrap();
    assert_eq!(old.rounds[0].author, None);
    assert_eq!(old.author, Some(Author::Codex));
    free_claude(&r);
    r.svc.reply("s-a", "Go on.").unwrap();
    r.svc.pass(now_ms()).await;
    let rec = r.svc.get("s-a").unwrap();
    assert_eq!(rec.status, RunStatus::Running);
    assert_eq!(rec.author, None);
    assert_eq!(rec.rounds[1].author, Some(Author::Claude));
    assert_eq!(
        rec.rounds[1].author_reason.as_deref(),
        Some("Claude free again")
    );
    assert_eq!(rec.session_id, None);
}

#[test]
fn round_author_asks_each_agent_once() {
    let asked = Mutex::new(Vec::new());
    let pick = round_author(
        true,
        Some(Author::Codex),
        &[Author::Codex, Author::Kimi],
        |a| {
            lock(&asked).push(a);
            a == Author::Kimi
        },
    );
    assert_eq!(pick, Some(Author::Kimi));
    assert_eq!(*lock(&asked), vec![Author::Codex, Author::Kimi]);
}

#[tokio::test(start_paused = true)]
async fn the_review_of_a_codex_head_takes_claude_when_claude_is_free_by_then() {
    // Codex took the round while Claude was held, so Kimi stood in for the default reviewer,
    // Codex. Claude is free by the time the head is reviewed: Claude reviews it, first in the
    // stand in order.
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.max_per_repo = 3;
    st.default_reviewers = vec!["codex-write".into()];
    let r = rig_with(&s, st);
    let reviewer = Arc::new(AuthorReviewer::default());
    r.svc.attach_reviewer(reviewer.clone());
    r.svc.attach_authors(Arc::new(FakeAuthors));
    pause_claude(&r).await;
    r.svc.start(free("a")).await.unwrap();
    let a = r.svc.get("s-a").unwrap();
    assert_eq!(a.author, Some(Author::Codex));
    assert_eq!(a.reviewer_ids(), vec!["kimi".to_string()]);
    free_claude(&r);
    super::review::commit(&r, "s-a", "a.txt", "a\n", "A");
    finish_round(&r, "s-a", 0, Some("Done.\n"), "");
    super::review::settle(&r).await;
    let a = r.svc.get("s-a").unwrap();
    assert_eq!(a.reviews.len(), 1, "{:?}", a.reviews);
    assert_eq!(a.reviews[0].reviewer, CLAUDE_REVIEWER);
}

#[tokio::test(start_paused = true)]
async fn a_head_claude_wrote_is_reviewed_by_the_reviewer_asked_for_not_an_earlier_stand_in() {
    // Codex wrote round 1 (no work) and Kimi stood in for Codex as reviewer; Claude wrote
    // round 2 (the work): Codex, the reviewer asked for, reviews Claude's head.
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let mut st = settings(&s);
    st.max_per_repo = 3;
    st.default_reviewers = vec!["codex-write".into()];
    let r = rig_with(&s, st);
    r.svc.attach_reviewer(Arc::new(AuthorReviewer::default()));
    r.svc.attach_authors(Arc::new(FakeAuthors));
    pause_claude(&r).await;
    r.svc.start(free("a")).await.unwrap();
    assert_eq!(
        r.svc.get("s-a").unwrap().reviewer_ids(),
        vec!["kimi".to_string()]
    );
    ask(&r, "s-a", 1).await;
    free_claude(&r);
    r.svc.reply("s-a", "Go on.").unwrap();
    r.svc.pass(now_ms()).await;
    assert_eq!(r.svc.get("s-a").unwrap().author(), Author::Claude);
    super::review::commit(&r, "s-a", "a.txt", "a\n", "A");
    finish_round(&r, "s-a", 0, Some("Done.\n"), "");
    super::review::settle(&r).await;
    let a = r.svc.get("s-a").unwrap();
    assert_eq!(a.reviews.len(), 1, "{:?}", a.reviews);
    assert_eq!(a.reviews[0].reviewer, "codex-write");
}
